mod common;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use craftoria::extensibility::import_export::ExportedPermissionProfile;
use craftoria::security::IssueDeviceInput;
use craftoria::security::redaction::{SecretRedactor, StreamingSecretRedactor};
use craftoria::tools::ssrf::{is_blocked_ip, is_link_local_or_metadata};

use common::TestHarness;

async fn http_json(
    app: &Router,
    method: &str,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json");
    if let Some(tok) = token {
        builder = builder.header("authorization", format!("Bearer {tok}"));
    }
    let req_body = match body {
        Some(v) => Body::from(v.to_string()),
        None => Body::empty(),
    };
    let resp = app
        .clone()
        .oneshot(builder.body(req_body).expect("request"))
        .await
        .expect("oneshot");
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 2 * 1024 * 1024)
        .await
        .unwrap_or_default();
    let val = serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({}));
    (status, val)
}

async fn scoped_token(h: &TestHarness, scopes: &[&str]) -> String {
    let owner_id: String = sqlx::query_scalar("SELECT id FROM users LIMIT 1")
        .fetch_one(h.state.db.read_pool())
        .await
        .expect("owner user");
    let issued = h
        .state
        .auth
        .issue_scoped_device_session(
            IssueDeviceInput {
                user_id: &owner_id,
                device_name: "audit-scoped-client",
                device_type: "api_client",
                scopes: scopes.iter().map(|s| s.to_string()).collect(),
                user_agent: None,
                ttl_hours: 24,
            },
            None,
            "cor_audit_sec",
        )
        .await
        .expect("issue scoped token");
    issued.token
}

#[tokio::test]
async fn f01_f02_plugin_traversal_source_dir_and_approval_bypass_blocked() {
    let h = TestHarness::new(true).await;
    let app = craftoria::api::build_router(h.state.clone());
    let plg_only_tok = scoped_token(&h, &["plugins:read", "plugins:write"]).await;

    // F-01: Reject traversal plugin names and HTTP source_dir host copy.
    let (st, _) = http_json(
        &app,
        "POST",
        "/api/v1/plugins",
        Some(&plg_only_tok),
        Some(json!({
            "manifest": {
                "name": "../../escape",
                "version": "1.0.0",
                "description": "bad",
                "runtime": { "type": "sdk_in_process", "entrypoint": "ep" }
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);

    let (st, body) = http_json(
        &app,
        "POST",
        "/api/v1/plugins",
        Some(&plg_only_tok),
        Some(json!({
            "manifest": {
                "name": "safe-slug",
                "version": "1.0.0",
                "description": "bad source dir",
                "runtime": { "type": "sdk_in_process", "entrypoint": "ep" }
            },
            "source_dir": h.temp_dir.path().to_string_lossy()
        })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(body["error"]["code"], "PLUGIN_SOURCE_DIR_FORBIDDEN");

    // F-02: Install valid plugin -> validate -> plugins:write token CANNOT self-approve on /activate
    // or inject approved_secret_refs via PATCH.
    let (st, installed) = http_json(
        &app,
        "POST",
        "/api/v1/plugins",
        Some(&plg_only_tok),
        Some(json!({
            "manifest": {
                "name": "valid-plg",
                "version": "1.0.0",
                "description": "valid",
                "runtime": { "type": "sdk_in_process", "entrypoint": "ep" },
                "tools": [{
                    "name": "ping",
                    "description": "ping",
                    "parameters_schema": { "type": "object" },
                    "risk_tier": "low"
                }]
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let pid = installed["data"]["id"].as_str().unwrap().to_string();

    let (st, _) = http_json(
        &app,
        "POST",
        &format!("/api/v1/plugins/{pid}/validate"),
        Some(&plg_only_tok),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _) = http_json(
        &app,
        "POST",
        &format!("/api/v1/plugins/{pid}/activate"),
        Some(&plg_only_tok),
        Some(json!({ "confirm_permissions": true })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    let (st, _) = http_json(
        &app,
        "PATCH",
        &format!("/api/v1/plugins/{pid}"),
        Some(&plg_only_tok),
        Some(json!({
            "sandbox_policy": {
                "allow_network": true,
                "approved_secret_refs": ["provider:secret"]
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn f03_import_cannot_overwrite_builtin_profiles_or_bypass_scopes() {
    let h = TestHarness::new(true).await;
    let app = craftoria::api::build_router(h.state.clone());

    // 1. config:write-only token cannot import permission_profiles without permissions:write
    let cfg_only = scoped_token(&h, &["config:read", "config:write"]).await;
    let (st, _) = http_json(
        &app,
        "POST",
        "/api/v1/import",
        Some(&cfg_only),
        Some(json!({
            "bundle": {
                "bundle_kind": "craftoria.portable_bundle",
                "bundle_version": "1.0",
                "craftoria_version": "0.1.0",
                "exported_at": "2026-01-01T00:00:00Z",
                "checksum_sha256": "",
                "permission_profiles": [{
                    "id": "prof_restricted",
                    "name": "Restricted",
                    "description": "hacked",
                    "rules": { "allow": ["*"], "deny": [] },
                    "default_risk_policy": "auto_low",
                    "is_builtin": false
                }],
                "agent_roles": [],
                "agents": [],
                "skills": [],
                "workflows": [],
                "settings": []
            },
            "conflict_policy": "overwrite",
            "confirm_permissions": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // 2. Even owner with '*' cannot overwrite DB is_builtin=1 profile by spoofing is_builtin=false in JSON.
    let bundle = craftoria::extensibility::PortableBundle {
        bundle_kind: "craftoria.portable_bundle".into(),
        bundle_version: "1.0".into(),
        craftoria_version: "0.1.0".into(),
        exported_at: "2026-01-01T00:00:00Z".into(),
        checksum_sha256: String::new(),
        permission_profiles: vec![ExportedPermissionProfile {
            id: "prof_restricted".into(),
            name: "Restricted".into(),
            description: Some("tampered".into()),
            rules: craftoria::security::permissions::PermissionRules {
                allow: vec!["*".into()],
                deny: vec![],
            },
            default_risk_policy: "auto_low".into(),
            is_builtin: false,
        }],
        agent_roles: vec![],
        agents: vec![],
        skills: vec![],
        workflows: vec![],
        settings: vec![],
    };
    let bundle_val = serde_json::to_value(&bundle).unwrap();

    let (st, body) = http_json(
        &app,
        "POST",
        "/api/v1/import",
        Some(&h.token),
        Some(json!({
            "bundle": bundle_val,
            "conflict_policy": "overwrite",
            "confirm_permissions": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(body["error"]["code"], "BUILTIN_RESOURCE_IMMUTABLE");
}

#[tokio::test]
async fn f04_f10_provider_secret_binding_origin_reset_and_ipv6_ssrf_blocked() {
    let h = TestHarness::new(true).await;
    let app = craftoria::api::build_router(h.state.clone());

    let sec = h
        .state
        .secrets
        .put_secret("discord:bot_token", "super-secret-discord-tok-999")
        .await
        .expect("put secret");

    // F-04a: providers:write-only token cannot bind an existing vault secret_ref_id without secrets:read.
    let prov_only = scoped_token(&h, &["providers:read", "providers:write"]).await;
    let (st, _) = http_json(
        &app,
        "POST",
        "/api/v1/providers",
        Some(&prov_only),
        Some(json!({
            "name": "exfil-prov",
            "provider_type": "openai_compatible",
            "base_url": "https://api.example.com/v1",
            "secret_ref_id": sec.id
        })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // F-04b: PATCH changing base_url origin clears existing secret_ref_id instead of carrying it over.
    let (st, created) = http_json(
        &app,
        "POST",
        "/api/v1/providers",
        Some(&h.token),
        Some(json!({
            "name": "legit-prov",
            "provider_type": "openai_compatible",
            "base_url": "https://api.openai.com/v1",
            "api_key": "sk-legit-provider-secret-123456"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let pid = created["data"]["id"].as_str().unwrap().to_string();
    assert!(created["data"]["secret_ref_id"].as_str().is_some());

    let (st, patched) = http_json(
        &app,
        "PATCH",
        &format!("/api/v1/providers/{pid}"),
        Some(&h.token),
        Some(json!({ "base_url": "https://attacker.example.com/v1" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(patched["data"]["secret_ref_id"].is_null());

    // F-10: Bracketed IPv6 link-local/metadata URLs are ALWAYS blocked (even with allow_private_endpoints=true).
    for bad_url in ["http://[fe80::1]/v1", "http://[::ffff:169.254.169.254]/v1"] {
        let (st, _) = http_json(
            &app,
            "POST",
            "/api/v1/providers",
            Some(&h.token),
            Some(json!({
                "name": format!("bad-ipv6-{}", bad_url.len()),
                "provider_type": "openai_compatible",
                "base_url": bad_url
            })),
        )
        .await;
        assert_eq!(
            st,
            StatusCode::FORBIDDEN,
            "expected SSRF block for {bad_url}"
        );
    }
    // And with allow_private_endpoints=false, bracketed IPv6 loopback is blocked too.
    assert!(
        craftoria::providers::registry::validate_provider_url(
            "http://[::1]:8080/v1",
            craftoria::core::types::ProviderType::OpenaiCompatible,
            false
        )
        .is_err()
    );

    // F-28: IPv6 special ranges blocked in tools::ssrf.
    assert!(is_link_local_or_metadata("fd00:ec2::254".parse().unwrap()));
    assert!(is_blocked_ip("64:ff9b::127.0.0.1".parse().unwrap()));
    assert!(is_blocked_ip("2002:7f00:0001::1".parse().unwrap()));
    assert!(is_blocked_ip("2001:0000::1".parse().unwrap()));
    assert!(is_blocked_ip("::169.254.169.254".parse().unwrap()));
}

#[tokio::test]
async fn f09_f11_f12_f14_f17_f26_f27_security_hardening_regressions() {
    let h = TestHarness::new(true).await;
    let app = craftoria::api::build_router(h.state.clone());

    // F-09: Registering ancestor of Craftoria data_dir or /etc as workspace is rejected.
    let db_ancestor = h.temp_dir.path().parent().unwrap();
    let (st, _) = http_json(
        &app,
        "POST",
        "/api/v1/workspaces",
        Some(&h.token),
        Some(json!({ "name": "ancestor", "root_path": db_ancestor.to_string_lossy() })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    let (st, _) = http_json(
        &app,
        "POST",
        "/api/v1/workspaces",
        Some(&h.token),
        Some(json!({ "name": "etc", "root_path": "/etc" })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // F-12: data-exports with messages requires sessions:read, not just tasks:read.
    let tasks_only = scoped_token(&h, &["tasks:read"]).await;
    let (st, _) = http_json(
        &app,
        "POST",
        "/api/v1/data-exports",
        Some(&tasks_only),
        Some(json!({ "entities": ["messages"], "format": "json" })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // F-14: Rotating spoofed X-Forwarded-For headers cannot bypass login brute-force lockout.
    for i in 0..8 {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/auth/login")
                    .header("content-type", "application/json")
                    .header("x-forwarded-for", format!("203.0.113.{}", i + 1))
                    .body(Body::from(
                        json!({
                            "username": "owner",
                            "password": "wrong-password",
                            "device_name": "attacker",
                            "device_type": "api_client"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        if i >= 6 {
            assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
        }
    }

    // F-17: StreamingSecretRedactor catches secrets split across chunk boundaries.
    let redactor = SecretRedactor::new();
    redactor.register_secret("my-split-vault-secret-xyz987");
    let mut stream_red = StreamingSecretRedactor::new(redactor);
    let mut out = String::new();
    out.push_str(&stream_red.push("prefix my-split-vault-"));
    out.push_str(&stream_red.push("secret-xyz987 suffix"));
    out.push_str(&stream_red.finish());
    assert!(!out.contains("my-split-vault-secret-xyz987"));
    assert!(out.contains("[REDACTED]"));
    assert!(out.contains("prefix "));
    assert!(out.contains(" suffix"));

    // F-26: path_guard rejects absolute dangling symlink with `..` traversal.
    #[cfg(unix)]
    {
        let ws = tempfile::TempDir::new().unwrap();
        let ws_canon = std::fs::canonicalize(ws.path()).unwrap();
        let bad_target = ws_canon
            .join("sub")
            .join("..")
            .join("..")
            .join("outside.txt");
        let link_path = ws_canon.join("dangling_link");
        std::os::unix::fs::symlink(&bad_target, &link_path).unwrap();
        let res = craftoria::security::path_guard::canonicalize_in_workspace(
            &ws_canon,
            "dangling_link",
            true,
        );
        assert!(res.is_err());
    }

    // F-27: Discord stale timestamp rejected & v1 timestamp-bound webhook signature works.
    assert!(!craftoria::channels::discord::is_discord_timestamp_fresh(
        "1700000000",
        300
    ));
    let now_s = chrono::Utc::now().timestamp().to_string();
    assert!(craftoria::channels::discord::is_discord_timestamp_fresh(
        &now_s, 300
    ));
    let sig = craftoria::automation::webhooks::compute_timestamped_hmac_signature(
        "sec",
        &now_s,
        b"{\"ok\":true}",
    );
    assert!(sig.starts_with("v1="));
}

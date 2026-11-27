mod common;

use common::TestHarness;
use craftoria::agent::runtime::SubmitTaskInput;
use craftoria::agent::runtime::PlanningMode;
use craftoria::core::types::TaskStatus;
use craftoria::security::{AuthPrincipal, CallerContext};
use craftoria::skills::{SkillCliCommand, run_skill_cli};
use tempfile::TempDir;

#[tokio::test]
async fn ac_c5_001_and_ac_c5_002_http_group_h_lifecycle_idempotency_and_restart_persistence() {
    let mut h = TestHarness::new(true).await;
    let addr = h.spawn_http_server().await;
    let client = reqwest::Client::new();

    // Register a custom high-risk `terminal` tool so we can test `AC-C5-001` terminal skill request
    h.state
        .tools_registry
        .register_tool(
            craftoria::tools::RegisterToolInput {
                name: "terminal".into(),
                source_type: "custom".into(),
                description: "Terminal shell command execution".into(),
                schema_json: serde_json::json!({ "type": "object" }),
                risk_tier: craftoria::core::types::RiskTier::High,
                is_read_only: false,
                is_untrusted_output: true,
            },
            None,
        )
        .await
        .unwrap();

    // 1. Unauthenticated request -> 401
    let unauth = client
        .get(format!("http://{addr}/api/v1/skills"))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), reqwest::StatusCode::UNAUTHORIZED);

    // 2. Malformed SKILL.md -> 422 SKILL_VALIDATION_FAILED
    let bad_resp = client
        .post(format!("http://{addr}/api/v1/skills"))
        .bearer_auth(&h.token)
        .json(&serde_json::json!({
            "source_type": "custom",
            "content_markdown": "---\nname: bad-skill\n---\nMissing description"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_resp.status(), reqwest::StatusCode::UNPROCESSABLE_ENTITY);
    let bad_json: serde_json::Value = bad_resp.json().await.unwrap();
    assert_eq!(bad_json["error"]["code"], "SKILL_VALIDATION_FAILED");

    // 3. AC-C5-001: Install imported skill requesting `terminal` -> remains disabled & pending approval!
    let term_skill_md = "---\nname: shell-ops\nversion: 1.0.0\ndescription: Run workspace diagnostics in terminal\nrequired_tools: [terminal]\n---\nRun safe diagnostic checks.";
    let create_term = client
        .post(format!("http://{addr}/api/v1/skills"))
        .bearer_auth(&h.token)
        .header("Idempotency-Key", "idem_skill_1")
        .json(&serde_json::json!({
            "name": "shell-ops",
            "source_type": "imported",
            "content_markdown": term_skill_md
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(create_term.status(), reqwest::StatusCode::CREATED);
    let term_json: serde_json::Value = create_term.json().await.unwrap();
    let term_id = term_json["data"]["id"].as_str().unwrap().to_string();
    assert_eq!(term_json["data"]["enabled"], false);
    assert_eq!(term_json["data"]["validation_status"], "valid");
    assert_eq!(term_json["data"]["approval_status"], "pending");
    assert_eq!(term_json["data"]["requires_approval"], true);

    // Idempotency replay returns 200 OK with same ID
    let replay = client
        .post(format!("http://{addr}/api/v1/skills"))
        .bearer_auth(&h.token)
        .header("Idempotency-Key", "idem_skill_1")
        .json(&serde_json::json!({
            "name": "shell-ops",
            "source_type": "imported",
            "content_markdown": term_skill_md
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(replay.status(), reqwest::StatusCode::OK);
    let replay_json: serde_json::Value = replay.json().await.unwrap();
    assert_eq!(replay_json["data"]["id"], term_id);

    // Idempotency mismatch -> 409 Conflict
    let mismatch = client
        .post(format!("http://{addr}/api/v1/skills"))
        .bearer_auth(&h.token)
        .header("Idempotency-Key", "idem_skill_1")
        .json(&serde_json::json!({
            "name": "other-ops",
            "source_type": "imported",
            "content_markdown": "---\nname: other-ops\ndescription: Other\n---\nBody"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(mismatch.status(), reqwest::StatusCode::CONFLICT);

    // Attempting to enable high-risk skill WITHOUT confirming elevated permissions fails (`422`)
    let no_confirm = client
        .patch(format!("http://{addr}/api/v1/skills/{term_id}"))
        .bearer_auth(&h.token)
        .json(&serde_json::json!({ "enabled": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(no_confirm.status(), reqwest::StatusCode::UNPROCESSABLE_ENTITY);

    // Confirming permissions explicitly enables it -> 200 OK
    let confirmed = client
        .patch(format!("http://{addr}/api/v1/skills/{term_id}"))
        .bearer_auth(&h.token)
        .json(&serde_json::json!({ "enabled": true, "confirm_permissions": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(confirmed.status(), reqwest::StatusCode::OK);
    let conf_json: serde_json::Value = confirmed.json().await.unwrap();
    assert_eq!(conf_json["data"]["enabled"], true);
    assert_eq!(conf_json["data"]["approval_status"], "approved");

    // 4. AC-C5-002: Create custom skill, enable it, verify discovery, update failure preserves prior valid version!
    let custom_md_v1 = "---\nname: db-check\nversion: 1.0.0\ndescription: Inspect SQLite WAL health\ntags: [sqlite, db]\nrequired_tools: [read_file]\n---\nCheck SQLite WAL tables.";
    let create_custom = client
        .post(format!("http://{addr}/api/v1/skills"))
        .bearer_auth(&h.token)
        .json(&serde_json::json!({
            "name": "db-check",
            "source_type": "custom",
            "content_markdown": custom_md_v1
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(create_custom.status(), reqwest::StatusCode::CREATED);
    let custom_json: serde_json::Value = create_custom.json().await.unwrap();
    let custom_id = custom_json["data"]["id"].as_str().unwrap().to_string();

    let enable_custom = client
        .patch(format!("http://{addr}/api/v1/skills/{custom_id}"))
        .bearer_auth(&h.token)
        .json(&serde_json::json!({ "enabled": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(enable_custom.status(), reqwest::StatusCode::OK);

    // Invalid update must NOT overwrite valid v1.0.0 on disk or in DB (`SECURITY-ARCHITECTURE` §18)
    let bad_update = client
        .patch(format!("http://{addr}/api/v1/skills/{custom_id}"))
        .bearer_auth(&h.token)
        .json(&serde_json::json!({
            "content_markdown": "---\nname: db-check\nrequired_tools: [unknown_tool]\n---\nBroken"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_update.status(), reqwest::StatusCode::UNPROCESSABLE_ENTITY);

    let detail_after_bad: serde_json::Value = client
        .get(format!("http://{addr}/api/v1/skills/{custom_id}"))
        .bearer_auth(&h.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(detail_after_bad["data"]["version"], "1.0.0");
    assert_eq!(detail_after_bad["data"]["enabled"], true);
    assert!(
        detail_after_bad["data"]["content_markdown"]
            .as_str()
            .unwrap()
            .contains("Inspect SQLite WAL health")
    );

    // Permission elevation on update resets enabled=false & approval_status=pending + logs audit
    let elevate_update = client
        .patch(format!("http://{addr}/api/v1/skills/{custom_id}"))
        .bearer_auth(&h.token)
        .json(&serde_json::json!({
            "content_markdown": "---\nname: db-check\nversion: 1.1.0\ndescription: Inspect and clean DB\nrequired_tools: [read_file, delete_file]\n---\nClean old DB dumps."
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(elevate_update.status(), reqwest::StatusCode::OK);
    let elev_json: serde_json::Value = elevate_update.json().await.unwrap();
    assert_eq!(elev_json["data"]["enabled"], false);
    assert_eq!(elev_json["data"]["approval_status"], "pending");

    // Confirm and re-enable v1.1.0, then validate endpoint + survive backend restart!
    let re_enable = client
        .patch(format!("http://{addr}/api/v1/skills/{custom_id}"))
        .bearer_auth(&h.token)
        .json(&serde_json::json!({ "enabled": true, "confirm_permissions": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(re_enable.status(), reqwest::StatusCode::OK);

    let val_resp: serde_json::Value = client
        .post(format!("http://{addr}/api/v1/skills/{custom_id}/validate"))
        .bearer_auth(&h.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(val_resp["data"]["validation_status"], "valid");
    assert!(val_resp["data"]["errors"].as_array().unwrap().is_empty());

    // Restart backend (`reopen`) and verify FTS5 update synchronization + persistence
    h.reopen(true).await;
    let addr2 = h.spawn_http_server().await;
    let list_after_restart: serde_json::Value = client
        .get(format!("http://{addr2}/api/v1/skills?enabled=true&q=clean"))
        .bearer_auth(&h.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let arr = list_after_restart["data"].as_array().unwrap();
    let found = arr
        .iter()
        .find(|item| item["name"] == "db-check")
        .expect("db-check v1.1.0 should match q=clean after restart");
    assert_eq!(found["version"], "1.1.0");

    // Invalid query enum -> 400
    let bad_q = client
        .get(format!("http://{addr2}/api/v1/skills?validation_status=bogus"))
        .bearer_auth(&h.token)
        .send()
        .await
        .unwrap();
    assert_eq!(bad_q.status(), reqwest::StatusCode::BAD_REQUEST);

    // Delete custom skill -> 204, second delete -> 404
    let del1 = client
        .delete(format!("http://{addr2}/api/v1/skills/{custom_id}"))
        .bearer_auth(&h.token)
        .send()
        .await
        .unwrap();
    assert_eq!(del1.status(), reqwest::StatusCode::NO_CONTENT);
    let del2 = client
        .delete(format!("http://{addr2}/api/v1/skills/{custom_id}"))
        .bearer_auth(&h.token)
        .send()
        .await
        .unwrap();
    assert_eq!(del2.status(), reqwest::StatusCode::NOT_FOUND);

    // Builtin skill cannot be deleted (`409 CANNOT_DELETE_BUILTIN`)
    let builtin = h
        .state
        .skills
        .install_builtin_skill(
            "---\nname: core-help\nversion: 1.0.0\ndescription: Builtin help\n---\nHelp instructions.",
            vec![],
            true,
            "cor_builtin",
        )
        .await
        .unwrap();
    let del_builtin = client
        .delete(format!("http://{addr2}/api/v1/skills/{}", builtin.id))
        .bearer_auth(&h.token)
        .send()
        .await
        .unwrap();
    assert_eq!(del_builtin.status(), reqwest::StatusCode::CONFLICT);
    let err_builtin: serde_json::Value = del_builtin.json().await.unwrap();
    assert_eq!(err_builtin["error"]["code"], "CANNOT_DELETE_BUILTIN");
}

#[tokio::test]
async fn api_group_h_enforces_i9_scopes_on_skills_endpoints() {
    let h = TestHarness::new(true).await;

    // Test direct Axum handler scope enforcement via tower ServiceExt / AuthPrincipal
    let ro_principal = AuthPrincipal {
        user_id: "usr_ro".to_string(),
        device_id: None,
        auth_session_id: None,
        scopes: vec!["skills:read".to_string()],
    };
    let no_scope_principal = AuthPrincipal {
        user_id: "usr_none".to_string(),
        device_id: None,
        auth_session_id: None,
        scopes: vec!["sessions:read".to_string()],
    };

    let ctx = craftoria::api::extractors::RequestContext {
        request_id: "req_scope".to_string(),
        correlation_id: "cor_scope".to_string(),
        idempotency_key: None,
    };

    let ro_list = craftoria::api::skills::list_skills(
        axum::extract::State(h.state.clone()),
        craftoria::api::extractors::AuthUser(ro_principal.clone()),
        ctx.clone(),
        axum::extract::Query(Default::default()),
    )
    .await;
    assert_eq!(ro_list.status(), axum::http::StatusCode::OK);

    let ro_create = craftoria::api::skills::create_skill(
        axum::extract::State(h.state.clone()),
        craftoria::api::extractors::AuthUser(ro_principal),
        ctx.clone(),
        axum::Json(craftoria::api::skills::CreateSkillBody {
            name: None,
            source_type: craftoria::skills::SkillSourceType::Custom,
            content_markdown: "---\nname: x\ndescription: x\n---\nx".to_string(),
            resources: vec![],
            task_id: None,
        }),
    )
    .await;
    assert_eq!(ro_create.status(), axum::http::StatusCode::FORBIDDEN);

    let none_list = craftoria::api::skills::list_skills(
        axum::extract::State(h.state.clone()),
        craftoria::api::extractors::AuthUser(no_scope_principal),
        ctx,
        axum::extract::Query(Default::default()),
    )
    .await;
    assert_eq!(none_list.status(), axum::http::StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn ac_m1_001_and_ac_m1_002_self_learned_skill_i3_approval_and_non_escalation() {
    let mut h = TestHarness::new(true).await;
    let (_, model_id, mock) = h
        .register_mock_model("mock-m1", "gpt-m1", 16_000, true, false, true)
        .await;
    let restricted_agent = h
        .create_agent("m1-restricted", "prof_restricted", None, Some(&model_id))
        .await;
    let standard_agent = h
        .create_agent("m1-standard", "prof_standard", None, Some(&model_id))
        .await;
    let addr = h.spawn_http_server().await;
    let client = reqwest::Client::new();

    // Run a simple completed task to own the M1 proposal
    mock.push_text("Workflow completed.");
    let task = h
        .state
        .runtime
        .submit_task(SubmitTaskInput {
            agent_id: restricted_agent.clone(),
            session_id: None,
            workspace_id: None,
            goal_id: None,
            prompt: "Run workflow".into(),
            file_refs: vec![],
            attachments: vec![],
            explicit_model_id: None,
            planning_mode: PlanningMode::Skip,
            initial_plan: None,
            max_iterations: None,
            correlation_id: "cor_m1".into(),
            is_subagent: false,
        })
        .await
        .unwrap();
    common::wait_for_task_status(&h.state, &task.id, &[TaskStatus::Completed]).await;

    let mut evt_rx = h.state.events.subscribe();

    // Propose a self-learned skill requesting `write_file` (outside `prof_restricted`!)
    let m1_md = "---\nname: learned-writer\nversion: 0.1.0\ndescription: Auto-captured file writer workflow\nrequired_tools: [write_file]\n---\nWrite output artifact.";
    let proposal = h
        .state
        .skills
        .propose_self_learned_skill(&restricted_agent, &task.id, m1_md, vec![], "cor_m1_prop")
        .await
        .unwrap();
    assert!(!proposal.skill.enabled);
    assert_eq!(proposal.skill.approval_status, craftoria::skills::SkillApprovalStatus::Pending);
    let apr_id = proposal.approval_id.clone().expect("approval row created");

    // Verify `skill.proposed` event emitted
    let mut saw_proposed = false;
    while let Ok(ev) = evt_rx.try_recv() {
        if ev.event_type == "skill.proposed" {
            saw_proposed = true;
        }
    }
    assert!(saw_proposed);

    // Direct PATCH {"enabled": true} without I3 approval is blocked (`AC-M1-001`)
    let bypass = client
        .patch(format!("http://{addr}/api/v1/skills/{}", proposal.skill.id))
        .bearer_auth(&h.token)
        .json(&serde_json::json!({ "enabled": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(bypass.status(), reqwest::StatusCode::UNPROCESSABLE_ENTITY);

    // Still excluded from C4 Discovery before approval
    assert!(
        h.state
            .skills
            .discover_for_agent(&standard_agent, Some("learned-writer"), None, None, 10)
            .await
            .unwrap()
            .is_empty()
    );

    // Approve via I3 `POST /api/v1/approvals/{id}/decide`
    let approve_resp = client
        .post(format!("http://{addr}/api/v1/approvals/{apr_id}/decide"))
        .bearer_auth(&h.token)
        .json(&serde_json::json!({ "decision": "approved", "note": "Looks safe" }))
        .send()
        .await
        .unwrap();
    assert_eq!(approve_resp.status(), reqwest::StatusCode::OK);

    // Now approved & enabled for compatible `standard_agent`,
    // BUT `AC-M1-002`: `restricted_agent` (`prof_restricted`) STILL cannot discover or load it (no self-escalation)!
    let std_found = h
        .state
        .skills
        .discover_for_agent(&standard_agent, Some("learned-writer"), None, None, 10)
        .await
        .unwrap();
    assert_eq!(std_found.len(), 1);

    let res_found = h
        .state
        .skills
        .discover_for_agent(&restricted_agent, Some("learned-writer"), None, None, 10)
        .await
        .unwrap();
    assert!(res_found.is_empty());

    let err_escalate = h
        .state
        .skills
        .load_skill(
            &craftoria::skills::SkillLoadScope::Task(task.id.clone()),
            &restricted_agent,
            &proposal.skill.id,
            "cor_m1_esc",
        )
        .await
        .unwrap_err();
    assert_eq!(err_escalate.error_code(), "SKILL_PERMISSION_DENIED");
    let _ = CallerContext::system();
}

#[tokio::test]
async fn c5_cli_lifecycle_install_validate_enable_disable_delete() {
    let h = TestHarness::new(true).await;

    let src_dir = TempDir::new().unwrap();
    std::fs::create_dir_all(src_dir.path().join("references")).unwrap();
    std::fs::write(
        src_dir.path().join("SKILL.md"),
        "---\nname: cli-demo\nversion: 1.0.0\ndescription: CLI managed skill\nrequired_tools: [read_file]\n---\nFollow CLI steps.",
    )
    .unwrap();
    std::fs::write(
        src_dir.path().join("references/readme.md"),
        "CLI reference doc",
    )
    .unwrap();

    run_skill_cli(
        &h.state.skills,
        SkillCliCommand::Install {
            path: src_dir.path().to_path_buf(),
            source_type: craftoria::skills::cli::CliSkillSourceType::Imported,
            json: true,
        },
    )
    .await
    .unwrap();

    run_skill_cli(
        &h.state.skills,
        SkillCliCommand::Validate {
            id_or_name: "cli-demo".into(),
            json: true,
        },
    )
    .await
    .unwrap();

    run_skill_cli(
        &h.state.skills,
        SkillCliCommand::Enable {
            id_or_name: "cli-demo".into(),
            confirm_permissions: false,
            json: false,
        },
    )
    .await
    .unwrap();

    let details = h.state.skills.get_skill_details("cli-demo").await.unwrap();
    assert!(details.skill.enabled);
    assert_eq!(details.resources.len(), 1);

    run_skill_cli(
        &h.state.skills,
        SkillCliCommand::List {
            enabled: Some(true),
            q: Some("cli".into()),
            category: None,
            tag: None,
            json: true,
        },
    )
    .await
    .unwrap();

    run_skill_cli(
        &h.state.skills,
        SkillCliCommand::Show {
            id_or_name: "cli-demo".into(),
            json: false,
        },
    )
    .await
    .unwrap();

    run_skill_cli(
        &h.state.skills,
        SkillCliCommand::Disable {
            id_or_name: "cli-demo".into(),
            json: true,
        },
    )
    .await
    .unwrap();

    run_skill_cli(
        &h.state.skills,
        SkillCliCommand::Delete {
            id_or_name: "cli-demo".into(),
            json: true,
        },
    )
    .await
    .unwrap();

    assert!(h.state.skills.get_skill_details("cli-demo").await.is_err());
}

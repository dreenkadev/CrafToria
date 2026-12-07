mod common;

use std::path::{Path, PathBuf};
use std::process::Command as StdCommand;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::json;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

use common::{TestHarness, wait_for_task_status};
use craftoria::AppState;
use craftoria::CraftoriaPorts;
use craftoria::agent::runtime::{PlanningMode, SubmitTaskInput};
use craftoria::agent::session::CreateSessionInput;
use craftoria::core::new_id;
use craftoria::core::types::{RiskTier, TaskStatus};
use craftoria::memory::{CreateMemoryInput, MemoryRuntimePort, MemoryScope};
use craftoria::providers::adapters::mock::MockTurn;
use craftoria::providers::{TokenUsage, ToolCallRequest};
use craftoria::security::{ApprovalDecision, CallerContext, PermissionDecision};
use craftoria::tools::{ToolContext, ToolExecutor};

async fn http_json(
    app: &axum::Router,
    method: &str,
    uri: &str,
    token: &str,
    body: Option<serde_json::Value>,
) -> (StatusCode, serde_json::Value) {
    http_json_with_headers(app, method, uri, token, &[], body).await
}

async fn http_json_with_headers(
    app: &axum::Router,
    method: &str,
    uri: &str,
    token: &str,
    extra_headers: &[(&str, &str)],
    body: Option<serde_json::Value>,
) -> (StatusCode, serde_json::Value) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json");
    for (k, v) in extra_headers {
        builder = builder.header(*k, *v);
    }
    let req_body = match body {
        Some(v) => Body::from(v.to_string()),
        None => Body::empty(),
    };
    let req = builder.body(req_body).expect("build request");
    let resp = app.clone().oneshot(req).await.expect("oneshot response");
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 4 * 1024 * 1024)
        .await
        .expect("read body");
    let json_val = serde_json::from_slice(&bytes)
        .unwrap_or(json!({ "_raw": String::from_utf8_lossy(&bytes) }));
    (status, json_val)
}

async fn http_bytes(
    app: &axum::Router,
    uri: &str,
    token: &str,
) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let req = Request::builder()
        .method("GET")
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .expect("build request");
    let resp = app.clone().oneshot(req).await.expect("oneshot response");
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = axum::body::to_bytes(resp.into_body(), 4 * 1024 * 1024)
        .await
        .expect("read body")
        .to_vec();
    (status, headers, bytes)
}

async fn seed_session_and_task(
    state: &craftoria::AppState,
    agent_id: &str,
    workspace_id: Option<&str>,
) -> (String, String) {
    let sess_id = format!("sess_{}", new_id());
    let task_id = format!("tsk_{}", new_id());
    let corr_id = format!("corr_{}", new_id());

    let mut tx = state.db.begin_write().await.expect("begin write");
    sqlx::query(
        "INSERT INTO sessions (id, agent_id, workspace_id, title) VALUES (?1, ?2, ?3, 'Category G Test')",
    )
    .bind(&sess_id)
    .bind(agent_id)
    .bind(workspace_id)
    .execute(&mut *tx)
    .await
    .expect("insert session");

    sqlx::query(
        "INSERT INTO tasks (id, session_id, agent_id, workspace_id, prompt_redacted, status, correlation_id) \
         VALUES (?1, ?2, ?3, ?4, 'category g test', 'RUNNING', ?5)",
    )
    .bind(&task_id)
    .bind(&sess_id)
    .bind(agent_id)
    .bind(workspace_id)
    .bind(&corr_id)
    .execute(&mut *tx)
    .await
    .expect("insert task");

    tx.commit().await.expect("commit seeded session/task");
    (sess_id, task_id)
}

fn build_tool_executor(state: &craftoria::AppState) -> ToolExecutor {
    ToolExecutor::new(
        state.db.clone(),
        state.tools_registry.clone(),
        state.permissions.clone(),
        state.approvals.clone(),
        state.audit.clone(),
        state.redactor.clone(),
        state.events.clone(),
        Duration::from_secs(state.config.runtime.tool_timeout_secs),
        Duration::from_secs(5),
        state.config.runtime.tool_output_cap_bytes,
    )
    .with_managers(state.process_manager.clone(), state.browser_manager.clone())
}

fn run_git_cmd(dir: &Path, args: &[&str]) -> String {
    let out = StdCommand::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Test User")
        .env("GIT_AUTHOR_EMAIL", "test@craftoria.local")
        .env("GIT_COMMITTER_NAME", "Test User")
        .env("GIT_COMMITTER_EMAIL", "test@craftoria.local")
        .output()
        .expect("run git command");
    assert!(
        out.status.success(),
        "git {:?} failed: stdout={} stderr={}",
        args,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

// ============================================================================
// Migration 0008 + G1 — Workspace Management, Persistence & Isolation
// ============================================================================

#[tokio::test]
async fn ac_g1_001_workspace_crud_restart_persistence_and_delete_preserves_disk_files() {
    let mut h = TestHarness::new(true).await;
    let project_dir = h.temp_dir.path().join("project_alpha");
    std::fs::create_dir_all(project_dir.join("src")).unwrap();
    let keep_file = project_dir.join("src/keep.rs");
    std::fs::write(&keep_file, "fn main() {}\n").unwrap();

    let app = h.state.router();

    // 0. Verify migration 0008 succeeded & seeded Category G tools.
    let mig_ok: i64 = sqlx::query_scalar("SELECT success FROM _sqlx_migrations WHERE version = 8")
        .fetch_one(h.state.db.read_pool())
        .await
        .expect("migration 0008 row");
    assert_eq!(mig_ok, 1);

    // 1. AuthN / AuthZ (`I8`, `I9`): unauthenticated fails 401; missing `workspaces:write` gets 403.
    let (unauth_st, _) = http_json(&app, "GET", "/api/v1/workspaces", "bad_token", None).await;
    assert_eq!(unauth_st, StatusCode::UNAUTHORIZED);

    let ro_resp = craftoria::api::workspaces::create_workspace(
        axum::extract::State(h.state.clone()),
        craftoria::api::extractors::AuthUser(craftoria::security::AuthPrincipal {
            user_id: "usr_ro".into(),
            device_id: None,
            auth_session_id: None,
            scopes: vec!["workspaces:read".into()],
        }),
        craftoria::api::extractors::RequestContext {
            request_id: "req_ro".into(),
            correlation_id: "cor_ro".into(),
            idempotency_key: None,
        },
        axum::Json(craftoria::workspace::CreateWorkspaceInput {
            name: "blocked".into(),
            root_path: project_dir.display().to_string(),
            description: None,
            default_profile_id: None,
        }),
    )
    .await;
    assert_eq!(ro_resp.status(), StatusCode::FORBIDDEN);
    let ro_bytes = axum::body::to_bytes(ro_resp.into_body(), usize::MAX)
        .await
        .expect("forb body bytes");
    let forb_body: serde_json::Value = serde_json::from_slice(&ro_bytes).expect("forb json");
    assert_eq!(forb_body["error"]["code"], "INSUFFICIENT_SCOPE");

    // 2. Reject invalid paths (non-existent, file rather than directory, filesystem root, DB dir).
    let missing_dir = h.temp_dir.path().join("does_not_exist");
    let (bad_st, bad_body) = http_json(
        &app,
        "POST",
        "/api/v1/workspaces",
        &h.token,
        Some(json!({ "name": "bad", "root_path": missing_dir })),
    )
    .await;
    assert_eq!(bad_st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(bad_body["error"]["code"], "INVALID_WORKSPACE_PATH");

    let (file_st, _) = http_json(
        &app,
        "POST",
        "/api/v1/workspaces",
        &h.token,
        Some(json!({ "name": "badfile", "root_path": keep_file })),
    )
    .await;
    assert_eq!(file_st, StatusCode::UNPROCESSABLE_ENTITY);

    let (root_st, _) = http_json(
        &app,
        "POST",
        "/api/v1/workspaces",
        &h.token,
        Some(json!({ "name": "sysroot", "root_path": "/" })),
    )
    .await;
    assert_eq!(root_st, StatusCode::FORBIDDEN);

    let (db_dir_st, _) = http_json(
        &app,
        "POST",
        "/api/v1/workspaces",
        &h.token,
        Some(json!({ "name": "dbdir", "root_path": h.temp_dir.path() })),
    )
    .await;
    assert_eq!(db_dir_st, StatusCode::FORBIDDEN);

    // 3. Create workspace with Idempotency-Key (`201 Created`).
    let (create_st, create_body) = http_json_with_headers(
        &app,
        "POST",
        "/api/v1/workspaces",
        &h.token,
        &[("idempotency-key", "ws-create-idem-1")],
        Some(json!({
            "name": "alpha",
            "root_path": project_dir,
            "description": "Primary Rust project",
            "default_profile_id": "prof_standard"
        })),
    )
    .await;
    assert_eq!(create_st, StatusCode::CREATED, "create ws: {create_body}");
    let ws_id = create_body["data"]["id"].as_str().unwrap().to_string();
    assert_eq!(create_body["data"]["accessible"], true);

    // Replay with same Idempotency-Key returns cached 201 without creating a duplicate.
    let (replay_st, replay_body) = http_json_with_headers(
        &app,
        "POST",
        "/api/v1/workspaces",
        &h.token,
        &[("idempotency-key", "ws-create-idem-1")],
        Some(json!({
            "name": "alpha",
            "root_path": project_dir,
            "description": "Primary Rust project",
            "default_profile_id": "prof_standard"
        })),
    )
    .await;
    assert_eq!(replay_st, StatusCode::CREATED);
    assert_eq!(replay_body["data"]["id"], ws_id);

    // Duplicate name / root_path without idempotency returns 409 Conflict.
    let (dup_st, dup_body) = http_json(
        &app,
        "POST",
        "/api/v1/workspaces",
        &h.token,
        Some(json!({ "name": "alpha", "root_path": project_dir })),
    )
    .await;
    assert_eq!(dup_st, StatusCode::CONFLICT);
    assert_eq!(dup_body["error"]["code"], "WORKSPACE_CONFLICT");

    // 4. List, inspect, update, and verify persistence across restart (`AC-G1-001`).
    let (list_st, list_body) = http_json(&app, "GET", "/api/v1/workspaces", &h.token, None).await;
    assert_eq!(list_st, StatusCode::OK);
    assert_eq!(list_body["data"].as_array().unwrap().len(), 1);

    let (patch_st, patch_body) = http_json(
        &app,
        "PATCH",
        &format!("/api/v1/workspaces/{ws_id}"),
        &h.token,
        Some(json!({
            "name": "alpha-renamed",
            "description": "Updated description",
            "default_profile_id": "prof_trusted"
        })),
    )
    .await;
    assert_eq!(patch_st, StatusCode::OK, "patch ws: {patch_body}");
    assert_eq!(patch_body["data"]["name"], "alpha-renamed");
    assert_eq!(patch_body["data"]["default_profile_id"], "prof_trusted");

    // Integrate with Project Memory (`B3`) and Sessions (`A9`).
    let mut mem_input = CreateMemoryInput::new(
        MemoryScope::project(&ws_id),
        "Always use atomic writes in project alpha.",
    );
    mem_input.tags = vec!["conventions".into()];
    let mem_res = h
        .state
        .memory
        .store_memory(
            &CallerContext::owner("owner", ["memories:write"]),
            mem_input,
        )
        .await;
    assert!(
        mem_res.is_ok(),
        "B3 project memory write failed: {mem_res:?}"
    );

    h.reopen(true).await;
    let app2 = h.state.router();

    let (get_st, get_body) = http_json(
        &app2,
        "GET",
        &format!("/api/v1/workspaces/{ws_id}"),
        &h.token,
        None,
    )
    .await;
    assert_eq!(get_st, StatusCode::OK);
    assert_eq!(get_body["data"]["name"], "alpha-renamed");

    // 5. Unregister workspace -> returns 204 and does NOT delete project files on disk!
    let (del_st, _) = http_json(
        &app2,
        "DELETE",
        &format!("/api/v1/workspaces/{ws_id}"),
        &h.token,
        None,
    )
    .await;
    assert_eq!(del_st, StatusCode::NO_CONTENT);
    assert!(
        keep_file.exists(),
        "deleting workspace registration must NEVER delete project files on disk"
    );
    assert_eq!(
        std::fs::read_to_string(&keep_file).unwrap(),
        "fn main() {}\n"
    );

    let (missing_st, _) = http_json(
        &app2,
        "GET",
        &format!("/api/v1/workspaces/{ws_id}"),
        &h.token,
        None,
    )
    .await;
    assert_eq!(missing_st, StatusCode::NOT_FOUND);
}

// ============================================================================
// G2 & G7 — File Read, Write, Edit, Boundary Checks & Automatic Checkpoints
// ============================================================================

#[tokio::test]
async fn ac_g2_001_workspace_file_api_and_d2_tools_with_g7_checkpoints_and_boundary_guards() {
    let h = TestHarness::new(true).await;
    let (ws_id, ws_root) = h.create_workspace("g2_ws").await;
    let outside_dir = h.temp_dir.path().join("outside_g2");
    std::fs::create_dir_all(&outside_dir).unwrap();
    let outside_file = outside_dir.join("secret.txt");
    std::fs::write(&outside_file, "TOP_SECRET").unwrap();

    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside_file, ws_root.join("sym_escape.txt")).unwrap();

    let app = h.state.router();

    // 1. Write file via PUT /api/v1/workspaces/{id}/files/content -> creates G7 checkpoint + writes atomically.
    let (put1_st, put1_body) = http_json(
        &app,
        "PUT",
        &format!("/api/v1/workspaces/{ws_id}/files/content"),
        &h.token,
        Some(json!({ "path": "docs/notes.md", "content": "line 1\nline 2\nline 3\n" })),
    )
    .await;
    assert_eq!(put1_st, StatusCode::OK, "put1: {put1_body}");
    let chk1 = put1_body["data"]["checkpoint_id"]
        .as_str()
        .unwrap()
        .to_string();
    let sha1 = put1_body["data"]["sha256"].as_str().unwrap().to_string();

    // 2. Read file content & line range via API.
    let (rd_st, rd_body) = http_json(
        &app,
        "GET",
        &format!(
            "/api/v1/workspaces/{ws_id}/files/content?path=docs/notes.md&start_line=2&end_line=3"
        ),
        &h.token,
        None,
    )
    .await;
    assert_eq!(rd_st, StatusCode::OK);
    assert_eq!(rd_body["data"]["content"], "line 2\nline 3");

    // Optimistic concurrency conflict check (`expected_sha256` mismatch -> 409).
    let (conf_st, conf_body) = http_json(
        &app,
        "PUT",
        &format!("/api/v1/workspaces/{ws_id}/files/content"),
        &h.token,
        Some(json!({
            "path": "docs/notes.md",
            "content": "clobber",
            "expected_sha256": "deadbeef"
        })),
    )
    .await;
    assert_eq!(conf_st, StatusCode::CONFLICT);
    assert_eq!(conf_body["error"]["code"], "FILE_CONFLICT");

    // Valid expected_sha256 succeeds and creates second checkpoint.
    let (put2_st, put2_body) = http_json(
        &app,
        "PUT",
        &format!("/api/v1/workspaces/{ws_id}/files/content"),
        &h.token,
        Some(json!({
            "path": "docs/notes.md",
            "content": "updated v2\n",
            "expected_sha256": sha1
        })),
    )
    .await;
    assert_eq!(put2_st, StatusCode::OK);
    let chk2 = put2_body["data"]["checkpoint_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(chk1, chk2);

    // 3. Binary file read rejected cleanly (`NON_UTF8_FILE`).
    std::fs::write(ws_root.join("blob.bin"), [0u8, 159, 146, 150]).unwrap();
    let (bin_st, bin_body) = http_json(
        &app,
        "GET",
        &format!("/api/v1/workspaces/{ws_id}/files/content?path=blob.bin"),
        &h.token,
        None,
    )
    .await;
    assert_eq!(bin_st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(bin_body["error"]["code"], "NON_UTF8_FILE");

    // 4. Boundary violation via HTTP API (`../`, symlink) -> 403 + I7 audit log.
    for bad_path in ["../outside_g2/secret.txt", "sym_escape.txt"] {
        let (esc_st, esc_body) = http_json(
            &app,
            "GET",
            &format!("/api/v1/workspaces/{ws_id}/files/content?path={bad_path}"),
            &h.token,
            None,
        )
        .await;
        assert_eq!(
            esc_st,
            StatusCode::FORBIDDEN,
            "expected 403 for {bad_path}: {esc_body}"
        );
        assert_eq!(esc_body["error"]["code"], "WORKSPACE_BOUNDARY_VIOLATION");
    }

    // 5. Agent D2 `edit_file` tool creates G7 checkpoint and modifies only target block (`AC-G2-001`).
    let agent_id = h
        .create_agent("g2-agent", "prof_trusted", Some(&ws_id), None)
        .await;
    let (sess_id, task_id) = seed_session_and_task(&h.state, &agent_id, Some(&ws_id)).await;
    let exec = build_tool_executor(&h.state);
    let ctx = ToolContext {
        task_id: task_id.clone(),
        agent_id,
        session_id: Some(sess_id),
        workspace_id: Some(ws_id.clone()),
        workspace_root: Some(ws_root.clone()),
        correlation_id: format!("corr_{}", new_id()),
    };

    std::fs::write(
        ws_root.join("app.toml"),
        "port = 8080\nhost = \"127.0.0.1\"\n",
    )
    .unwrap();
    let edit_out = exec
        .execute(
            &ctx,
            "g2_edit",
            "edit_file",
            json!({
                "path": "app.toml",
                "target": "port = 8080",
                "replacement": "port = 9090"
            }),
            "prof_trusted",
            CancellationToken::new(),
        )
        .await
        .expect("edit_file");
    assert!(
        edit_out.succeeded,
        "edit_file failed: {}",
        edit_out.output_for_model
    );
    let edit_json: serde_json::Value = serde_json::from_str(&edit_out.output_for_model).unwrap();
    assert!(edit_json["checkpoint_id"].as_str().is_some());
    assert_eq!(
        std::fs::read_to_string(ws_root.join("app.toml")).unwrap(),
        "port = 9090\nhost = \"127.0.0.1\"\n"
    );

    // Failed edit (`TARGET_NOT_FOUND`) must NOT leave a spurious checkpoint or corrupt file.
    let ckpt_count_before: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM checkpoints WHERE workspace_id = ?")
            .bind(&ws_id)
            .fetch_one(h.state.db.read_pool())
            .await
            .unwrap();
    let bad_edit = exec
        .execute(
            &ctx,
            "g2_bad_edit",
            "edit_file",
            json!({
                "path": "app.toml",
                "target": "nonexistent_key = true",
                "replacement": "x"
            }),
            "prof_trusted",
            CancellationToken::new(),
        )
        .await
        .expect("bad edit");
    assert!(!bad_edit.succeeded);
    let ckpt_count_after: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM checkpoints WHERE workspace_id = ?")
            .bind(&ws_id)
            .fetch_one(h.state.db.read_pool())
            .await
            .unwrap();
    assert_eq!(ckpt_count_before, ckpt_count_after);
}

// ============================================================================
// G3 — Multi-File Patch Management, Preview, Atomic Reject & Subagent Scope
// ============================================================================

#[tokio::test]
async fn ac_g3_001_multi_file_patch_atomic_reject_on_hunk_mismatch_and_apply_with_checkpoint() {
    let h = TestHarness::new(true).await;
    let (ws_id, ws_root) = h.create_workspace("g3_ws").await;
    std::fs::write(ws_root.join("file1.txt"), "line1\nline2\nline3\n").unwrap();
    std::fs::write(ws_root.join("file2.txt"), "alpha\nbeta\ngamma\n").unwrap();

    let app = h.state.router();

    // 1. Multi-file unified patch where file 1 matches and file 2 has a hunk mismatch (`AC-G3-001`).
    let bad_patch = "\
--- a/file1.txt
+++ b/file1.txt
@@ -1,3 +1,3 @@
 line1
-line2
+line2_updated
 line3
--- a/file2.txt
+++ b/file2.txt
@@ -1,3 +1,3 @@
 alpha
-WRONG_CONTEXT_LINE
+beta_updated
 gamma
";

    let (prev_st, prev_body) = http_json(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/patches/preview"),
        &h.token,
        Some(json!({ "patch": bad_patch })),
    )
    .await;
    assert_eq!(prev_st, StatusCode::OK);
    assert_eq!(prev_body["data"]["valid"], false);

    let (apply_bad_st, apply_bad_body) = http_json(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/patches/apply"),
        &h.token,
        Some(json!({ "patch": bad_patch })),
    )
    .await;
    assert_eq!(apply_bad_st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(apply_bad_body["error"]["code"], "HUNK_MISMATCH");

    // Verify file1 AND file2 are 100% untouched!
    assert_eq!(
        std::fs::read_to_string(ws_root.join("file1.txt")).unwrap(),
        "line1\nline2\nline3\n"
    );
    assert_eq!(
        std::fs::read_to_string(ws_root.join("file2.txt")).unwrap(),
        "alpha\nbeta\ngamma\n"
    );

    // 2. Patch targeting path outside workspace boundary (`../escape.txt`) in file 2 fails 403 before touching file 1!
    let escape_patch = "\
--- a/file1.txt
+++ b/file1.txt
@@ -1,3 +1,3 @@
 line1
-line2
+line2_updated
 line3
--- a/../outside_escape.txt
+++ b/../outside_escape.txt
@@ -0,0 +1 @@
+pwned
";
    let (esc_st, esc_body) = http_json(
        &app,
        "POST",
        &format!("/api/v1/workspaces/{ws_id}/patches/apply"),
        &h.token,
        Some(json!({ "patch": escape_patch })),
    )
    .await;
    assert_eq!(esc_st, StatusCode::FORBIDDEN, "escape patch: {esc_body}");
    assert_eq!(
        std::fs::read_to_string(ws_root.join("file1.txt")).unwrap(),
        "line1\nline2\nline3\n"
    );
    assert!(!h.temp_dir.path().join("outside_escape.txt").exists());

    // 3. Valid multi-file patch (modify file1 + create file3) via `patch_file` tool creates G7 checkpoint and can be rolled back.
    let agent_id = h
        .create_agent("g3-agent", "prof_trusted", Some(&ws_id), None)
        .await;
    let (sess_id, task_id) = seed_session_and_task(&h.state, &agent_id, Some(&ws_id)).await;
    let exec = build_tool_executor(&h.state);
    let ctx = ToolContext {
        task_id: task_id.clone(),
        agent_id: agent_id.clone(),
        session_id: Some(sess_id),
        workspace_id: Some(ws_id.clone()),
        workspace_root: Some(ws_root.clone()),
        correlation_id: format!("corr_{}", new_id()),
    };

    let good_patch = "\
--- a/file1.txt
+++ b/file1.txt
@@ -1,3 +1,3 @@
 line1
-line2
+line2_patched
 line3
--- /dev/null
+++ b/sub/created.txt
@@ -0,0 +1,2 @@
+created_1
+created_2
";
    let p_out = exec
        .execute(
            &ctx,
            "g3_apply",
            "patch_file",
            json!({ "patch": good_patch }),
            "prof_trusted",
            CancellationToken::new(),
        )
        .await
        .expect("patch_file");
    assert!(
        p_out.succeeded,
        "patch_file failed: {}",
        p_out.output_for_model
    );
    let p_val: serde_json::Value = serde_json::from_str(&p_out.output_for_model).unwrap();
    let patch_ckpt = p_val["checkpoint_id"].as_str().unwrap().to_string();

    assert_eq!(
        std::fs::read_to_string(ws_root.join("file1.txt")).unwrap(),
        "line1\nline2_patched\nline3\n"
    );
    assert_eq!(
        std::fs::read_to_string(ws_root.join("sub/created.txt")).unwrap(),
        "created_1\ncreated_2\n"
    );

    // Subagent with restricted `file_scope: ["file1.txt"]` cannot smuggle `file2.txt` inside multi-file `patch_file` (`E3`).
    let scoped_ag = h
        .state
        .agents
        .create_agent(craftoria::agent::CreateAgentInput {
            name: "scoped-patch-ag".into(),
            role_id: "role_coder".into(),
            workspace_id: Some(ws_id.clone()),
            permission_profile_id: "prof_trusted".into(),
            preferred_model_id: None,
            config_json: json!({ "file_scope": ["file1.txt"] }),
        })
        .await
        .unwrap();
    let (s2, t2) = seed_session_and_task(&h.state, &scoped_ag.id, Some(&ws_id)).await;
    let scoped_ctx = ToolContext {
        task_id: t2,
        agent_id: scoped_ag.id,
        session_id: Some(s2),
        workspace_id: Some(ws_id.clone()),
        workspace_root: Some(ws_root.clone()),
        correlation_id: format!("corr_{}", new_id()),
    };
    let smuggle_patch = "\
--- a/file1.txt
+++ b/file1.txt
@@ -1,3 +1,3 @@
 line1
-line2_patched
+line2_smuggled
 line3
--- a/file2.txt
+++ b/file2.txt
@@ -1,3 +1,3 @@
 alpha
-beta
+beta_smuggled
 gamma
";
    let smuggle_out = exec
        .execute(
            &scoped_ctx,
            "g3_smuggle",
            "patch_file",
            json!({ "patch": smuggle_patch }),
            "prof_trusted",
            CancellationToken::new(),
        )
        .await
        .expect("smuggle patch");
    assert!(!smuggle_out.succeeded);
    assert!(smuggle_out.output_for_model.contains("permission_denied"));
    assert_eq!(
        std::fs::read_to_string(ws_root.join("file1.txt")).unwrap(),
        "line1\nline2_patched\nline3\n"
    );

    // Rollback the patch checkpoint via G8 restores file1 and removes sub/created.txt.
    let (rb_st, rb_body) = http_json(
        &app,
        "POST",
        &format!("/api/v1/checkpoints/{patch_ckpt}/rollback"),
        &h.token,
        Some(json!({ "force": false })),
    )
    .await;
    assert_eq!(rb_st, StatusCode::OK, "rollback patch: {rb_body}");
    assert_eq!(
        std::fs::read_to_string(ws_root.join("file1.txt")).unwrap(),
        "line1\nline2\nline3\n"
    );
    assert!(!ws_root.join("sub/created.txt").exists());
}

// ============================================================================
// G4 — Git Integration, Non-Git Handling, Conflicts, Credentials & I3 Approval
// ============================================================================

#[tokio::test]
async fn ac_g4_001_and_ac_g4_002_git_operations_security_conflicts_and_approval() {
    let h = TestHarness::new(true).await;
    let (non_git_id, _non_git_root) = h.create_workspace("non_git_ws").await;
    let (ws_id, ws_root) = h.create_workspace("g4_git_ws").await;
    let app = h.state.router();

    // 1. Non-Git workspace returns clean structured notice (`is_git_repo: false`).
    let (ng_st, ng_body) = http_json(
        &app,
        "GET",
        &format!("/api/v1/workspaces/{non_git_id}/git/status"),
        &h.token,
        None,
    )
    .await;
    assert_eq!(ng_st, StatusCode::OK);
    assert_eq!(ng_body["data"]["is_git_repo"], false);
    assert_eq!(ng_body["data"]["message"], "not a git repository");

    // 2. Initialize Git repo in `ws_root` with initial commit.
    run_git_cmd(&ws_root, &["init", "-b", "main"]);
    std::fs::write(ws_root.join("README.md"), "# Init\n").unwrap();
    run_git_cmd(&ws_root, &["add", "README.md"]);
    run_git_cmd(&ws_root, &["commit", "-m", "initial commit"]);

    let agent_id = h
        .create_agent("g4-agent", "prof_trusted", Some(&ws_id), None)
        .await;
    let (sess_id, task_id) = seed_session_and_task(&h.state, &agent_id, Some(&ws_id)).await;
    let exec = build_tool_executor(&h.state);
    let ctx = ToolContext {
        task_id: task_id.clone(),
        agent_id: agent_id.clone(),
        session_id: Some(sess_id),
        workspace_id: Some(ws_id.clone()),
        workspace_root: Some(ws_root.clone()),
        correlation_id: format!("corr_{}", new_id()),
    };

    // Restricted profile allows read-only git_status / git_diff / git_log and denies git_stage / git_commit / git_branch / git_push.
    let rst_prof = h
        .state
        .permissions
        .load_profile("prof_restricted")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        h.state
            .permissions
            .evaluate(Some(&rst_prof), "git_status", RiskTier::Low, true),
        PermissionDecision::Allow
    );
    assert!(matches!(
        h.state
            .permissions
            .evaluate(Some(&rst_prof), "git_commit", RiskTier::Medium, false),
        PermissionDecision::Deny { .. }
    ));

    // Create feature branch, edit file, inspect diff, stage, commit, inspect log (`AC-G4-001`).
    let br_out = exec
        .execute(
            &ctx,
            "g4_br",
            "git_branch",
            json!({ "action": "create", "name": "feat/g4-test", "checkout": true }),
            "prof_trusted",
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(
        br_out.succeeded,
        "git_branch create failed: {}",
        br_out.output_for_model
    );

    std::fs::write(ws_root.join("README.md"), "# Init\nUpdated line\n").unwrap();
    let diff_out = exec
        .execute(
            &ctx,
            "g4_diff",
            "git_diff",
            json!({ "staged": false }),
            "prof_trusted",
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(diff_out.succeeded);
    assert!(diff_out.output_for_model.contains("+Updated line"));

    let stage_out = exec
        .execute(
            &ctx,
            "g4_stage",
            "git_stage",
            json!({ "paths": ["README.md"] }),
            "prof_trusted",
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(
        stage_out.succeeded,
        "git_stage failed: {}",
        stage_out.output_for_model
    );

    let commit_out = exec
        .execute(
            &ctx,
            "g4_commit",
            "git_commit",
            json!({ "message": "feat: update README" }),
            "prof_trusted",
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(
        commit_out.succeeded,
        "git_commit failed: {}",
        commit_out.output_for_model
    );

    let (log_st, log_body) = http_json(
        &app,
        "GET",
        &format!("/api/v1/workspaces/{ws_id}/git/log?limit=5"),
        &h.token,
        None,
    )
    .await;
    assert_eq!(log_st, StatusCode::OK);
    assert_eq!(log_body["data"][0]["subject"], "feat: update README");

    // 3. Path traversal in `git_diff` / `git_stage` blocked by I6.
    let bad_diff = exec
        .execute(
            &ctx,
            "g4_bad_diff",
            "git_diff",
            json!({ "paths": ["../outside"] }),
            "prof_trusted",
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(!bad_diff.succeeded);
    assert!(bad_diff.output_for_model.contains("permission_denied"));

    // 4. `git_push --force` requires `I3` approval EVEN under `prof_trusted`; denying blocks push (`AC-G4-002`).
    // Also add a credentialed remote URL to verify `I4` secret scrubbing in push errors!
    run_git_cmd(
        &ws_root,
        &[
            "remote",
            "add",
            "origin",
            "https://alice:ghp_SuperSecretGitHubToken99999@127.0.0.1:9/nonexistent.git",
        ],
    );

    let exec_push = exec.clone();
    let ctx_push = ctx.clone();
    let push_fut = tokio::spawn(async move {
        exec_push
            .execute(
                &ctx_push,
                "g4_push_deny",
                "git_push",
                json!({ "remote": "origin", "branch": "feat/g4-test", "force": true }),
                "prof_trusted",
                CancellationToken::new(),
            )
            .await
    });

    let mut push_apr_id = None;
    for _ in 0..40 {
        let pend = h
            .state
            .approvals
            .list(Some("pending"), Some(&task_id))
            .await
            .unwrap();
        if let Some(a) = pend.first() {
            push_apr_id = Some(a.id.clone());
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let apr_id = push_apr_id.expect("git_push --force must require I3 approval");
    h.state
        .approvals
        .decide(
            &apr_id,
            ApprovalDecision::Denied,
            Some("never push force"),
            "owner",
            "corr",
        )
        .await
        .unwrap();
    let push_res = push_fut.await.unwrap().unwrap();
    assert!(!push_res.succeeded);
    assert!(push_res.output_for_model.contains("approval_denied"));

    // Test credential scrubbing when push IS approved and hits failing remote.
    let exec_push2 = exec.clone();
    let ctx_push2 = ctx.clone();
    let push_fut2 = tokio::spawn(async move {
        exec_push2
            .execute(
                &ctx_push2,
                "g4_push_scrub",
                "git_push",
                json!({ "remote": "origin", "branch": "feat/g4-test" }),
                "prof_trusted",
                CancellationToken::new(),
            )
            .await
    });
    let mut push_apr2 = None;
    for _ in 0..40 {
        let pend = h
            .state
            .approvals
            .list(Some("pending"), Some(&task_id))
            .await
            .unwrap();
        if let Some(a) = pend.first() {
            push_apr2 = Some(a.id.clone());
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    h.state
        .approvals
        .decide(
            &push_apr2.expect("push approval 2"),
            ApprovalDecision::Approved,
            None,
            "owner",
            "corr",
        )
        .await
        .unwrap();
    let push_res2 = push_fut2.await.unwrap().unwrap();
    assert!(!push_res2.succeeded);
    assert!(
        !push_res2
            .output_for_model
            .contains("ghp_SuperSecretGitHubToken99999"),
        "credential leaked in git push output: {}",
        push_res2.output_for_model
    );

    // 5. Merge conflict detection without discarding user changes.
    run_git_cmd(&ws_root, &["checkout", "main"]);
    std::fs::write(ws_root.join("README.md"), "# Init\nMain conflict line\n").unwrap();
    run_git_cmd(&ws_root, &["add", "README.md"]);
    run_git_cmd(&ws_root, &["commit", "-m", "main edit"]);
    let merge_out = StdCommand::new("git")
        .current_dir(&ws_root)
        .args(["merge", "feat/g4-test"])
        .env("GIT_AUTHOR_NAME", "Test User")
        .env("GIT_AUTHOR_EMAIL", "test@craftoria.local")
        .env("GIT_COMMITTER_NAME", "Test User")
        .env("GIT_COMMITTER_EMAIL", "test@craftoria.local")
        .output()
        .unwrap();
    assert!(!merge_out.status.success(), "expected merge conflict");
    let merge_text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&merge_out.stdout),
        String::from_utf8_lossy(&merge_out.stderr)
    );
    assert!(
        merge_text.contains("CONFLICT"),
        "expected CONFLICT output, got: {merge_text}"
    );

    let (st_res, st_body) = http_json(
        &app,
        "GET",
        &format!("/api/v1/workspaces/{ws_id}/git/status"),
        &h.token,
        None,
    )
    .await;
    assert_eq!(st_res, StatusCode::OK);
    assert_eq!(st_body["data"]["has_conflicts"], true);
    assert_eq!(st_body["data"]["conflicts"], json!(["README.md"]));

    // Commit refuses cleanly while unresolved conflict markers remain intact on disk.
    let commit_conflict = exec
        .execute(
            &ctx,
            "g4_commit_conflict",
            "git_commit",
            json!({ "message": "should fail" }),
            "prof_trusted",
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(!commit_conflict.succeeded);
    let readme_disk = std::fs::read_to_string(ws_root.join("README.md")).unwrap();
    assert!(readme_disk.contains("<<<<<<<"));

    // 6. Terminal shell invocation of `git push` also escalates to `I3` approval (`AC-G4-002`).
    let exec_term = exec.clone();
    let ctx_term = ctx.clone();
    let term_fut = tokio::spawn(async move {
        exec_term
            .execute(
                &ctx_term,
                "g4_term_push",
                "terminal",
                json!({ "command": "git push origin main" }),
                "prof_trusted",
                CancellationToken::new(),
            )
            .await
    });
    let mut term_apr_id = None;
    for _ in 0..40 {
        let pend = h
            .state
            .approvals
            .list(Some("pending"), Some(&task_id))
            .await
            .unwrap();
        if let Some(a) = pend.first() {
            term_apr_id = Some(a.id.clone());
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let term_apr = term_apr_id.expect("terminal git push must require I3 approval");
    h.state
        .approvals
        .decide(
            &term_apr,
            ApprovalDecision::Denied,
            Some("block remote push via shell"),
            "owner",
            "corr",
        )
        .await
        .unwrap();
    let term_res = term_fut.await.unwrap().unwrap();
    assert!(!term_res.succeeded);
    assert!(term_res.output_for_model.contains("approval_denied"));
}

// ============================================================================
// G5 — Artifact Management, Integrity, Download & World Independence
// ============================================================================

#[tokio::test]
async fn ac_g5_001_artifact_lifecycle_integrity_download_and_world_independence() {
    let mut h = TestHarness::new(true).await;
    let (ws_id, _ws_root) = h.create_workspace("g5_ws").await;
    let (_, model_id, mock) = h
        .register_mock_model("mock-g5", "gpt-g5", 16000, true, false, true)
        .await;
    let agent_id = h
        .create_agent("g5-agent", "prof_trusted", Some(&ws_id), Some(&model_id))
        .await;

    mock.push_turn(MockTurn::ToolCalls {
        text_prefix: None,
        calls: vec![ToolCallRequest {
            id: "call_art".into(),
            name: "save_artifact".into(),
            arguments: json!({
                "filename": "../../evil/report\".md",
                "content": "# Deliverable\nAll checks ok.\n",
                "title": "Final QA Report"
            }),
        }],
        usage: TokenUsage::default(),
    });
    mock.push_text("Report saved as artifact.");

    let task = h
        .state
        .runtime
        .submit_task(SubmitTaskInput {
            agent_id,
            session_id: None,
            workspace_id: Some(ws_id.clone()),
            goal_id: None,
            prompt: "Produce a report artifact".into(),
            file_refs: vec![],
            attachments: vec![],
            explicit_model_id: None,
            planning_mode: PlanningMode::Skip,
            initial_plan: None,
            max_iterations: None,
            correlation_id: "corr_g5".into(),
            is_subagent: false,
        })
        .await
        .unwrap();
    wait_for_task_status(&h.state, &task.id, &[TaskStatus::Completed]).await;

    let app = h.state.router();

    // 1. List and inspect artifact without ever initializing World View (`AC-G5-001`).
    let (list_st, list_body) = http_json(
        &app,
        "GET",
        &format!("/api/v1/artifacts?task_id={}", task.id),
        &h.token,
        None,
    )
    .await;
    assert_eq!(list_st, StatusCode::OK);
    let arr = list_body["data"].as_array().unwrap();
    assert_eq!(arr.len(), 1);
    let art_id = arr[0]["id"].as_str().unwrap().to_string();
    let filename = arr[0]["filename"].as_str().unwrap().to_string();
    assert!(!filename.contains('/'));
    assert!(!filename.contains(".."));
    assert!(!filename.contains('"'));
    let storage_path = arr[0]["storage_path"].as_str().unwrap().to_string();

    // 2. Download raw bytes with Content-Type and sanitized Content-Disposition.
    let (dl_st, dl_headers, dl_bytes) = http_bytes(
        &app,
        &format!("/api/v1/artifacts/{art_id}/download"),
        &h.token,
    )
    .await;
    assert_eq!(dl_st, StatusCode::OK);
    assert_eq!(
        String::from_utf8(dl_bytes).unwrap(),
        "# Deliverable\nAll checks ok.\n"
    );
    assert!(
        dl_headers
            .get("content-disposition")
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("attachment; filename=")
    );

    // 3. Removing a `world_agent_bindings` projection must NOT delete the underlying artifact.
    {
        let mut tx = h.state.db.begin_write().await.unwrap();
        sqlx::query(
            "INSERT INTO world_agent_bindings (id, binding_type, artifact_id, visual_state) VALUES ('wb_1', 'artifact', ?, 'idle')",
        )
        .bind(&art_id)
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query("DELETE FROM world_agent_bindings WHERE id = 'wb_1'")
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }
    let (still_st, _) = http_json(
        &app,
        "GET",
        &format!("/api/v1/artifacts/{art_id}"),
        &h.token,
        None,
    )
    .await;
    assert_eq!(still_st, StatusCode::OK);

    // 4. Corrupted artifact file on disk triggers integrity error (`409 ARTIFACT_INTEGRITY_ERROR`).
    std::fs::write(&storage_path, "CORRUPTED_BYTES").unwrap();
    let (corrupt_st, _, corrupt_body) = http_bytes(
        &app,
        &format!("/api/v1/artifacts/{art_id}/download"),
        &h.token,
    )
    .await;
    assert_eq!(corrupt_st, StatusCode::CONFLICT);
    let c_json: serde_json::Value = serde_json::from_slice(&corrupt_body).unwrap();
    assert_eq!(c_json["error"]["code"], "ARTIFACT_INTEGRITY_ERROR");

    // Missing artifact file triggers `404 ARTIFACT_FILE_MISSING`.
    std::fs::remove_file(&storage_path).unwrap();
    let (miss_st, _, miss_body) = http_bytes(
        &app,
        &format!("/api/v1/artifacts/{art_id}/download"),
        &h.token,
    )
    .await;
    assert_eq!(miss_st, StatusCode::NOT_FOUND);
    let m_json: serde_json::Value = serde_json::from_slice(&miss_body).unwrap();
    assert_eq!(m_json["error"]["code"], "ARTIFACT_FILE_MISSING");

    // 5. Delete artifact -> 204, second delete -> 404.
    let (del1_st, _) = http_json(
        &app,
        "DELETE",
        &format!("/api/v1/artifacts/{art_id}"),
        &h.token,
        None,
    )
    .await;
    assert_eq!(del1_st, StatusCode::NO_CONTENT);
    let (del2_st, _) = http_json(
        &app,
        "DELETE",
        &format!("/api/v1/artifacts/{art_id}"),
        &h.token,
        None,
    )
    .await;
    assert_eq!(del2_st, StatusCode::NOT_FOUND);
}

// ============================================================================
// G6 — File Context References, Line Ranges, I6 Validation & A4 Context
// ============================================================================

#[tokio::test]
async fn ac_g6_001_file_context_references_line_ranges_isolation_and_history() {
    let mut h = TestHarness::new(true).await;
    let (ws_id, ws_root) = h.create_workspace("g6_ws").await;
    std::fs::create_dir_all(ws_root.join("src")).unwrap();
    std::fs::write(
        ws_root.join("src/main.rs"),
        "line_one_excluded\nline_two_included\nline_three_included\nline_four_included\nline_five_excluded\n",
    )
    .unwrap();
    let outside = h.temp_dir.path().join("outside_g6.txt");
    std::fs::write(&outside, "FORBIDDEN_OUTSIDE").unwrap();

    let (_, model_id, mock) = h
        .register_mock_model("mock-g6", "gpt-g6", 16000, true, false, true)
        .await;
    let agent_id = h
        .create_agent("g6-agent", "prof_restricted", Some(&ws_id), Some(&model_id))
        .await;
    let session = h
        .state
        .sessions
        .create(
            CreateSessionInput {
                agent_id: agent_id.clone(),
                workspace_id: Some(ws_id.clone()),
                title: Some("G6 Context Refs".into()),
            },
            "corr_g6_sess",
        )
        .await
        .unwrap();

    let app = h.state.router();
    mock.push_text("Reviewed lines 2-4.");

    // 1. Attach `src/main.rs` lines 2-4 via Chat `POST /sessions/{id}/messages` (`AC-G6-001`).
    let (msg_st, msg_body) = http_json(
        &app,
        "POST",
        &format!("/api/v1/sessions/{}/messages", session.id),
        &h.token,
        Some(json!({
            "content": "Explain these lines",
            "planning_mode": "skip",
            "attachments": [{
                "type": "file_ref",
                "path": "src/main.rs",
                "start_line": 2,
                "end_line": 4
            }]
        })),
    )
    .await;
    assert_eq!(msg_st, StatusCode::ACCEPTED, "post msg: {msg_body}");
    let task_id = msg_body["data"]["task_id"].as_str().unwrap().to_string();
    wait_for_task_status(&h.state, &task_id, &[TaskStatus::Completed]).await;

    let recorded = mock.recorded_requests();
    assert_eq!(recorded.len(), 1);
    let sys_prompt = &recorded[0].messages[0].content;
    assert!(sys_prompt.contains("line_two_included"));
    assert!(sys_prompt.contains("line_three_included"));
    assert!(sys_prompt.contains("line_four_included"));
    assert!(!sys_prompt.contains("line_one_excluded"));
    assert!(!sys_prompt.contains("line_five_excluded"));

    // Verify metadata persisted in conversation history (`A10`).
    let (hist_st, hist_body) = http_json(
        &app,
        "GET",
        &format!("/api/v1/sessions/{}/messages", session.id),
        &h.token,
        None,
    )
    .await;
    assert_eq!(hist_st, StatusCode::OK);
    let user_msg = &hist_body["data"][0];
    assert_eq!(
        user_msg["attachments_json"]["file_refs"][0],
        "src/main.rs:2-4"
    );

    // 2. Reject out-of-workspace path and invalid line range upfront (`I6`).
    let (esc_st, esc_body) = http_json(
        &app,
        "POST",
        &format!("/api/v1/sessions/{}/messages", session.id),
        &h.token,
        Some(json!({
            "content": "Read outside",
            "attachments": [{ "type": "file_ref", "path": "../outside_g6.txt" }]
        })),
    )
    .await;
    assert_eq!(esc_st, StatusCode::FORBIDDEN, "escape file_ref: {esc_body}");

    let (range_st, range_body) = http_json(
        &app,
        "POST",
        &format!("/api/v1/sessions/{}/messages", session.id),
        &h.token,
        Some(json!({
            "content": "Bad range",
            "attachments": [{ "type": "file_ref", "path": "src/main.rs", "start_line": 10, "end_line": 2 }]
        })),
    )
    .await;
    assert_eq!(
        range_st,
        StatusCode::UNPROCESSABLE_ENTITY,
        "bad range: {range_body}"
    );

    // 3. Deleted file during a multi-turn task degrades gracefully in A4 context without crashing (`G6`).
    std::fs::write(ws_root.join("src/ephemeral.rs"), "pub fn gone() {}\n").unwrap();
    let g6_trusted = h
        .create_agent("g6-trusted", "prof_trusted", Some(&ws_id), Some(&model_id))
        .await;
    mock.push_turn(MockTurn::ToolCalls {
        text_prefix: None,
        calls: vec![ToolCallRequest {
            id: "del_eph".into(),
            name: "patch_file".into(),
            arguments: json!({
                "patch": "--- a/src/ephemeral.rs\n+++ /dev/null\n@@ -1,1 +0,0 @@\n-pub fn gone() {}\n"
            }),
        }],
        usage: TokenUsage::default(),
    });
    mock.push_text("Completed even though ephemeral.rs was removed.");

    let (deg_st, deg_body) = http_json(
        &app,
        "POST",
        "/api/v1/tasks",
        &h.token,
        Some(json!({
            "agent_id": g6_trusted,
            "workspace_id": ws_id,
            "prompt": "Delete ephemeral and continue",
            "planning_mode": "skip",
            "file_ref_specs": [
                { "path": "src/main.rs", "start_line": 2, "end_line": 3 },
                { "path": "src/ephemeral.rs" }
            ]
        })),
    )
    .await;
    assert_eq!(
        deg_st,
        StatusCode::ACCEPTED,
        "post task file_refs: {deg_body}"
    );
    let deg_task_id = deg_body["data"]["id"].as_str().unwrap().to_string();
    wait_for_task_status(&h.state, &deg_task_id, &[TaskStatus::Completed]).await;

    let deg_reqs = mock.recorded_requests();
    let second_turn = deg_reqs.last().expect("turn 2 prompt");
    assert!(
        second_turn.messages[0]
            .content
            .contains("[WORKSPACE FILE REFERENCE UNAVAILABLE: src/ephemeral.rs"),
        "expected degraded reference marker in prompt: {}",
        second_turn.messages[0].content
    );
    let ev_cnt: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM task_events WHERE task_id = ? AND event_type = 'task.file_references_attached'",
    )
    .bind(&deg_task_id)
    .fetch_one(h.state.db.read_pool())
    .await
    .unwrap();
    assert_eq!(ev_cnt, 1);
}

// ============================================================================
// G7 & G8 — Automatic Checkpoints, Integrity, Abort on Failure & Atomic Rollback
// ============================================================================

#[tokio::test]
async fn ac_g7_001_and_ac_g8_001_checkpoints_persistence_integrity_and_atomic_rollback() {
    let mut h = TestHarness::new(true).await;
    let (ws_id, ws_root) = h.create_workspace("g7_g8_ws").await;
    let config_file = ws_root.join("config.toml");
    std::fs::write(&config_file, "mode = \"safe\"\nversion = 1\n").unwrap();

    let app = h.state.router();

    // 1. Modify existing file -> creates `chk_1` preserving exact pre-edit content (`AC-G7-001`).
    let (w1_st, w1_body) = http_json(
        &app,
        "PUT",
        &format!("/api/v1/workspaces/{ws_id}/files/content"),
        &h.token,
        Some(json!({ "path": "config.toml", "content": "mode = \"broken\"\nversion = 2\n" })),
    )
    .await;
    assert_eq!(w1_st, StatusCode::OK);
    let chk1 = w1_body["data"]["checkpoint_id"]
        .as_str()
        .unwrap()
        .to_string();

    // 2. Create a new file after `chk_1` (`chk_2`).
    let (w2_st, w2_body) = http_json(
        &app,
        "PUT",
        &format!("/api/v1/workspaces/{ws_id}/files/content"),
        &h.token,
        Some(json!({ "path": "extra/post_created.txt", "content": "temp output" })),
    )
    .await;
    assert_eq!(w2_st, StatusCode::OK);
    let _chk2 = w2_body["data"]["checkpoint_id"]
        .as_str()
        .unwrap()
        .to_string();

    // 3. Restart backend -> checkpoints persist (`FR-G7-002`).
    h.reopen(true).await;
    let app2 = h.state.router();

    let (list_st, list_body) = http_json(
        &app2,
        "GET",
        &format!("/api/v1/workspaces/{ws_id}/checkpoints"),
        &h.token,
        None,
    )
    .await;
    assert_eq!(list_st, StatusCode::OK);
    assert_eq!(list_body["data"].as_array().unwrap().len(), 2);

    // 4. Preview rollback to `chk_1`: shows `config.toml` restore + `extra/post_created.txt` remove.
    let (prev_st, prev_body) = http_json(
        &app2,
        "GET",
        &format!("/api/v1/checkpoints/{chk1}/preview"),
        &h.token,
        None,
    )
    .await;
    assert_eq!(prev_st, StatusCode::OK);
    assert_eq!(prev_body["data"]["integrity_valid"], true);
    assert_eq!(prev_body["data"]["has_external_modifications"], false);

    // 5. Simulate external manual modification to `config.toml` -> `force=false` returns 409; `force=true` restores (`AC-G8-001`).
    std::fs::write(&config_file, "mode = \"manual_edit\"\n").unwrap();
    let (conf_st, conf_body) = http_json(
        &app2,
        "POST",
        &format!("/api/v1/checkpoints/{chk1}/rollback"),
        &h.token,
        Some(json!({ "force": false })),
    )
    .await;
    assert_eq!(conf_st, StatusCode::CONFLICT);
    assert_eq!(
        conf_body["error"]["code"],
        "POST_CHECKPOINT_MODIFICATIONS_EXIST"
    );

    let (rb_st, rb_body) = http_json(
        &app2,
        "POST",
        &format!("/api/v1/checkpoints/{chk1}/rollback"),
        &h.token,
        Some(json!({ "force": true })),
    )
    .await;
    assert_eq!(rb_st, StatusCode::OK, "rollback force=true: {rb_body}");
    assert_eq!(
        std::fs::read_to_string(&config_file).unwrap(),
        "mode = \"safe\"\nversion = 1\n"
    );
    assert!(!ws_root.join("extra/post_created.txt").exists());

    // Audit log (`I7`) recorded for rollback.
    let rb_audit_cnt: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_logs WHERE action = 'workspace.rollback' AND outcome = 'allow'",
    )
    .fetch_one(h.state.db.read_pool())
    .await
    .unwrap();
    assert_eq!(rb_audit_cnt, 1);

    // 6. Corrupted checkpoint blob is detected and aborts without touching workspace files!
    let (w3_st, w3_body) = http_json(
        &app2,
        "PUT",
        &format!("/api/v1/workspaces/{ws_id}/files/content"),
        &h.token,
        Some(json!({ "path": "config.toml", "content": "mode = \"v3\"\n" })),
    )
    .await;
    assert_eq!(w3_st, StatusCode::OK);
    let chk3 = w3_body["data"]["checkpoint_id"]
        .as_str()
        .unwrap()
        .to_string();
    let snap_dir: String = sqlx::query_scalar("SELECT snapshot_path FROM checkpoints WHERE id = ?")
        .bind(&chk3)
        .fetch_one(h.state.db.read_pool())
        .await
        .unwrap();
    std::fs::write(Path::new(&snap_dir).join("blobs/0.bin"), b"TAMPERED_BLOB").unwrap();

    let (corr_st, corr_body) = http_json(
        &app2,
        "POST",
        &format!("/api/v1/checkpoints/{chk3}/rollback"),
        &h.token,
        Some(json!({ "force": true })),
    )
    .await;
    assert_eq!(corr_st, StatusCode::CONFLICT);
    assert_eq!(corr_body["error"]["code"], "CHECKPOINT_CORRUPTED");
    assert_eq!(
        std::fs::read_to_string(&config_file).unwrap(),
        "mode = \"v3\"\n"
    );

    // 7. If checkpoint creation fails (e.g., checkpoints_dir blocked by a regular file), destructive edit aborts BEFORE modifying workspace!
    let blocker_file = h.temp_dir.path().join("blocker_checkpoints_file");
    std::fs::write(&blocker_file, b"not a directory").unwrap();
    let blocked_ckpt_svc = craftoria::workspace::CheckpointService::new(
        h.state.db.clone(),
        h.state.events.clone(),
        h.state.audit.clone(),
        blocker_file,
        None,
    );
    let blocked_ws_svc = craftoria::workspace::WorkspaceService::new(
        h.state.db.clone(),
        h.state.events.clone(),
        h.state.audit.clone(),
        blocked_ckpt_svc,
        h.db_path.clone(),
        1024 * 1024,
    );
    let write_res = blocked_ws_svc
        .write_file_content(
            &ws_id,
            "config.toml",
            "SHOULD_NEVER_BE_WRITTEN",
            None,
            "owner",
            "corr_fail",
        )
        .await;
    assert!(write_res.is_err());
    assert_eq!(
        std::fs::read_to_string(&config_file).unwrap(),
        "mode = \"v3\"\n",
        "destructive modification must abort when checkpoint creation fails"
    );
}

#[tokio::test]
async fn g_migration_v7_to_v8_upgrade_and_fk_integrity_preserves_existing_data() {
    let tmp = tempfile::TempDir::new().unwrap();
    let db_path = tmp.path().join("upgrade_v7_v8.db");
    let migs_v7_dir = tmp.path().join("migs_v7");
    std::fs::create_dir_all(&migs_v7_dir).unwrap();

    let src_migs = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../migrations");
    for entry in std::fs::read_dir(&src_migs).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().to_string_lossy().into_owned();
        let ver = name
            .split('_')
            .next()
            .and_then(|p| p.parse::<u32>().ok())
            .unwrap_or(u32::MAX);
        if ver < 8 {
            std::fs::copy(entry.path(), migs_v7_dir.join(&name)).unwrap();
        }
    }

    let opts = SqliteConnectOptions::new()
        .filename(&db_path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(opts)
        .await
        .unwrap();
    let migrator_v7 = sqlx::migrate::Migrator::new(migs_v7_dir).await.unwrap();
    migrator_v7.run(&pool).await.unwrap();

    // Seed pre-existing workspace, task, artifact, and checkpoint rows under v7.
    let ws_dir = tmp.path().join("legacy_ws");
    std::fs::create_dir_all(&ws_dir).unwrap();
    let legacy_snap = tmp.path().join("legacy_snap");
    std::fs::create_dir_all(&legacy_snap).unwrap();
    sqlx::query("INSERT INTO workspaces (id, name, root_path) VALUES ('ws_v7', 'legacy', ?)")
        .bind(ws_dir.to_string_lossy().as_ref())
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO tasks (id, agent_id, workspace_id, prompt_redacted, status, correlation_id) VALUES ('tsk_v7', 'ag_main', 'ws_v7', 'legacy prompt', 'COMPLETED', 'cor_v7')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO artifacts (id, task_id, workspace_id, filename, mime_type, size_bytes, storage_path, checksum_sha256) VALUES ('art_v7', 'tsk_v7', 'ws_v7', 'out.txt', 'text/plain', 2, '/tmp/out_v7.txt', 'abc')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO checkpoints (id, task_id, workspace_id, snapshot_path, affected_paths_json) VALUES ('chk_v7', 'tsk_v7', 'ws_v7', ?, '[\"a.txt\"]')",
    )
    .bind(legacy_snap.to_string_lossy().as_ref())
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;

    // Upgrade to v8 via AppState::initialize and verify FK + integrity + Category G tools.
    let state = AppState::initialize(
        common::test_config(db_path.clone(), true),
        CraftoriaPorts::default(),
    )
    .await
    .expect("upgrade v7 -> v8");

    let mig8_ok: i64 = sqlx::query_scalar("SELECT success FROM _sqlx_migrations WHERE version = 8")
        .fetch_one(state.db.read_pool())
        .await
        .unwrap();
    assert_eq!(mig8_ok, 1);

    let fk_rows = sqlx::query("PRAGMA foreign_key_check;")
        .fetch_all(state.db.read_pool())
        .await
        .unwrap();
    assert!(fk_rows.is_empty(), "FK violations found: {}", fk_rows.len());

    let integrity: (String,) = sqlx::query_as("PRAGMA integrity_check;")
        .fetch_one(state.db.read_pool())
        .await
        .unwrap();
    assert_eq!(integrity.0, "ok");

    let chk_status: String =
        sqlx::query_scalar("SELECT status FROM checkpoints WHERE id = 'chk_v7'")
            .fetch_one(state.db.read_pool())
            .await
            .unwrap();
    assert_eq!(chk_status, "active");

    for tool_name in [
        "patch_file",
        "git_status",
        "git_diff",
        "git_log",
        "git_branch",
        "git_stage",
        "git_commit",
        "git_push",
        "git_reset",
        "save_artifact",
    ] {
        assert!(
            state.tools_registry.get_handler(tool_name).is_some(),
            "missing runtime handler for '{tool_name}'"
        );
    }

    state.automation.shutdown();
    state.db.shutdown().await;
}

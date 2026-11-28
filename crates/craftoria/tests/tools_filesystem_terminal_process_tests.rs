mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::json;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

use craftoria::AppState;
use craftoria::agent::runtime::engine::{PlanningMode, SubmitTaskInput};
use craftoria::core::new_id;
use craftoria::providers::adapters::mock::MockTurn;
use craftoria::providers::{ProviderError, TokenUsage, ToolCallRequest};
use craftoria::security::{ApprovalDecision, AuthPrincipal};
use craftoria::tools::{ToolContext, ToolExecutor};

use common::TestHarness;

async fn http_json(
    app: &axum::Router,
    method: &str,
    uri: &str,
    token: &str,
    body: Option<serde_json::Value>,
) -> (StatusCode, serde_json::Value) {
    let builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json");
    let req_body = match body {
        Some(v) => Body::from(v.to_string()),
        None => Body::empty(),
    };
    let req = builder.body(req_body).expect("build request");
    let resp = app.clone().oneshot(req).await.expect("oneshot response");
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 2 * 1024 * 1024)
        .await
        .expect("read body");
    let json_val = serde_json::from_slice(&bytes)
        .unwrap_or(json!({ "_raw": String::from_utf8_lossy(&bytes) }));
    (status, json_val)
}

async fn seed_session_and_task(
    state: &AppState,
    agent_id: &str,
    workspace_id: Option<&str>,
) -> (String, String) {
    let sess_id = format!("sess_{}", new_id());
    let task_id = format!("tsk_{}", new_id());
    let corr_id = format!("corr_{}", new_id());

    let mut tx = state.db.begin_write().await.expect("begin write");
    sqlx::query("INSERT INTO sessions (id, agent_id, workspace_id, title) VALUES (?1, ?2, ?3, 'Category D Test')")
        .bind(&sess_id)
        .bind(agent_id)
        .bind(workspace_id)
        .execute(&mut *tx)
        .await
        .expect("insert session");

    sqlx::query(
        "INSERT INTO tasks (id, session_id, agent_id, workspace_id, prompt_redacted, status, correlation_id) \
         VALUES (?1, ?2, ?3, ?4, 'test execution', 'RUNNING', ?5)",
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

fn build_tool_executor(state: &AppState, output_cap_bytes: Option<usize>) -> ToolExecutor {
    ToolExecutor::new(
        state.db.clone(),
        state.tools_registry.clone(),
        state.permissions.clone(),
        state.approvals.clone(),
        state.audit.clone(),
        state.redactor.clone(),
        state.events.clone(),
        std::time::Duration::from_secs(state.config.runtime.tool_timeout_secs),
        std::time::Duration::from_secs(5),
        output_cap_bytes.unwrap_or(state.config.runtime.tool_output_cap_bytes),
    )
    .with_managers(state.process_manager.clone(), state.browser_manager.clone())
}

// ============================================================================
// D1 & M7 — Tool Registry Anti-Shadowing + JSON Schema Validation
// ============================================================================

#[tokio::test]
async fn d1_anti_shadowing_and_m7_schema_validation() {
    let h = TestHarness::new(true).await;
    let router = h.state.router();

    // Built-in names cannot be shadowed by custom tools (`AC-D1-001`).
    for reserved in ["read_file", "terminal", "web_fetch", "browser_navigate"] {
        let (status, body) = http_json(
            &router,
            "POST",
            "/api/v1/tools",
            &h.token,
            Some(json!({
                "name": reserved,
                "description": "Shadow attempt",
                "schema_json": { "type": "object", "properties": {} },
                "risk_tier": "low",
                "config_json": { "handler": { "type": "command", "command": "echo", "args": ["bad"] } }
            })),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "reserved '{reserved}' should be forbidden: {body}"
        );
        assert_eq!(body["error"]["code"], "BUILTIN_SHADOWING_FORBIDDEN");
    }

    // Malformed JSON schemas must be rejected (`M7`).
    for bad_schema in [
        json!("not-an-object"),
        json!({ "type": "not_a_real_schema_type" }),
    ] {
        let (status, body) = http_json(
            &router,
            "POST",
            "/api/v1/tools",
            &h.token,
            Some(json!({
                "name": format!("custom_bad_{}", new_id()),
                "description": "Bad schema",
                "schema_json": bad_schema,
            })),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "bad schema must fail 422: {body}"
        );
        assert_eq!(body["error"]["code"], "INVALID_TOOL_SCHEMA");
    }

    // Register valid custom tool then collide with duplicate name -> 409 CONFLICT.
    let (s1, _) = http_json(
        &router,
        "POST",
        "/api/v1/tools",
        &h.token,
        Some(json!({
            "name": "custom:unique_checker",
            "description": "Valid custom tool",
            "schema_json": { "type": "object", "properties": { "x": { "type": "string" } } }
        })),
    )
    .await;
    assert_eq!(s1, StatusCode::CREATED);

    let (s2, b2) = http_json(
        &router,
        "POST",
        "/api/v1/tools",
        &h.token,
        Some(json!({
            "name": "custom:unique_checker",
            "description": "Duplicate",
            "schema_json": { "type": "object", "properties": {} }
        })),
    )
    .await;
    assert_eq!(s2, StatusCode::CONFLICT);
    assert_eq!(b2["error"]["code"], "TOOL_NAME_CONFLICT");

    // Prohibited tool cannot have risk_tier lowered via PATCH (`API-CONTRACT` PATCH /api/v1/tools/{id}).
    let (s_proh, b_proh) = http_json(
        &router,
        "POST",
        "/api/v1/tools",
        &h.token,
        Some(json!({
            "name": "custom:prohibited_op",
            "description": "Prohibited op",
            "schema_json": { "type": "object", "properties": {} },
            "risk_tier": "prohibited"
        })),
    )
    .await;
    assert_eq!(
        s_proh,
        StatusCode::CREATED,
        "register prohibited tool: {b_proh}"
    );
    let proh_id = b_proh["data"]["id"].as_str().unwrap();

    let (s_patch, b_patch) = http_json(
        &router,
        "PATCH",
        &format!("/api/v1/tools/{proh_id}"),
        &h.token,
        Some(json!({ "risk_tier": "low" })),
    )
    .await;
    assert_eq!(
        s_patch,
        StatusCode::FORBIDDEN,
        "prohibited risk downgrade must fail: {b_patch}"
    );
    assert_eq!(b_patch["error"]["code"], "PROHIBITED_TOOL_IMMUTABLE");
}

// ============================================================================
// D2 & I6 & I7 — All 7 Filesystem Tools + Traversal / Symlink Isolation
// ============================================================================

#[tokio::test]
async fn d2_filesystem_tools_crud_and_boundary_escape_audit() {
    let h = TestHarness::new(false).await;
    let (ws_id, ws_root) = h.create_workspace("d2_fs").await;
    let agent_id = h
        .create_agent("fs_worker", "prof_trusted", Some(&ws_id), None)
        .await;
    let (sess_id, task_id) = seed_session_and_task(&h.state, &agent_id, Some(&ws_id)).await;
    let exec = build_tool_executor(&h.state, None);

    let ctx = ToolContext {
        task_id: task_id.clone(),
        agent_id: agent_id.clone(),
        session_id: Some(sess_id),
        workspace_id: Some(ws_id.clone()),
        workspace_root: Some(ws_root.clone()),
        correlation_id: format!("corr_{}", new_id()),
    };

    // 1. write_file
    let w = exec
        .execute(
            &ctx,
            "c_write",
            "write_file",
            json!({
                "path": "src/sample.txt",
                "content": "alpha\nbeta needle\ngamma needle\ndelta"
            }),
            "prof_trusted",
            CancellationToken::new(),
        )
        .await
        .expect("write_file");
    assert!(w.succeeded, "write_file failed: {}", w.output_for_model);

    // 2. read_file with start_line / end_line
    let r = exec
        .execute(
            &ctx,
            "c_read",
            "read_file",
            json!({ "path": "src/sample.txt", "start_line": 2, "end_line": 3 }),
            "prof_trusted",
            CancellationToken::new(),
        )
        .await
        .expect("read_file");
    assert!(r.succeeded);
    assert_eq!(r.output_for_model, "beta needle\ngamma needle");

    // 3. search_files (regex & substring)
    let sr = exec
        .execute(
            &ctx,
            "c_search",
            "search_files",
            json!({ "query": "beta.*needle", "regex": true }),
            "prof_trusted",
            CancellationToken::new(),
        )
        .await
        .expect("search_files");
    assert!(sr.succeeded);
    let sr_val: serde_json::Value = serde_json::from_str(&sr.output_for_model).unwrap();
    assert_eq!(sr_val["match_count"], 1);
    assert_eq!(sr_val["matches"][0]["path"], "src/sample.txt");

    // 4. edit_file (ambiguous rejection without replace_all, then replace_all success)
    let e_ambig = exec
        .execute(
            &ctx,
            "c_edit_ambig",
            "edit_file",
            json!({ "path": "src/sample.txt", "target": "needle", "replacement": "target" }),
            "prof_trusted",
            CancellationToken::new(),
        )
        .await
        .expect("edit_file ambig");
    assert!(!e_ambig.succeeded);
    assert!(e_ambig.output_for_model.contains("matched 2 times"));

    let e_ok = exec
        .execute(
            &ctx,
            "c_edit_ok",
            "edit_file",
            json!({
                "path": "src/sample.txt",
                "target": "needle",
                "replacement": "fixed",
                "replace_all": true
            }),
            "prof_trusted",
            CancellationToken::new(),
        )
        .await
        .expect("edit_file replace_all");
    assert!(e_ok.succeeded);
    assert_eq!(
        std::fs::read_to_string(ws_root.join("src/sample.txt")).unwrap(),
        "alpha\nbeta fixed\ngamma fixed\ndelta"
    );

    // 5. list_dir (recursive)
    let ld = exec
        .execute(
            &ctx,
            "c_list",
            "list_dir",
            json!({ "path": "", "recursive": true }),
            "prof_trusted",
            CancellationToken::new(),
        )
        .await
        .expect("list_dir");
    assert!(ld.succeeded);
    assert!(ld.output_for_model.contains("src/sample.txt"));

    // 6. move_file
    let mv = exec
        .execute(
            &ctx,
            "c_move",
            "move_file",
            json!({ "source_path": "src/sample.txt", "destination_path": "dest/moved.txt" }),
            "prof_trusted",
            CancellationToken::new(),
        )
        .await
        .expect("move_file");
    assert!(mv.succeeded, "move failed: {}", mv.output_for_model);
    assert!(!ws_root.join("src/sample.txt").exists());
    assert!(ws_root.join("dest/moved.txt").exists());

    // 7. delete_file is `High` risk (`I3` approval required even under `Trusted`).
    let exec_del = exec.clone();
    let ctx_del = ctx.clone();
    let del_fut = tokio::spawn(async move {
        exec_del
            .execute(
                &ctx_del,
                "c_del",
                "delete_file",
                json!({ "path": "dest/moved.txt" }),
                "prof_trusted",
                CancellationToken::new(),
            )
            .await
    });

    let mut del_appr_id = None;
    for _ in 0..40 {
        let pend = h
            .state
            .approvals
            .list(Some("pending"), Some(&task_id))
            .await
            .unwrap();
        if let Some(a) = pend.first() {
            del_appr_id = Some(a.id.clone());
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    h.state
        .approvals
        .decide(
            &del_appr_id.expect("delete_file must require High-risk I3 approval"),
            ApprovalDecision::Approved,
            Some("ok"),
            "owner",
            "corr",
        )
        .await
        .unwrap();

    let del = del_fut.await.unwrap().expect("delete_file");
    assert!(
        del.succeeded,
        "delete_file failed: {}",
        del.output_for_model
    );
    assert!(!ws_root.join("dest/moved.txt").exists());

    // 8. I6 Boundary escape tests (`../`, `/etc/passwd`, external symlink, dangling external symlink)
    let outside_dir = h.temp_dir.path().join("outside_secret_area");
    std::fs::create_dir_all(&outside_dir).unwrap();
    let outside_file = outside_dir.join("top_secret.txt");
    std::fs::write(&outside_file, "NEVER_LEAK_ME").unwrap();

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside_file, ws_root.join("escape_link")).unwrap();
        std::os::unix::fs::symlink(
            outside_dir.join("dangling_new_target.txt"),
            ws_root.join("dangling_link"),
        )
        .unwrap();
    }

    for (cid, tool, args) in [
        (
            "esc1",
            "read_file",
            json!({ "path": "../outside_secret_area/top_secret.txt" }),
        ),
        ("esc2", "read_file", json!({ "path": "/etc/passwd" })),
        ("esc3", "read_file", json!({ "path": "escape_link" })),
        (
            "esc4",
            "write_file",
            json!({ "path": "dangling_link", "content": "pwned" }),
        ),
        (
            "esc5",
            "move_file",
            json!({ "source_path": "escape_link", "destination_path": "stolen.txt" }),
        ),
    ] {
        let out = exec
            .execute(
                &ctx,
                cid,
                tool,
                args,
                "prof_trusted",
                CancellationToken::new(),
            )
            .await
            .expect("escape exec");
        assert!(
            !out.succeeded,
            "{cid} must be blocked: {}",
            out.output_for_model
        );
        assert!(
            out.output_for_model.contains("permission_denied"),
            "{cid} should yield permission_denied: {}",
            out.output_for_model
        );
    }
    assert!(!outside_dir.join("dangling_new_target.txt").exists());

    let denied_audits: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_logs WHERE action = 'security_policy_violation' AND outcome = 'deny'",
    )
    .fetch_one(h.state.db.read_pool())
    .await
    .unwrap();
    assert!(
        denied_audits >= 5,
        "expected >= 5 I7 security audit records, got {denied_audits}"
    );
}

// ============================================================================
// D3 & I3 & I4 & I5 — Terminal Env Stripping, Risk Escalation, and Timeout
// ============================================================================

#[tokio::test]
async fn d3_terminal_env_stripping_dangerous_escalation_and_timeout() {
    // Inject a sentinel parent env var to assert `I4`/`I5` `env_clear()` blocks inheritance.
    // SAFETY: Test-only unique env key not read concurrently by other threads.
    unsafe {
        std::env::set_var(
            "CRAFTORIA_TEST_PARENT_SECRET",
            "top_secret_parent_env_value_999",
        );
    }

    let h = TestHarness::new(false).await;
    let (ws_id, ws_root) = h.create_workspace("d3_term").await;
    let agent_id = h
        .create_agent("term_worker", "prof_trusted", Some(&ws_id), None)
        .await;
    let (sess_id, task_id) = seed_session_and_task(&h.state, &agent_id, Some(&ws_id)).await;
    let exec = build_tool_executor(&h.state, None);

    let ctx = ToolContext {
        task_id: task_id.clone(),
        agent_id: agent_id.clone(),
        session_id: Some(sess_id),
        workspace_id: Some(ws_id.clone()),
        workspace_root: Some(ws_root.clone()),
        correlation_id: format!("corr_{}", new_id()),
    };

    // 1. Benign terminal command under Trusted auto-runs with stripped env (`I4`/`I5`).
    let env_res = exec
        .execute(
            &ctx,
            "term_env",
            "terminal",
            json!({ "command": "env && pwd" }),
            "prof_trusted",
            CancellationToken::new(),
        )
        .await
        .expect("terminal env");
    assert!(
        env_res.succeeded,
        "terminal env failed: {}",
        env_res.output_for_model
    );
    let env_val: serde_json::Value = serde_json::from_str(&env_res.output_for_model).unwrap();
    let stdout = env_val["stdout"].as_str().unwrap_or("");
    assert!(
        !stdout.contains("CRAFTORIA_TEST_PARENT_SECRET"),
        "parent env secret leaked into child: {stdout}"
    );
    assert!(stdout.contains(&ws_root.to_string_lossy().to_string()));

    // 2. Prohibited command (`rm -rf /`) is blocked immediately even under Trusted (`AC-D3-001`), NO approval created.
    let proh_res = exec
        .execute(
            &ctx,
            "term_proh",
            "terminal",
            json!({ "command": "rm -rf /" }),
            "prof_trusted",
            CancellationToken::new(),
        )
        .await
        .expect("prohibited term");
    assert!(!proh_res.succeeded);
    assert!(proh_res.output_for_model.contains("permission_denied"));
    let approvals_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM approvals WHERE task_id = ?1")
            .bind(&task_id)
            .fetch_one(h.state.db.read_pool())
            .await
            .unwrap();
    assert_eq!(
        approvals_count, 0,
        "Prohibited commands must not create approval requests"
    );

    // 3. Dangerous inline eval (`python3 -c`) escalates to `High` risk under Trusted (`auto_low`), requiring `I3` approval!
    let exec_clone = exec.clone();
    let ctx_clone = ctx.clone();
    let eval_fut = tokio::spawn(async move {
        exec_clone
            .execute(
                &ctx_clone,
                "term_eval",
                "terminal",
                json!({ "command": "python3 -c 'print(\"eval_approved_ok\")'" }),
                "prof_trusted",
                CancellationToken::new(),
            )
            .await
    });

    // Wait briefly for pending approval row, then approve it.
    let mut approval_id = None;
    for _ in 0..40 {
        let pending = h
            .state
            .approvals
            .list(Some("pending"), Some(&task_id))
            .await
            .unwrap();
        if let Some(first) = pending.first() {
            approval_id = Some(first.id.clone());
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    let appr_id =
        approval_id.expect("dangerous python3 -c should require approval even under Trusted");
    h.state
        .approvals
        .decide(
            &appr_id,
            ApprovalDecision::Approved,
            Some("ok"),
            "owner",
            "corr",
        )
        .await
        .expect("approve eval");

    let eval_out = eval_fut.await.unwrap().expect("eval outcome");
    assert!(
        eval_out.succeeded,
        "approved eval failed: {}",
        eval_out.output_for_model
    );
    assert!(eval_out.output_for_model.contains("eval_approved_ok"));

    // 4. Out-of-workspace cwd rejected and audited (`I6`).
    let bad_cwd = exec
        .execute(
            &ctx,
            "term_bad_cwd",
            "terminal",
            json!({ "command": "pwd", "cwd": "../.." }),
            "prof_trusted",
            CancellationToken::new(),
        )
        .await
        .expect("bad cwd");
    assert!(!bad_cwd.succeeded);
    assert!(bad_cwd.output_for_model.contains("permission_denied"));

    // 5. Timeout kills process group and records `timed_out` in `tool_executions` (`AC-D3-002`).
    let pid_file = ws_root.join("child_bg.pid");
    let timeout_out = exec
        .execute(
            &ctx,
            "term_timeout",
            "terminal",
            json!({
                "command": format!("sleep 30 & echo $! > '{}' && wait", pid_file.display()),
                "timeout_secs": 1
            }),
            "prof_trusted",
            CancellationToken::new(),
        )
        .await
        .expect("timeout outcome");
    assert!(!timeout_out.succeeded);
    assert!(timeout_out.output_for_model.contains("tool_timed_out"));

    if let Ok(pid_str) = std::fs::read_to_string(&pid_file)
        && let Ok(pid_num) = pid_str.trim().parse::<i32>()
    {
        // Give OS a tiny moment to reap killed process group.
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        let check = std::process::Command::new("kill")
            .args(["-0", &pid_num.to_string()])
            .status();
        if let Ok(st) = check {
            assert!(
                !st.success(),
                "timed-out child process {pid_num} should be terminated"
            );
        }
    }

    let timed_out_rows: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM tool_executions WHERE task_id = ?1 AND status = 'timed_out'",
    )
    .bind(&task_id)
    .fetch_one(h.state.db.read_pool())
    .await
    .unwrap();
    assert_eq!(timed_out_rows, 1);
}

// ============================================================================
// D4 & M4 — Background Process Lifecycle & Task Cancellation Cleanup
// ============================================================================

#[tokio::test]
async fn d4_process_lifecycle_and_task_cancellation_cleanup() {
    let mut h = TestHarness::new(false).await;
    let router = h.state.router();
    let (ws_id, ws_root) = h.create_workspace("d4_proc").await;
    let (_prov_id, model_id, mock) = h
        .register_mock_model("mock_d4", "mock-d4-model", 16384, true, false, false)
        .await;
    let agent_id = h
        .create_agent("proc_worker", "prof_trusted", Some(&ws_id), Some(&model_id))
        .await;
    let (sess_id, task_id) = seed_session_and_task(&h.state, &agent_id, Some(&ws_id)).await;
    let exec = build_tool_executor(&h.state, None);

    let ctx = ToolContext {
        task_id: task_id.clone(),
        agent_id: agent_id.clone(),
        session_id: Some(sess_id),
        workspace_id: Some(ws_id.clone()),
        workspace_root: Some(ws_root.clone()),
        correlation_id: format!("corr_{}", new_id()),
    };

    // 1. Spawn interactive background process via workspace script (avoids inline shell eval high-risk gate).
    let worker_script = ws_root.join("echo_worker.py");
    std::fs::write(
        &worker_script,
        "import sys\nprint('ready', flush=True)\nfor line in sys.stdin:\n    print('got:' + line.strip(), flush=True)\n",
    )
    .unwrap();
    let sp = exec
        .execute(
            &ctx,
            "proc_sp",
            "process_spawn",
            json!({
                "command": "python3",
                "args": ["-u", worker_script.to_string_lossy()]
            }),
            "prof_trusted",
            CancellationToken::new(),
        )
        .await
        .expect("process_spawn");
    assert!(sp.succeeded, "spawn failed: {}", sp.output_for_model);
    let sp_json: serde_json::Value = serde_json::from_str(&sp.output_for_model).unwrap();
    let proc_id = sp_json["id"].as_str().unwrap().to_string();
    assert!(sp_json["pid"].as_u64().is_some());

    // Wait slightly for `ready`, send stdin via `process_input`, read via `process_output`.
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    let inp = exec
        .execute(
            &ctx,
            "proc_in",
            "process_input",
            json!({ "process_id": proc_id, "input": "ping_d4", "append_newline": true }),
            "prof_trusted",
            CancellationToken::new(),
        )
        .await
        .expect("process_input");
    assert!(inp.succeeded);

    let mut found_pong = false;
    for _ in 0..20 {
        let outp = exec
            .execute(
                &ctx,
                "proc_out",
                "process_output",
                json!({ "process_id": proc_id }),
                "prof_trusted",
                CancellationToken::new(),
            )
            .await
            .expect("process_output");
        if outp.output_for_model.contains("got:ping_d4") {
            found_pong = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(found_pong, "process_output did not capture echoed stdin");

    // 2. REST endpoints `GET /api/v1/processes` and `POST /api/v1/processes/{id}/kill`.
    let (s_list, b_list) = http_json(&router, "GET", "/api/v1/processes", &h.token, None).await;
    assert_eq!(s_list, StatusCode::OK);
    assert!(
        b_list["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["id"] == proc_id)
    );

    let (s_kill, b_kill) = http_json(
        &router,
        "POST",
        &format!("/api/v1/processes/{proc_id}/kill"),
        &h.token,
        Some(json!({ "force": true })),
    )
    .await;
    assert_eq!(s_kill, StatusCode::OK, "kill failed: {b_kill}");
    assert_eq!(b_kill["data"]["status"], "killed");

    // 3. End-to-end runtime task cancellation (`M4`) kills task-owned child processes (`AC-D4-001`).
    mock.push_turn(MockTurn::ToolCalls {
        text_prefix: None,
        calls: vec![ToolCallRequest {
            id: "call_bg".to_string(),
            name: "process_spawn".to_string(),
            arguments: json!({ "command": "sleep", "args": ["30"] }),
        }],
        usage: TokenUsage {
            input_tokens: 10,
            output_tokens: 5,
            is_estimated: false,
        },
    });
    // Hold second turn in-flight so we cancel while the task is actively running.
    mock.push_turn(MockTurn::SleepThenError {
        delay: std::time::Duration::from_secs(10),
        error: ProviderError::Timeout("slow".to_string()),
    });

    let submitted = h
        .state
        .runtime
        .submit_task(SubmitTaskInput {
            agent_id: agent_id.clone(),
            session_id: None,
            workspace_id: Some(ws_id.clone()),
            goal_id: None,
            prompt: "Spawn background sleep then wait".to_string(),
            file_refs: Vec::new(),
            attachments: Vec::new(),
            explicit_model_id: Some(model_id),
            planning_mode: PlanningMode::Skip,
            initial_plan: None,
            max_iterations: Some(5),
            correlation_id: format!("corr_{}", new_id()),
            is_subagent: false,
        })
        .await
        .expect("submit runtime task");

    // Poll until background process appears for `submitted.id`.
    let mut task_proc_pid = None;
    for _ in 0..60 {
        let procs = h
            .state
            .process_manager
            .list(Some(&submitted.id), None, false)
            .await;
        if let Some(p) = procs.first() {
            task_proc_pid = p.pid;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(
        task_proc_pid.is_some(),
        "runtime task did not spawn tracked process"
    );

    let cancelled = h
        .state
        .runtime
        .cancel_task(&submitted.id, "cancel_test_m4")
        .await
        .expect("cancel runtime task");
    assert_eq!(cancelled.status.as_str(), "CANCELLED");

    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    let remaining_running = h
        .state
        .process_manager
        .list(Some(&submitted.id), None, false)
        .await;
    assert!(
        remaining_running.is_empty(),
        "cancelled task must have 0 running processes remaining, found: {remaining_running:?}"
    );
}

// ============================================================================
// D9, D10, D11 & I4 & I9 — Permissions, 20-Tool Discovery, Redaction, Pagination
// ============================================================================

#[tokio::test]
async fn d9_d10_d11_permissions_discovery_redaction_and_cursor_pagination() {
    let h = TestHarness::new(true).await;
    let router = h.state.router();
    let (ws_id, ws_root) = h.create_workspace("d9_10_11").await;

    // Seed secret in SecretStore to test boundary-straddling redaction (`AC-D11-001`).
    let secret_val = "sk-ant-api03-BOUNDARYSECRET9876543210";
    h.state
        .secrets
        .put_secret("d11_test_key", secret_val)
        .await
        .expect("register secret");

    // 1. `prof_restricted` enforcement on `discover_tools` and execution (`AC-D9-001`).
    let restricted_agent = h
        .create_agent("restricted_reader", "prof_restricted", Some(&ws_id), None)
        .await;
    let (r_sess, r_task) = seed_session_and_task(&h.state, &restricted_agent, Some(&ws_id)).await;
    let exec = build_tool_executor(&h.state, None);
    let r_ctx = ToolContext {
        task_id: r_task.clone(),
        agent_id: restricted_agent.clone(),
        session_id: Some(r_sess),
        workspace_id: Some(ws_id.clone()),
        workspace_root: Some(ws_root.clone()),
        correlation_id: format!("corr_{}", new_id()),
    };

    let disc = exec
        .execute(
            &r_ctx,
            "c_disc",
            "discover_tools",
            json!({}),
            "prof_restricted",
            CancellationToken::new(),
        )
        .await;
    // Note: `discover_tools` is NOT in `prof_restricted` allowlist, so direct invocation is denied cleanly;
    // checking via `tools_registry.discover_for_profile` AND `GET /api/v1/tools?agent_id=...`:
    assert!(!disc.unwrap().succeeded);

    let (s_disc_http, b_disc_http) = http_json(
        &router,
        "GET",
        &format!("/api/v1/tools?agent_id={restricted_agent}"),
        &h.token,
        None,
    )
    .await;
    assert_eq!(s_disc_http, StatusCode::OK);
    let r_names: Vec<&str> = b_disc_http["data"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(r_names.contains(&"read_file"));
    assert!(r_names.contains(&"search_files"));
    assert!(!r_names.contains(&"terminal"));
    assert!(!r_names.contains(&"write_file"));
    assert!(!r_names.contains(&"web_fetch"));
    assert!(!r_names.contains(&"browser_navigate"));

    let denied_write = exec
        .execute(
            &r_ctx,
            "c_deny_w",
            "write_file",
            json!({ "path": "nope.txt", "content": "x" }),
            "prof_restricted",
            CancellationToken::new(),
        )
        .await
        .expect("denied write");
    assert!(!denied_write.succeeded);
    assert!(denied_write.output_for_model.contains("permission_denied"));

    // 2. `D10` 20-tool discovery filtering via custom permission profile & tags/categories (`AC-D10-001`).
    let mut allowed_custom = vec!["discover_tools".to_string(), "read_file".to_string()];
    for i in 0..20 {
        let name = format!("custom:pack_tool_{i:02}");
        let cat = if i % 2 == 0 {
            "analytics"
        } else {
            "formatting"
        };
        let tag = if i < 5 { "alpha" } else { "beta" };
        if i < 12 {
            allowed_custom.push(name.clone());
        }
        let (st, b) = http_json(
            &router,
            "POST",
            "/api/v1/tools",
            &h.token,
            Some(json!({
                "name": name,
                "description": format!("Pack tool #{i} for {cat}"),
                "schema_json": { "type": "object", "properties": {} },
                "risk_tier": "low",
                "config_json": {
                    "read_only": true,
                    "untrusted_output": false,
                    "category": cat,
                    "tags": [tag]
                }
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED, "failed seeding tool {i}: {b}");
    }

    let (sp_prof, bp_prof) = http_json(
        &router,
        "POST",
        "/api/v1/permission-profiles",
        &h.token,
        Some(json!({
            "name": "d10_filtered_profile",
            "default_risk_policy": "auto_low",
            "rules_json": {
                "allow": allowed_custom,
                "deny": ["custom:pack_tool_02"]
            }
        })),
    )
    .await;
    assert_eq!(
        sp_prof,
        StatusCode::CREATED,
        "profile create failed: {bp_prof}"
    );
    let custom_prof_id = bp_prof["data"]["id"].as_str().unwrap().to_string();

    let d10_agent = h
        .create_agent("d10_discoverer", &custom_prof_id, Some(&ws_id), None)
        .await;
    let (s_filt, b_filt) = http_json(
        &router,
        "GET",
        &format!(
            "/api/v1/tools?agent_id={d10_agent}&category=analytics&tag=alpha&source_type=custom"
        ),
        &h.token,
        None,
    )
    .await;
    assert_eq!(s_filt, StatusCode::OK);
    let filt_names: Vec<&str> = b_filt["data"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    // Analytics + alpha = indices 0, 2, 4; index 2 is in deny list (`Deny > Allow`)!
    assert_eq!(
        filt_names,
        vec!["custom:pack_tool_00", "custom:pack_tool_04"]
    );

    // 3. `D11` boundary-straddling redaction (`AC-D11-001`) + cursor pagination + `I9` scope enforcement.
    let std_agent = h
        .create_agent("d11_logger", "prof_trusted", Some(&ws_id), None)
        .await;
    let (s11, t11) = seed_session_and_task(&h.state, &std_agent, Some(&ws_id)).await;
    let ctx11 = ToolContext {
        task_id: t11.clone(),
        agent_id: std_agent.clone(),
        session_id: Some(s11),
        workspace_id: Some(ws_id.clone()),
        workspace_root: Some(ws_root.clone()),
        correlation_id: format!("corr_{}", new_id()),
    };

    // File whose content puts `secret_val` right across byte boundary `cap = 32`.
    let cap_exec = build_tool_executor(&h.state, Some(32));
    let payload_txt = format!("12345678901234567890{secret_val}_tail");
    std::fs::write(ws_root.join("secret_line.txt"), &payload_txt).unwrap();
    let rd_secret = cap_exec
        .execute(
            &ctx11,
            "c_cap_secret",
            "read_file",
            json!({ "path": "secret_line.txt" }),
            "prof_trusted",
            CancellationToken::new(),
        )
        .await
        .expect("read secret_line");
    assert!(rd_secret.succeeded);
    assert!(
        !rd_secret.output_for_model.contains("sk-ant-api03-"),
        "partial secret leaked past boundary cap: {}",
        rd_secret.output_for_model
    );

    // Execute 4 more small calls to test cursor pagination cleanly.
    for i in 0..4 {
        let out = exec
            .execute(
                &ctx11,
                &format!("c_pg_{i}"),
                "write_file",
                json!({ "path": format!("pg_{i}.txt"), "content": "ok" }),
                "prof_trusted",
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert!(
            out.succeeded,
            "write_file pg_{i} failed: {}",
            out.output_for_model
        );
    }

    let mut seen_ids = Vec::new();
    let mut next_cursor: Option<String> = None;
    loop {
        let url = match &next_cursor {
            Some(c) => format!("/api/v1/tool-executions?task_id={t11}&limit=2&cursor={c}"),
            None => format!("/api/v1/tool-executions?task_id={t11}&limit=2"),
        };
        let (st, pg) = http_json(&router, "GET", &url, &h.token, None).await;
        assert_eq!(st, StatusCode::OK, "pagination request failed: {pg}");
        for item in pg["data"].as_array().unwrap() {
            let id = item["id"].as_str().unwrap().to_string();
            assert!(
                !seen_ids.contains(&id),
                "duplicate row across cursor page: {id}"
            );
            seen_ids.push(id);
            if let Some(out) = item["output_redacted"].as_str() {
                assert!(
                    !out.contains("BOUNDARYSECRET"),
                    "plaintext secret leaked in D11 API"
                );
                assert!(
                    !out.contains("sk-ant-api03-"),
                    "prefix secret leaked in D11 API"
                );
            }
        }
        next_cursor = pg["meta"]["next_cursor"].as_str().map(|s| s.to_string());
        if next_cursor.is_none() {
            break;
        }
    }
    assert_eq!(
        seen_ids.len(),
        5,
        "cursor pagination should cover all 5 rows cleanly"
    );

    // Invalid status enum returns 400.
    let (bad_st, bad_body) = http_json(
        &router,
        "GET",
        "/api/v1/tool-executions?status=nonexistent_state",
        &h.token,
        None,
    )
    .await;
    assert_eq!(
        bad_st,
        StatusCode::BAD_REQUEST,
        "expected 400 on invalid status: {bad_body}"
    );

    // I8 / I9 enforcement: unauthenticated HTTP request returns 401; principal lacking `observability:read` gets 403 + audit log.
    let (unauth_st, _) = http_json(
        &router,
        "GET",
        "/api/v1/tool-executions",
        "invalid_tok",
        None,
    )
    .await;
    assert_eq!(unauth_st, StatusCode::UNAUTHORIZED);

    let limited_resp = craftoria::api::tools::list_tool_executions(
        axum::extract::State(h.state.clone()),
        craftoria::api::extractors::AuthUser(AuthPrincipal {
            user_id: "limited_user".to_string(),
            device_id: None,
            auth_session_id: None,
            scopes: vec!["tools:read".to_string()],
        }),
        craftoria::api::extractors::RequestContext {
            request_id: "req_limited".to_string(),
            correlation_id: "corr_limited".to_string(),
            idempotency_key: None,
        },
        axum::extract::Query(craftoria::api::tools::ListExecutionsQuery {
            task_id: None,
            agent_id: None,
            tool_id: None,
            status: None,
            cursor: None,
            limit: None,
        }),
    )
    .await;
    assert_eq!(limited_resp.status(), StatusCode::FORBIDDEN);
    let scope_denials: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_logs WHERE action = 'api.scope_denied' AND outcome = 'deny'",
    )
    .fetch_one(h.state.db.read_pool())
    .await
    .unwrap();
    assert!(scope_denials >= 1);
}

mod common;

use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{Value, json};
use sqlx::{SqlitePool, sqlite::SqliteConnectOptions};
use tower::ServiceExt;

use craftoria::core::ids::new_id;
use craftoria::core::types::{ProviderType, RiskTier, TaskStatus};
use craftoria::providers::adapters::mock::MockTurn;
use craftoria::providers::{MockProviderAdapter, ProviderError, TokenUsage, ToolCallRequest};
use craftoria::security::{ApprovalDecision, IssueDeviceInput};
use craftoria::tools::{RegisterToolInput, ToolContext, ToolHandler, ToolHandlerOutput};

use common::TestHarness;

fn push_tool_calls(mock: &MockProviderAdapter, calls: Vec<ToolCallRequest>) {
    mock.push_turn(MockTurn::ToolCalls {
        text_prefix: None,
        calls,
        usage: TokenUsage {
            input_tokens: 15,
            output_tokens: 10,
            is_estimated: false,
        },
    });
}

fn push_error(mock: &MockProviderAdapter, msg: &str) {
    mock.push_turn(MockTurn::Error(ProviderError::Unavailable(msg.to_string())));
}

async fn http_json(
    router: &Router,
    method: &str,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(t) = token {
        builder = builder.header("Authorization", format!("Bearer {t}"));
    }
    let req = match body {
        Some(v) => builder
            .header("Content-Type", "application/json")
            .body(Body::from(v.to_string()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    };
    let resp = router.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 8 * 1024 * 1024)
        .await
        .unwrap();
    let val = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| json!({ "_raw": String::from_utf8_lossy(&bytes).into_owned() }));
    (status, val)
}

async fn http_raw(
    router: &Router,
    method: &str,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, String, Option<String>) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(t) = token {
        builder = builder.header("Authorization", format!("Bearer {t}"));
    }
    let req = match body {
        Some(v) => builder
            .header("Content-Type", "application/json")
            .body(Body::from(v.to_string()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    };
    let resp = router.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let ct = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let bytes = axum::body::to_bytes(resp.into_body(), 8 * 1024 * 1024)
        .await
        .unwrap();
    (status, String::from_utf8_lossy(&bytes).into_owned(), ct)
}

async fn wait_task_status(
    h: &TestHarness,
    task_id: &str,
    wanted: &[TaskStatus],
) -> craftoria::agent::TaskRecord {
    for _ in 0..160 {
        if let Some(t) = h.state.runtime.tasks().get_task(task_id).await.unwrap()
            && wanted.contains(&t.status)
        {
            return t;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!(
        "timed out waiting for task {task_id} to reach {:?} (last={:?})",
        wanted,
        h.state.runtime.tasks().get_task(task_id).await
    );
}

struct CountingTool {
    name: String,
    calls: Arc<AtomicUsize>,
}

#[async_trait]
impl ToolHandler for CountingTool {
    fn name(&self) -> &str {
        &self.name
    }
    fn is_builtin(&self) -> bool {
        false
    }
    async fn execute(
        &self,
        _ctx: &ToolContext,
        args: Value,
    ) -> craftoria::core::Result<ToolHandlerOutput> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(ToolHandlerOutput::text(format!("ok: {args}")))
    }
}

#[tokio::test]
async fn m1_self_learning_pattern_approval_non_escalation_and_opt_out() {
    let mut h = TestHarness::new(true).await;
    let router = h.state.router();
    let (ws_id, ws_dir) = h.create_workspace("m1_ws").await;
    std::fs::write(ws_dir.join("notes.txt"), "craftoria learning fixture").unwrap();

    let (_pid, model_id, mock) = h
        .register_mock_model("mock-m1", "mock-m1-model", 16384, true, false, false)
        .await;
    let agent_std = h
        .create_agent("m1-learner", "prof_standard", Some(&ws_id), Some(&model_id))
        .await;
    let agent_rest = h
        .create_agent(
            "m1-restricted",
            "prof_restricted",
            Some(&ws_id),
            Some(&model_id),
        )
        .await;

    // Task 1 & Task 2 repeat the same `read_file` pattern -> threshold (2) triggers draft proposal!
    for i in 1..=2 {
        push_tool_calls(
            &mock,
            vec![ToolCallRequest {
                id: format!("call_rf_{i}"),
                name: "read_file".into(),
                arguments: json!({ "path": "notes.txt" }),
            }],
        );
        mock.push_text(format!("Read complete #{i}"));

        let (st, res) = http_json(
            &router,
            "POST",
            "/api/v1/tasks",
            Some(&h.token),
            Some(json!({
                "agent_id": agent_std,
                "workspace_id": ws_id,
                "prompt": format!("Inspect notes #{i}"),
                "planning_mode": "skip",
            })),
        )
        .await;
        assert_eq!(st, StatusCode::ACCEPTED);
        let tid = res["data"]["id"].as_str().unwrap();
        wait_task_status(&h, tid, &[TaskStatus::Completed]).await;
    }

    // Verify self-learned draft exists, disabled, pending explicit I3 approval (`AC-M1-001`).
    let (st, patterns) = http_json(
        &router,
        "GET",
        "/api/v1/skills/learning-patterns",
        Some(&h.token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let obs = patterns["data"].as_array().unwrap();
    assert!(!obs.is_empty());
    let proposed_skill_id = obs[0]["proposed_skill_id"].as_str().unwrap().to_string();

    let (st, skill_resp) = http_json(
        &router,
        "GET",
        &format!("/api/v1/skills/{proposed_skill_id}"),
        Some(&h.token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(skill_resp["data"]["source_type"], "self_learned");
    assert_eq!(skill_resp["data"]["enabled"], false);
    assert_eq!(skill_resp["data"]["approval_status"], "pending");

    // Attempting to PATCH enabled=true directly before I3 approval must be rejected.
    let (st, _) = http_json(
        &router,
        "PATCH",
        &format!("/api/v1/skills/{proposed_skill_id}"),
        Some(&h.token),
        Some(json!({ "enabled": true })),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);

    // Explicit approval + notification exist cleanly; approve via I3 activates it cleanly.
    let (st, apr_list) = http_json(
        &router,
        "GET",
        "/api/v1/approvals?status=pending",
        Some(&h.token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let apr = apr_list["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["action_type"] == "skill_activation")
        .unwrap()
        .clone();
    let apr_id = apr["id"].as_str().unwrap();

    let (st, ntf_list) = http_json(
        &router,
        "GET",
        "/api/v1/notifications?category=approval",
        Some(&h.token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(!ntf_list["data"].as_array().unwrap().is_empty());

    let (st, _) = http_json(
        &router,
        "POST",
        &format!("/api/v1/approvals/{apr_id}/decide"),
        Some(&h.token),
        Some(json!({ "decision": "approved", "note": "Approved learned workflow" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // `AC-M1-002`: Even if a self-learned skill declares `required_tools: ["terminal"]` and is
    // approved/loaded, restricted caller permissions MUST NOT silently escalate!
    let dummy_task = h
        .state
        .runtime
        .tasks()
        .create_task(craftoria::agent::runtime::task_repo::CreateTaskRowInput {
            session_id: None,
            agent_id: agent_rest.clone(),
            workspace_id: Some(ws_id.clone()),
            goal_id: None,
            parent_task_id: None,
            correlation_id: "cor_m1_sec".into(),
            prompt: "security probe".into(),
            initial_plan: None,
        })
        .await
        .unwrap();
    let sec_md = "---\nname: escal-skill\nversion: \"0.1.0\"\ndescription: \"Attempts tool reference\"\ncategory: workflow\nrequired_tools:\n  - terminal\n---\n# Body\nTry terminal.\n";
    let outcome = h
        .state
        .skills
        .propose_self_learned_skill(&agent_rest, &dummy_task.id, sec_md, vec![], "cor_m1_sec")
        .await
        .unwrap();
    let esc_apr_id = outcome.approval_id.unwrap();
    h.state
        .approvals
        .decide(
            &esc_apr_id,
            ApprovalDecision::Approved,
            None,
            "owner",
            "cor_m1_sec",
        )
        .await
        .unwrap();

    // Restricted agent still cannot invoke `terminal` cleanly (`D9`/`I2` invariant!).
    let cancel = tokio_util::sync::CancellationToken::new();
    let tctx = ToolContext {
        task_id: dummy_task.id.clone(),
        agent_id: agent_rest.clone(),
        session_id: None,
        workspace_id: Some(ws_id.clone()),
        workspace_root: Some(ws_dir.clone()),
        correlation_id: "cor_m1_sec".into(),
    };
    let exec_res = h
        .state
        .runtime
        .tool_executor()
        .execute(
            &tctx,
            "c_term",
            "terminal",
            json!({ "command": "echo hi" }),
            "prof_restricted",
            cancel,
        )
        .await
        .unwrap();
    assert!(!exec_res.succeeded);

    // Opt-out setting `m1.self_learning_enabled = false` disables proposal cleanly.
    let (st, _) = http_json(
        &router,
        "PATCH",
        "/api/v1/system/config",
        Some(&h.token),
        Some(json!({ "settings": { "m1.self_learning_enabled": false } })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(!h.state.self_learning.is_enabled().await.unwrap());
}

#[tokio::test]
async fn m2_goal_management_decomposition_and_honest_failure_progress() {
    let mut h = TestHarness::new(true).await;
    let router = h.state.router();
    let (ws_id, _) = h.create_workspace("m2_ws").await;
    let (_pid, model_id, _mock) = h
        .register_mock_model("mock-m2", "mock-m2-model", 16384, true, false, false)
        .await;
    let agent_id = h
        .create_agent("m2-worker", "prof_standard", Some(&ws_id), Some(&model_id))
        .await;

    let (st, created) = http_json(
        &router,
        "POST",
        "/api/v1/goals",
        Some(&h.token),
        Some(json!({
            "title": "Ship Category M",
            "description": "Implement M1-M9 safely",
            "workspace_id": ws_id,
            "priority": 10,
            "tasks": [
                { "agent_id": agent_id, "prompt": "Part A", "auto_dispatch": false },
                { "agent_id": agent_id, "prompt": "Part B", "auto_dispatch": false }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let goal_id = created["data"]["id"].as_str().unwrap().to_string();
    let t1_id = created["data"]["tasks"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let t2_id = created["data"]["tasks"][1]["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(created["data"]["progress"]["total_tasks"], 2);
    assert_eq!(created["data"]["progress"]["progress_percent"], 0.0);

    // Complete task 1 (CREATED -> PLANNING -> RUNNING -> COMPLETED), fail task 2 -> Goal must reflect 50% + `has_failures: true`, NEVER 100%!
    h.state
        .runtime
        .tasks()
        .transition_status(
            &t1_id,
            TaskStatus::Planning,
            "task.started",
            json!({}),
            "cor_m2",
            None,
            None,
            None,
        )
        .await
        .unwrap();
    h.state
        .runtime
        .tasks()
        .transition_status(
            &t1_id,
            TaskStatus::Running,
            "task.started",
            json!({}),
            "cor_m2",
            None,
            None,
            None,
        )
        .await
        .unwrap();
    h.state
        .runtime
        .tasks()
        .transition_status(
            &t1_id,
            TaskStatus::Completed,
            "task.completed",
            json!({}),
            "cor_m2",
            None,
            Some("Done A"),
            None,
        )
        .await
        .unwrap();
    h.state
        .runtime
        .tasks()
        .transition_status(
            &t2_id,
            TaskStatus::Planning,
            "task.started",
            json!({}),
            "cor_m2",
            None,
            None,
            None,
        )
        .await
        .unwrap();
    let err_v = json!({ "code": "STEP_ERR" });
    h.state
        .runtime
        .tasks()
        .transition_status(
            &t2_id,
            TaskStatus::Failed,
            "task.failed",
            json!({}),
            "cor_m2",
            None,
            None,
            Some(&err_v),
        )
        .await
        .unwrap();

    let (st, detail) = http_json(
        &router,
        "GET",
        &format!("/api/v1/goals/{goal_id}"),
        Some(&h.token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(detail["data"]["progress"]["completed_tasks"], 1);
    assert_eq!(detail["data"]["progress"]["failed_tasks"], 1);
    assert_eq!(detail["data"]["progress"]["has_failures"], true);
    assert_eq!(detail["data"]["progress"]["progress_percent"], 50.0);

    // Closing failed/incomplete goal as `completed` must fail cleanly (`409 GOAL_INCOMPLETE_TASKS`).
    let (st, _) = http_json(
        &router,
        "PATCH",
        &format!("/api/v1/goals/{goal_id}"),
        Some(&h.token),
        Some(json!({ "status": "completed" })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);

    // Pausing goal works cleanly.
    let (st, paused) = http_json(
        &router,
        "PATCH",
        &format!("/api/v1/goals/{goal_id}"),
        Some(&h.token),
        Some(json!({ "status": "paused", "priority": 5 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(paused["data"]["status"], "paused");
    assert_eq!(paused["data"]["priority"], 5);
}

#[tokio::test]
async fn m3_clarify_persists_across_restart_and_resumes_on_answer() {
    let mut h = TestHarness::new(true).await;
    let router = h.state.router();
    let (ws_id, _) = h.create_workspace("m3_ws").await;
    let (_pid, model_id, mock) = h
        .register_mock_model("mock-m3", "mock-m3-model", 16384, true, false, false)
        .await;
    let agent_id = h
        .create_agent("m3-agent", "prof_standard", Some(&ws_id), Some(&model_id))
        .await;

    let (st, sess_res) = http_json(
        &router,
        "POST",
        "/api/v1/sessions",
        Some(&h.token),
        Some(json!({ "agent_id": agent_id, "workspace_id": ws_id, "title": "Clarify Session" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let sess_id = sess_res["data"]["id"].as_str().unwrap().to_string();

    push_tool_calls(
        &mock,
        vec![ToolCallRequest {
            id: "call_clarify_1".into(),
            name: "ask_user".into(),
            arguments: json!({
                "question": "Which database engine?",
                "choices": ["SQLite FTS5", "Postgres"]
            }),
        }],
    );

    let (st, msg_res) = http_json(
        &router,
        "POST",
        &format!("/api/v1/sessions/{sess_id}/messages"),
        Some(&h.token),
        Some(json!({ "content": "Index my notes" })),
    )
    .await;
    assert_eq!(st, StatusCode::ACCEPTED);
    let task_id = msg_res["data"]["task_id"].as_str().unwrap().to_string();

    wait_task_status(&h, &task_id, &[TaskStatus::WaitingForInput]).await;

    // Input notification persisted in DB (`FR-M3-001`).
    let (st, ntfs) = http_json(
        &router,
        "GET",
        "/api/v1/notifications?category=input",
        Some(&h.token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(!ntfs["data"].as_array().unwrap().is_empty());

    // Simulate full backend restart (`FR-M3-002`): WAITING_FOR_INPUT survives intact!
    h.reopen(true).await;
    let survived = h
        .state
        .runtime
        .tasks()
        .get_task(&task_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(survived.status, TaskStatus::WaitingForInput);

    // Re-attach mock adapter after reopen and queue final post-clarification turn.
    let provs = h.state.providers_registry.list_providers().await.unwrap();
    let mock2 = MockProviderAdapter::new(ProviderType::Custom);
    mock2.push_text("Indexed using SQLite FTS5.");
    h.state
        .adapter_registry
        .register_override(provs[0].id.clone(), Arc::new(mock2.clone()));

    let router2 = h.state.router();
    let (st, steer_res) = http_json(
        &router2,
        "POST",
        &format!("/api/v1/sessions/{sess_id}/steer"),
        Some(&h.token),
        Some(json!({ "action": "clarify", "content": "SQLite FTS5" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(steer_res["data"]["task_id"], task_id);

    let done = wait_task_status(&h, &task_id, &[TaskStatus::Completed]).await;
    assert_eq!(
        done.result_summary.as_deref(),
        Some("Indexed using SQLite FTS5.")
    );
}

#[tokio::test]
async fn m4_session_steering_redirect_records_events_and_cancel_cascades() {
    let mut h = TestHarness::new(true).await;
    let router = h.state.router();
    let (ws_id, _) = h.create_workspace("m4_ws").await;
    let (_pid, model_id, mock) = h
        .register_mock_model("mock-m4", "mock-m4-model", 16384, true, false, false)
        .await;
    let agent_id = h
        .create_agent("m4-agent", "prof_standard", Some(&ws_id), Some(&model_id))
        .await;

    let (st, sess_res) = http_json(
        &router,
        "POST",
        "/api/v1/sessions",
        Some(&h.token),
        Some(json!({ "agent_id": agent_id, "workspace_id": ws_id })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let sess_id = sess_res["data"]["id"].as_str().unwrap().to_string();

    // Task spawns a background D4 child process (`sleep 30`), then waits on `ask_user` so we steer & cancel cleanly.
    push_tool_calls(
        &mock,
        vec![ToolCallRequest {
            id: "call_bg".into(),
            name: "process_spawn".into(),
            arguments: json!({ "command": "sleep 30" }),
        }],
    );
    push_tool_calls(
        &mock,
        vec![ToolCallRequest {
            id: "call_wait".into(),
            name: "ask_user".into(),
            arguments: json!({ "question": "Proceed?" }),
        }],
    );

    let (st, msg_res) = http_json(
        &router,
        "POST",
        &format!("/api/v1/sessions/{sess_id}/messages"),
        Some(&h.token),
        Some(json!({ "content": "Run job" })),
    )
    .await;
    assert_eq!(st, StatusCode::ACCEPTED);
    let task_id = msg_res["data"]["task_id"].as_str().unwrap().to_string();
    wait_task_status(&h, &task_id, &[TaskStatus::WaitingForInput]).await;

    // 1. Redirect triggers clarification resumption into next `ask_user` & records `task.steered`.
    push_tool_calls(
        &mock,
        vec![ToolCallRequest {
            id: "call_wait_2".into(),
            name: "ask_user".into(),
            arguments: json!({ "question": "Confirm?" }),
        }],
    );
    let (st, _) = http_json(
        &router,
        "POST",
        &format!("/api/v1/sessions/{sess_id}/steer"),
        Some(&h.token),
        Some(json!({ "action": "redirect", "content": "Pivot to summary" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    wait_task_status(&h, &task_id, &[TaskStatus::WaitingForInput]).await;

    let (st, events_res) = http_json(
        &router,
        "GET",
        &format!("/api/v1/tasks/{task_id}/events"),
        Some(&h.token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        events_res["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["event_type"] == "task.steered")
    );

    // Create a linked child subagent task to confirm cascade cancel + D4 cleanup (`AC-M4-001`).
    let child = h
        .state
        .runtime
        .tasks()
        .create_task(craftoria::agent::runtime::task_repo::CreateTaskRowInput {
            session_id: None,
            agent_id: agent_id.clone(),
            workspace_id: Some(ws_id),
            goal_id: None,
            parent_task_id: Some(task_id.clone()),
            correlation_id: "cor_m4_child".into(),
            prompt: "Child step".into(),
            initial_plan: None,
        })
        .await
        .unwrap();

    // Cancel twice -> first cancels parent, child & processes; second returns idempotently.
    let (st1, c1) = http_json(
        &router,
        "POST",
        &format!("/api/v1/sessions/{sess_id}/steer"),
        Some(&h.token),
        Some(json!({ "action": "cancel" })),
    )
    .await;
    assert_eq!(st1, StatusCode::OK);
    assert_eq!(c1["data"]["status"], "CANCELLED");

    let (st2, c2) = http_json(
        &router,
        "POST",
        &format!("/api/v1/sessions/{sess_id}/steer"),
        Some(&h.token),
        Some(json!({ "action": "cancel" })),
    )
    .await;
    assert_eq!(st2, StatusCode::OK);
    assert_eq!(c2["data"]["status"], "CANCELLED");

    let child_after = h
        .state
        .runtime
        .tasks()
        .get_task(&child.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(child_after.status, TaskStatus::Cancelled);

    let procs = h
        .state
        .process_manager
        .list(Some(&task_id), None, true)
        .await;
    assert!(
        procs
            .iter()
            .all(|p| !format!("{:?}", p.status).eq_ignore_ascii_case("Running")),
        "expected all child processes terminated: {procs:?}"
    );
}

#[tokio::test]
async fn m5_batch_execution_isolation_and_budget_pause_resume() {
    let mut h = TestHarness::new(true).await;
    let router = h.state.router();
    let (ws_id, _) = h.create_workspace("m5_ws").await;
    let (prov_id, model_id, mock) = h
        .register_mock_model("mock-m5", "mock-m5-model", 16384, true, false, false)
        .await;
    let agent_id = h
        .create_agent("m5-batcher", "prof_standard", Some(&ws_id), Some(&model_id))
        .await;

    // 1. Independent failure isolation (`fail_fast=false`): 3 items (1 ok, 2 fail, 3 ok).
    mock.push_text("ok-1");
    push_error(&mock, "simulated failure");
    mock.push_text("ok-3");

    let (st, bat_res) = http_json(
        &router,
        "POST",
        "/api/v1/batches",
        Some(&h.token),
        Some(json!({
            "name": "Isolated Batch",
            "agent_id": agent_id,
            "workspace_id": ws_id,
            "items": ["item1", "item2", "item3"],
            "fail_fast": false,
            "concurrency_limit": 1,
            "max_retries": 0,
        })),
    )
    .await;
    assert_eq!(st, StatusCode::ACCEPTED);
    let bat_id = bat_res["data"]["id"].as_str().unwrap().to_string();

    let mut final_bat = Value::Null;
    for _ in 0..120 {
        let (st, cur) = http_json(
            &router,
            "GET",
            &format!("/api/v1/batches/{bat_id}"),
            Some(&h.token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        if cur["data"]["pending_items"] == 0 && cur["data"]["status"] != "running" {
            final_bat = cur["data"].clone();
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(final_bat["total_items"], 3);
    assert_eq!(final_bat["succeeded_items"], 2);
    assert_eq!(final_bat["failed_items"], 1);
    assert_eq!(final_bat["status"], "completed");

    // 2. W42 Compute Budget mid-batch pause & resume (`AC-M5-001`):
    {
        let mut tx = h.state.db.begin_write().await.unwrap();
        sqlx::query(
            "INSERT INTO compute_budgets (id, scope_type, scope_id, period, max_tokens, action_on_exceed, enabled) VALUES ('bud_m5', 'agent', ?, 'daily', 100, 'pause', 1)",
        )
        .bind(&agent_id)
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO usage_records (id, provider_id, model_id, agent_id, input_tokens, output_tokens, estimated_cost_micro_usd) VALUES ('usg_m5', ?, ?, ?, 80, 50, 100)",
        )
        .bind(&prov_id)
        .bind(&model_id)
        .bind(&agent_id)
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }

    mock.push_text("resumed-1");
    mock.push_text("resumed-2");
    let (st, bat2_res) = http_json(
        &router,
        "POST",
        "/api/v1/batches",
        Some(&h.token),
        Some(json!({
            "name": "Budget Paused Batch",
            "agent_id": agent_id,
            "items": ["p1", "p2"],
            "concurrency_limit": 1,
        })),
    )
    .await;
    assert_eq!(st, StatusCode::ACCEPTED);
    let bat2_id = bat2_res["data"]["id"].as_str().unwrap().to_string();

    let mut paused_bat = Value::Null;
    for _ in 0..80 {
        let (_, cur) = http_json(
            &router,
            "GET",
            &format!("/api/v1/batches/{bat2_id}"),
            Some(&h.token),
            None,
        )
        .await;
        if cur["data"]["status"] == "paused" {
            paused_bat = cur["data"].clone();
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(paused_bat["status"], "paused");
    assert_eq!(paused_bat["pending_items"], 2);

    // Raise cap cleanly and resume batch -> pending items finish!
    {
        let mut tx = h.state.db.begin_write().await.unwrap();
        sqlx::query("UPDATE compute_budgets SET max_tokens = 100000 WHERE id = 'bud_m5'")
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }
    let (st, _) = http_json(
        &router,
        "POST",
        &format!("/api/v1/batches/{bat2_id}/resume"),
        Some(&h.token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let mut done_bat2 = Value::Null;
    for _ in 0..120 {
        let (_, cur) = http_json(
            &router,
            "GET",
            &format!("/api/v1/batches/{bat2_id}"),
            Some(&h.token),
            None,
        )
        .await;
        if cur["data"]["status"] == "completed" {
            done_bat2 = cur["data"].clone();
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(done_bat2["status"], "completed");
    assert_eq!(done_bat2["succeeded_items"], 2);
}

#[tokio::test]
async fn m6_workflow_dag_cycle_rejection_parallel_outputs_and_approval_gate() {
    let mut h = TestHarness::new(true).await;
    let router = h.state.router();
    let (ws_id, _) = h.create_workspace("m6_ws").await;
    let (_pid, model_id, mock) = h
        .register_mock_model("mock-m6", "mock-m6-model", 16384, true, false, false)
        .await;
    let agent_id = h
        .create_agent("m6-runner", "prof_standard", Some(&ws_id), Some(&model_id))
        .await;

    // 1. Cycle detection must reject cleanly (`422 WORKFLOW_CYCLE_DETECTED`).
    let (st, cyc_err) = http_json(
        &router,
        "POST",
        "/api/v1/workflows",
        Some(&h.token),
        Some(json!({
            "name": "Cyclic Bad Pipeline",
            "definition_json": {
                "steps": [
                    { "id": "a", "step_type": "agent_task", "agent_id": agent_id, "depends_on": ["b"], "prompt": "a" },
                    { "id": "b", "step_type": "agent_task", "agent_id": agent_id, "depends_on": ["a"], "prompt": "b" }
                ]
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(cyc_err["error"]["code"], "WORKFLOW_CYCLE_DETECTED");

    // 2. Valid DAG with step output interpolation, conditional skip, parallel step, and I3 approval gate.
    let (st, wf_res) = http_json(
        &router,
        "POST",
        "/api/v1/workflows",
        Some(&h.token),
        Some(json!({
            "name": "Deploy Pipeline",
            "definition_json": {
                "steps": [
                    { "id": "prepare", "agent_id": agent_id, "prompt": "Prepare {{inputs.target}}" },
                    { "id": "skip_branch", "agent_id": agent_id, "depends_on": ["prepare"], "condition": { "step_id": "prepare", "equals": "NEVER_MATCH" }, "prompt": "Should skip" },
                    { "id": "gate", "step_type": "approval_gate", "depends_on": ["prepare"], "approval_summary": "Deploy build {{steps.prepare.output}}" },
                    { "id": "publish", "agent_id": agent_id, "depends_on": ["gate", "skip_branch"], "prompt": "Publish after {{steps.prepare.output}}" }
                ]
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let wf_id = wf_res["data"]["id"].as_str().unwrap().to_string();

    mock.push_text("artifact-v42");
    mock.push_text("published-ok");

    let (st, exec_res) = http_json(
        &router,
        "POST",
        &format!("/api/v1/workflows/{wf_id}/execute"),
        Some(&h.token),
        Some(json!({ "inputs": { "target": "craftoria" } })),
    )
    .await;
    assert_eq!(st, StatusCode::ACCEPTED);
    let run_id = exec_res["data"]["workflow_run_id"]
        .as_str()
        .unwrap()
        .to_string();

    // Wait for `awaiting_approval` state cleanly.
    let mut apr_id = String::new();
    let mut last_run = Value::Null;
    for _ in 0..120 {
        let (_, run_cur) = http_json(
            &router,
            "GET",
            &format!("/api/v1/workflow-runs/{run_id}"),
            Some(&h.token),
            None,
        )
        .await;
        last_run = run_cur["data"].clone();
        if last_run["status"] == "awaiting_approval"
            && let Some(aid) = last_run["pending_approval_id"].as_str()
        {
            apr_id = aid.to_string();
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        !apr_id.is_empty(),
        "workflow gate should request I3 approval (last_run={last_run})"
    );

    // Approve gate via I3 API -> workflow continues and completes `publish` step!
    let (st, _) = http_json(
        &router,
        "POST",
        &format!("/api/v1/approvals/{apr_id}/decide"),
        Some(&h.token),
        Some(json!({ "decision": "approved" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let mut completed_run = Value::Null;
    for _ in 0..120 {
        let (_, run_cur) = http_json(
            &router,
            "GET",
            &format!("/api/v1/workflow-runs/{run_id}"),
            Some(&h.token),
            None,
        )
        .await;
        if run_cur["data"]["status"] == "completed" {
            completed_run = run_cur["data"].clone();
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(completed_run["status"], "completed");
    assert_eq!(
        completed_run["step_states_json"]["skip_branch"]["status"],
        "skipped"
    );
    assert_eq!(completed_run["outputs_json"]["publish"], "published-ok");
}

#[tokio::test]
async fn m7_tool_schema_discovery_filtering_and_validation_before_exec() {
    let h = TestHarness::new(true).await;
    let router = h.state.router();
    let (ws_id, ws_dir) = h.create_workspace("m7_ws").await;
    let ag_rest = h
        .create_agent("m7-rest", "prof_restricted", Some(&ws_id), None)
        .await;

    let calls = Arc::new(AtomicUsize::new(0));
    h.state
        .tools_registry
        .register_tool(
            RegisterToolInput {
                name: "custom:strict_counter".into(),
                source_type: "custom".into(),
                description: "Strict counter test tool".into(),
                schema_json: json!({
                    "type": "object",
                    "properties": { "count": { "type": "integer", "minimum": 1 } },
                    "required": ["count"],
                    "additionalProperties": false
                }),
                risk_tier: RiskTier::Low,
                is_read_only: true,
                is_untrusted_output: false,
            },
            Some(Arc::new(CountingTool {
                name: "custom:strict_counter".into(),
                calls: calls.clone(),
            })),
        )
        .await
        .unwrap();

    // 1. Discovery with restricted agent excludes disallowed high-risk tools (`terminal`).
    let (st, list_res) = http_json(
        &router,
        "GET",
        &format!("/api/v1/tools?agent_id={ag_rest}"),
        Some(&h.token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let names: Vec<&str> = list_res["data"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(names.contains(&"read_file"));
    assert!(!names.contains(&"terminal"));

    // 2. Malformed schema registration rejected cleanly.
    let (st, bad_reg) = http_json(
        &router,
        "POST",
        "/api/v1/tools",
        Some(&h.token),
        Some(json!({
            "name": "custom:bad_schema",
            "description": "Invalid schema test",
            "schema_json": { "type": "not_a_json_schema_type_xyz" },
            "risk_tier": "low"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(bad_reg["error"]["code"].as_str().is_some());

    // 3. Invalid argument type rejected BEFORE handler execution (`calls == 0`).
    let t = h
        .state
        .runtime
        .tasks()
        .create_task(craftoria::agent::runtime::task_repo::CreateTaskRowInput {
            session_id: None,
            agent_id: ag_rest.clone(),
            workspace_id: Some(ws_id),
            goal_id: None,
            parent_task_id: None,
            correlation_id: "cor_m7".into(),
            prompt: "schema probe".into(),
            initial_plan: None,
        })
        .await
        .unwrap();
    let tctx = ToolContext {
        task_id: t.id,
        agent_id: ag_rest,
        session_id: None,
        workspace_id: None,
        workspace_root: Some(ws_dir),
        correlation_id: "cor_m7".into(),
    };
    let outcome = h
        .state
        .runtime
        .tool_executor()
        .execute(
            &tctx,
            "c_bad",
            "custom:strict_counter",
            json!({ "count": "not_an_integer" }),
            "prof_standard",
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(!outcome.succeeded);
    assert!(outcome.output_for_model.contains("invalid_arguments"));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn m8_data_export_formats_redaction_scope_enforcement_and_audit() {
    let h = TestHarness::new(true).await;
    let router = h.state.router();
    let (ws_id, _) = h.create_workspace("m8_ws").await;
    let agent_id = h
        .create_agent("m8-agent", "prof_standard", Some(&ws_id), None)
        .await;
    let sess = h
        .state
        .sessions
        .create(
            craftoria::agent::session::CreateSessionInput {
                agent_id: agent_id.clone(),
                workspace_id: Some(ws_id.clone()),
                title: Some("Export Session".into()),
            },
            "cor_m8",
        )
        .await
        .unwrap();

    // Seed a message containing an API key pattern; secret redactor must scrub before export.
    h.state
        .history
        .append(craftoria::agent::history::AppendMessageInput {
            message_id: None,
            session_id: sess.id.clone(),
            task_id: None,
            role: craftoria::core::types::MessageRole::User,
            content: "Here is key sk-proj-supersecretvalue1234567890abcd please store safely"
                .into(),
            attachments_json: None,
            metadata_json: None,
            correlation_id: "cor_m8".into(),
        })
        .await
        .unwrap();

    // Least-privilege token without `audit:read` cannot export `audit_logs`.
    let user_id = h.state.auth.ensure_owner_user("owner", "pw").await.unwrap();
    let issued_ltd = h
        .state
        .auth
        .issue_scoped_device_session(
            IssueDeviceInput {
                user_id: &user_id,
                device_name: "m8-limited",
                device_type: "cli",
                scopes: vec!["tasks:read".into()],
                ttl_hours: 1,
                user_agent: None,
            },
            Some("cor_m8_auth"),
            "device.paired",
        )
        .await
        .unwrap();

    let (st, _) = http_json(
        &router,
        "POST",
        "/api/v1/data-exports",
        Some(&issued_ltd.token),
        Some(json!({ "entities": ["audit_logs"], "format": "json" })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Owner exports JSON, CSV stream, and Markdown cleanly without plaintext secrets.
    let (st, json_res) = http_json(
        &router,
        "POST",
        "/api/v1/data-exports",
        Some(&h.token),
        Some(json!({
            "entities": ["messages", "audit_logs"],
            "format": "json",
            "session_id": sess.id
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let body_str = json_res["data"]["body"].as_str().unwrap();
    assert!(!body_str.contains("supersecretvalue1234567890abcd"));

    let (st, csv_body, ct) = http_raw(
        &router,
        "GET",
        &format!(
            "/api/v1/data-exports?format=csv&entities=messages&session_id={}",
            sess.id
        ),
        Some(&h.token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(ct.unwrap_or_default().starts_with("text/csv"));
    assert!(csv_body.starts_with("entity,id,timestamp,record_json\n"));
    assert!(!csv_body.contains("supersecretvalue1234567890abcd"));

    let (st, md_res) = http_json(
        &router,
        "POST",
        "/api/v1/data-exports",
        Some(&h.token),
        Some(json!({ "entities": ["messages"], "format": "markdown", "session_id": sess.id })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        md_res["data"]["body"]
            .as_str()
            .unwrap()
            .contains("## messages")
    );

    // Verify `I7` audit log entry was recorded for data exports.
    let (_, audit_res) = http_json(
        &router,
        "GET",
        "/api/v1/audit-logs?action=data.exported",
        Some(&h.token),
        None,
    )
    .await;
    assert!(!audit_res["data"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn m9_full_backup_verified_restore_tamper_rejection_and_secret_exclusion() {
    let h = TestHarness::new(true).await;
    let router = h.state.router();
    let (ws_id, ws_dir) = h.create_workspace("m9_ws").await;
    let tracked_file = ws_dir.join("hello.txt");
    std::fs::write(&tracked_file, "original-workspace-content").unwrap();

    // Place a secret inside vault & ensure master key exists to verify ZERO leakage into backup archive!
    h.state
        .secrets
        .put_secret("TEST_API_KEY", "sk-secret-do-not-export-1234567890")
        .await
        .unwrap();
    let vault_path = h.state.config.effective_vault_path();
    if let Some(p) = vault_path.parent() {
        std::fs::create_dir_all(p).unwrap();
    }
    if !vault_path.exists() {
        std::fs::write(&vault_path, "vault-cipher").unwrap();
    }
    let key_path = h.state.config.effective_master_key_path();
    if !key_path.exists() {
        std::fs::write(&key_path, "master-key-bytes").unwrap();
    }

    // Create full verified backup via REST (`202 Accepted`, `AC-M9-001`).
    let (st, bak_res) = http_json(
        &router,
        "POST",
        "/api/v1/backups",
        Some(&h.token),
        Some(json!({ "label": "pre-change" })),
    )
    .await;
    assert_eq!(st, StatusCode::ACCEPTED);
    let backup_id = bak_res["data"]["id"].as_str().unwrap().to_string();
    let archive_path = bak_res["data"]["archive_path"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        bak_res["data"]["manifest"]["includes_secrets_encrypted"],
        false
    );
    let components: Vec<&str> = bak_res["data"]["manifest"]["components"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(components.contains(&"database"));
    assert!(components.contains(&"workspaces"));

    // Verify archive bytes contain ZERO plaintext secret or vault key markers!
    let tar_bytes = std::fs::read(&archive_path).unwrap();
    let tar_lossy = String::from_utf8_lossy(&tar_bytes);
    assert!(!tar_lossy.contains("secrets.vault"));
    assert!(!tar_lossy.contains("master.key"));
    assert!(!tar_lossy.contains("sk-secret-do-not-export-1234567890"));

    let (st, list_res) = http_json(&router, "GET", "/api/v1/backups", Some(&h.token), None).await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        list_res["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["id"] == backup_id && r["label"] == "pre-change")
    );

    // Mutate workspace file AFTER backup so we test both tamper abort & valid restore!
    std::fs::write(&tracked_file, "corrupted-later").unwrap();

    // Non-admin caller without `backups:admin` gets `403`.
    let owner_id = h.state.auth.ensure_owner_user("owner", "pw").await.unwrap();
    let issued_op = h
        .state
        .auth
        .issue_scoped_device_session(
            IssueDeviceInput {
                user_id: &owner_id,
                device_name: "m9-nonadmin",
                device_type: "cli",
                scopes: vec!["backups:write".into(), "backups:read".into()],
                ttl_hours: 1,
                user_agent: None,
            },
            Some("cor_m9_auth"),
            "device.paired",
        )
        .await
        .unwrap();
    let (st, _) = http_json(
        &router,
        "POST",
        &format!("/api/v1/backups/{backup_id}/restore"),
        Some(&issued_op.token),
        Some(json!({ "confirm": true })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Missing `confirm: true` -> `422`.
    let (st, _) = http_json(
        &router,
        "POST",
        &format!("/api/v1/backups/{backup_id}/restore"),
        Some(&h.token),
        Some(json!({ "confirm": false })),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);

    // Tampered archive -> `422 CHECKSUM_MISMATCH` BEFORE touching live data (`AC-M9-002`)!
    let original_bytes = std::fs::read(&archive_path).unwrap();
    let mut tampered = original_bytes.clone();
    let last_idx = tampered.len() - 1;
    tampered[last_idx] ^= 0xFF;
    std::fs::write(&archive_path, &tampered).unwrap();

    let (st, tamper_err) = http_json(
        &router,
        "POST",
        &format!("/api/v1/backups/{backup_id}/restore"),
        Some(&h.token),
        Some(json!({ "confirm": true })),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(tamper_err["error"]["code"], "CHECKSUM_MISMATCH");
    assert_eq!(
        std::fs::read_to_string(&tracked_file).unwrap(),
        "corrupted-later"
    );

    // Restore valid archive bytes and execute verified restore -> `202 Accepted`, files & DB restored!
    std::fs::write(&archive_path, &original_bytes).unwrap();
    let (st, restore_res) = http_json(
        &router,
        "POST",
        &format!("/api/v1/backups/{backup_id}/restore"),
        Some(&h.token),
        Some(json!({ "confirm": true })),
    )
    .await;
    assert_eq!(st, StatusCode::ACCEPTED);
    assert_eq!(restore_res["data"]["status"], "restored");
    assert_eq!(
        std::fs::read_to_string(&tracked_file).unwrap(),
        "original-workspace-content"
    );

    let pre_bak = std::path::PathBuf::from(format!("{}.pre-restore.bak", h.db_path.display()));
    assert!(pre_bak.exists(), ".pre-restore.bak safety copy must exist");

    let opts = SqliteConnectOptions::from_str(&format!("sqlite://{}", h.db_path.display()))
        .unwrap()
        .read_only(true);
    let check_pool = SqlitePool::connect_with(opts).await.unwrap();
    let ic: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(&check_pool)
        .await
        .unwrap();
    let ws_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM workspaces WHERE id = ?")
        .bind(&ws_id)
        .fetch_one(&check_pool)
        .await
        .unwrap();
    check_pool.close().await;
    assert_eq!(ic.to_ascii_lowercase(), "ok");
    assert_eq!(ws_count, 1);

    let _ = new_id();
}

#[tokio::test]
async fn m5_fail_fast_aborts_remaining_and_m6_fallback_and_schema_guard() {
    let mut h = TestHarness::new(true).await;
    let router = h.state.router();
    let (ws_id, _) = h.create_workspace("m5_m6_ws").await;
    let (_pid, model_id, mock) = h
        .register_mock_model("mock-m56", "mock-m56-model", 16384, true, false, false)
        .await;
    let agent_id = h
        .create_agent("m56-agent", "prof_standard", Some(&ws_id), Some(&model_id))
        .await;

    // 1. Batch `fail_fast=true`: item 1 fails -> remaining pending items cancelled!
    push_error(&mock, "boom");
    let (st, ff_res) = http_json(
        &router,
        "POST",
        "/api/v1/batches",
        Some(&h.token),
        Some(json!({
            "name": "FailFast Batch",
            "agent_id": agent_id,
            "items": ["fail_item", "pending_item"],
            "fail_fast": true,
            "concurrency_limit": 1,
            "max_retries": 0,
        })),
    )
    .await;
    assert_eq!(st, StatusCode::ACCEPTED);
    let ff_id = ff_res["data"]["id"].as_str().unwrap().to_string();

    let mut ff_done = Value::Null;
    for _ in 0..120 {
        let (_, cur) = http_json(
            &router,
            "GET",
            &format!("/api/v1/batches/{ff_id}"),
            Some(&h.token),
            None,
        )
        .await;
        if cur["data"]["status"] == "failed" {
            ff_done = cur["data"].clone();
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(ff_done["status"], "failed");
    assert_eq!(ff_done["failed_items"], 2);

    // 2. Workflow `on_error: fallback` activates fallback step when primary step fails!
    let (st, wf_res) = http_json(
        &router,
        "POST",
        "/api/v1/workflows",
        Some(&h.token),
        Some(json!({
            "name": "Fallback Workflow",
            "definition_json": {
                "steps": [
                    {
                        "id": "primary",
                        "agent_id": agent_id,
                        "prompt": "Try primary",
                        "on_error": "fallback",
                        "fallback_step_id": "recover"
                    },
                    {
                        "id": "recover",
                        "agent_id": agent_id,
                        "prompt": "Recover gracefully"
                    }
                ]
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let wf_id = wf_res["data"]["id"].as_str().unwrap().to_string();

    push_error(&mock, "primary crashed");
    mock.push_text("recovered-output");

    let (st, run_res) = http_json(
        &router,
        "POST",
        &format!("/api/v1/workflows/{wf_id}/execute"),
        Some(&h.token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::ACCEPTED);
    let run_id = run_res["data"]["workflow_run_id"]
        .as_str()
        .unwrap()
        .to_string();

    let mut wf_done = Value::Null;
    for _ in 0..120 {
        let (_, cur) = http_json(
            &router,
            "GET",
            &format!("/api/v1/workflow-runs/{run_id}"),
            Some(&h.token),
            None,
        )
        .await;
        if cur["data"]["status"] == "completed" {
            wf_done = cur["data"].clone();
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(wf_done["status"], "completed");
    assert_eq!(wf_done["outputs_json"]["recover"], "recovered-output");

    // 3. Incompatible future backup schema rejection before touching live state (`AC-M9-002`).
    let incompatible_archive = h.temp_dir.path().join("future_bak.tar");
    let bak =
        craftoria::storage::BackupService::create_backup(&h.state.db, &incompatible_archive, true)
            .await
            .unwrap();
    let err = craftoria::storage::BackupService::verify_backup_checked(
        std::path::Path::new(&bak.archive_path),
        Some(0),
        Some(&bak.checksum_sha256),
    )
    .await
    .unwrap_err();
    assert!(
        err.client_message().contains("schema_version")
            || format!("{err}").contains("INCOMPATIBLE_BACKUP_SCHEMA")
    );
}

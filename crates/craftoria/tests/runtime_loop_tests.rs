mod common;

use std::time::Duration;

use common::{TestHarness, wait_for_task_status};
use craftoria::agent::domain::PlanStepStatus;
use craftoria::agent::runtime::{
    PlanningMode, SteerAction, SubmitSessionMessageInput, SubmitTaskInput,
};
use craftoria::agent::session::CreateSessionInput;
use craftoria::core::types::{RiskTier, TaskStatus};
use craftoria::providers::adapters::mock::MockTurn;
use craftoria::providers::{TokenUsage, ToolCallRequest};
use craftoria::security::approvals::ApprovalDecision;
use craftoria::tools::RegisterToolInput;

#[tokio::test]
async fn ac_a1_001_sequential_tool_calls_complete_and_persist_events() {
    let mut h = TestHarness::new(true).await;
    let (ws_id, ws_dir) = h.create_workspace("alpha").await;
    let (_, model_id, mock) = h
        .register_mock_model("mock-openai", "gpt-test", 16000, true, false, true)
        .await;
    let agent_id = h
        .create_agent("main", "prof_standard", Some(&ws_id), Some(&model_id))
        .await;
    let session = h
        .state
        .sessions
        .create(
            CreateSessionInput {
                agent_id: agent_id.clone(),
                workspace_id: Some(ws_id.clone()),
                title: Some("Sequential Tools".into()),
            },
            "cor_test_1",
        )
        .await
        .unwrap();

    // Turn 1: write_file, Turn 2: read_file, Turn 3: final answer
    mock.push_turn(MockTurn::ToolCalls {
        text_prefix: None,
        calls: vec![ToolCallRequest {
            id: "call_1".into(),
            name: "write_file".into(),
            arguments: serde_json::json!({ "path": "notes.txt", "content": "hello craftoria" }),
        }],
        usage: TokenUsage {
            input_tokens: 20,
            output_tokens: 10,
            is_estimated: false,
        },
    });
    mock.push_turn(MockTurn::ToolCalls {
        text_prefix: None,
        calls: vec![ToolCallRequest {
            id: "call_2".into(),
            name: "read_file".into(),
            arguments: serde_json::json!({ "path": "notes.txt" }),
        }],
        usage: TokenUsage {
            input_tokens: 30,
            output_tokens: 10,
            is_estimated: false,
        },
    });
    mock.push_text("Verified file contents: hello craftoria");

    // Wait: `write_file` is medium risk in `prof_standard` (ask_medium), so use `prof_trusted`
    // OR approve `write_file`. Let's update agent to `prof_trusted` for this auto-loop test!
    h.state
        .agents
        .update_agent(
            &agent_id,
            craftoria::agent::UpdateAgentInput {
                name: None,
                workspace_id: None,
                permission_profile_id: Some("prof_trusted".into()),
                preferred_model_id: None,
                config_json: None,
                enabled: None,
            },
        )
        .await
        .unwrap();

    let (_, task) = h
        .state
        .runtime
        .submit_session_message(SubmitSessionMessageInput {
            session_id: session.id.clone(),
            content: "Write and read notes.txt".into(),
            file_refs: vec![],
            attachments: vec![],
            explicit_model_id: None,
            planning_mode: PlanningMode::Auto,
            correlation_id: "cor_a1_001".into(),
        })
        .await
        .unwrap();

    let done = wait_for_task_status(
        &h.state,
        &task.id,
        &[TaskStatus::Completed, TaskStatus::Failed],
    )
    .await;
    assert_eq!(done.status, TaskStatus::Completed);
    assert_eq!(done.iteration_count, 3);
    assert_eq!(
        done.result_summary.as_deref(),
        Some("Verified file contents: hello craftoria")
    );
    assert_eq!(
        std::fs::read_to_string(ws_dir.join("notes.txt")).unwrap(),
        "hello craftoria"
    );

    let events = h
        .state
        .runtime
        .tasks()
        .list_task_events(&task.id, None, 100)
        .await
        .unwrap();
    assert!(events.iter().any(|e| e.event_type == "task.created"));
    assert!(events.iter().any(|e| e.event_type == "task.completed"));

    let (msgs, _) = h
        .state
        .history
        .list_messages(&session.id, None, 50)
        .await
        .unwrap();
    assert_eq!(msgs.len(), 2);
    assert_eq!(
        msgs[1].content_redacted,
        "Verified file contents: hello craftoria"
    );
}

#[tokio::test]
async fn ac_a1_002_max_iterations_halts_and_marks_failed() {
    let mut h = TestHarness::new(true).await;
    let (ws_id, ws_dir) = h.create_workspace("iter").await;
    std::fs::write(ws_dir.join("a.txt"), "data").unwrap();
    let (_, model_id, mock) = h
        .register_mock_model("mock-iter", "gpt-iter", 16000, true, false, true)
        .await;
    let agent_id = h
        .create_agent(
            "iter-agent",
            "prof_restricted",
            Some(&ws_id),
            Some(&model_id),
        )
        .await;

    for idx in 0..5 {
        mock.push_turn(MockTurn::ToolCalls {
            text_prefix: None,
            calls: vec![ToolCallRequest {
                id: format!("c_{idx}"),
                name: "read_file".into(),
                arguments: serde_json::json!({ "path": "a.txt" }),
            }],
            usage: TokenUsage::default(),
        });
    }

    let task = h
        .state
        .runtime
        .submit_task(SubmitTaskInput {
            agent_id,
            session_id: None,
            workspace_id: Some(ws_id),
            goal_id: None,
            prompt: "Keep looping".into(),
            file_refs: vec![],
            attachments: vec![],
            explicit_model_id: None,
            planning_mode: PlanningMode::Skip,
            initial_plan: None,
            max_iterations: Some(2),
            correlation_id: "cor_iter".into(),
            is_subagent: false,
        })
        .await
        .unwrap();

    let done = wait_for_task_status(
        &h.state,
        &task.id,
        &[TaskStatus::Failed, TaskStatus::Completed],
    )
    .await;
    assert_eq!(done.status, TaskStatus::Failed);
    let err = done.error_json.unwrap();
    assert_eq!(err["code"], "MAX_ITERATIONS_EXCEEDED");
}

#[tokio::test]
async fn ac_a2_001_002_planning_persisted_and_failed_step_prevents_false_completion() {
    let mut h = TestHarness::new(true).await;
    let (ws_id, _) = h.create_workspace("plan").await;
    let (_, model_id, mock) = h
        .register_mock_model("mock-plan", "gpt-plan", 16000, true, false, true)
        .await;
    let agent_id = h
        .create_agent("planner", "prof_restricted", Some(&ws_id), Some(&model_id))
        .await;

    // 1. Planning response
    mock.push_text(
        r#"{"steps":[
            {"step_id":"step_1","description":"Read missing config","status":"in_progress","depends_on":[]},
            {"step_id":"step_2","description":"Summarize config","status":"pending","depends_on":["step_1"]}
        ]}"#,
    );
    // 2. Model attempts step_1 tool on non-existent file -> fails tool call
    mock.push_turn(MockTurn::ToolCalls {
        text_prefix: None,
        calls: vec![ToolCallRequest {
            id: "c_fail".into(),
            name: "read_file".into(),
            arguments: serde_json::json!({ "path": "missing.txt" }),
        }],
        usage: TokenUsage::default(),
    });
    // 3. Model ignores failure and tries to emit final answer without re-planning
    mock.push_text("Done!");

    let task = h
        .state
        .runtime
        .submit_task(SubmitTaskInput {
            agent_id,
            session_id: None,
            workspace_id: Some(ws_id),
            goal_id: None,
            prompt: "Read config then summarize".into(),
            file_refs: vec![],
            attachments: vec![],
            explicit_model_id: None,
            planning_mode: PlanningMode::Required,
            initial_plan: None,
            max_iterations: None,
            correlation_id: "cor_plan".into(),
            is_subagent: false,
        })
        .await
        .unwrap();

    let done = wait_for_task_status(
        &h.state,
        &task.id,
        &[TaskStatus::Failed, TaskStatus::Completed],
    )
    .await;
    assert_eq!(done.status, TaskStatus::Failed);

    let events = h
        .state
        .runtime
        .tasks()
        .list_task_events(&task.id, None, 100)
        .await
        .unwrap();
    let plan_created_seq = events
        .iter()
        .find(|e| e.event_type == "task.plan_created")
        .expect("plan created persisted")
        .seq_no;
    let running_seq = events
        .iter()
        .find(|e| e.to_status.as_deref() == Some("RUNNING"))
        .expect("running transition")
        .seq_no;
    assert!(plan_created_seq < running_seq);

    // Dependency verification: step_2 remains pending and cannot be marked completed while step_1 failed.
    let mut plan = done.plan_json.unwrap();
    assert_eq!(plan.steps[0].status, PlanStepStatus::Failed);
    assert_eq!(plan.steps[1].status, PlanStepStatus::Pending);
    assert!(
        plan.mark_step("step_2", PlanStepStatus::Completed, None)
            .is_err()
    );
}

#[tokio::test]
async fn ac_a3_002_003_schema_validation_and_deny_precedence_and_discovery() {
    let mut h = TestHarness::new(true).await;
    let (ws_id, _) = h.create_workspace("sec").await;
    let (_, model_id, mock) = h
        .register_mock_model("mock-sec", "gpt-sec", 16000, true, false, true)
        .await;

    // Register a custom tool with integer schema (`AC-M7-001`)
    h.state
        .tools_registry
        .register_tool(
            RegisterToolInput {
                name: "custom_search".into(),
                source_type: "custom".into(),
                description: "Custom search".into(),
                schema_json: serde_json::json!({
                    "type": "object",
                    "properties": { "limit": { "type": "integer" } },
                    "required": ["limit"]
                }),
                risk_tier: RiskTier::Low,
                is_read_only: true,
                is_untrusted_output: false,
            },
            None,
        )
        .await
        .unwrap();

    // Restricted profile must exclude write_file/delete_file from discovery (`AC-D10-001`)
    let restricted_prof = h
        .state
        .permissions
        .load_profile("prof_restricted")
        .await
        .unwrap();
    let discovered = h
        .state
        .tools_registry
        .discover_for_profile(restricted_prof.as_ref(), None)
        .await
        .unwrap();
    assert!(!discovered.iter().any(|t| t.name == "write_file"));
    assert!(!discovered.iter().any(|t| t.name == "delete_file"));
    assert!(discovered.iter().any(|t| t.name == "read_file"));

    let agent_id = h
        .create_agent(
            "restricted-ag",
            "prof_restricted",
            Some(&ws_id),
            Some(&model_id),
        )
        .await;

    // Turn 1: invalid schema args for custom_search (`AC-A3-003`), Turn 2: denied write_file (`AC-A3-002`)
    mock.push_turn(MockTurn::ToolCalls {
        text_prefix: None,
        calls: vec![
            ToolCallRequest {
                id: "bad_schema".into(),
                name: "custom_search".into(),
                arguments: serde_json::json!({ "limit": "not_an_integer" }),
            },
            ToolCallRequest {
                id: "denied_write".into(),
                name: "write_file".into(),
                arguments: serde_json::json!({ "path": "x.txt", "content": "abc" }),
            },
        ],
        usage: TokenUsage::default(),
    });
    mock.push_text("Handled rejections safely.");

    let task = h
        .state
        .runtime
        .submit_task(SubmitTaskInput {
            agent_id,
            session_id: None,
            workspace_id: Some(ws_id),
            goal_id: None,
            prompt: "Test schema and permission denial".into(),
            file_refs: vec![],
            attachments: vec![],
            explicit_model_id: None,
            planning_mode: PlanningMode::Skip,
            initial_plan: None,
            max_iterations: None,
            correlation_id: "cor_sec".into(),
            is_subagent: false,
        })
        .await
        .unwrap();

    let done = wait_for_task_status(
        &h.state,
        &task.id,
        &[TaskStatus::Completed, TaskStatus::Failed],
    )
    .await;
    assert_eq!(done.status, TaskStatus::Completed);

    // Check audit_logs contains denial (`AC-D9-001`, `AC-I7-001`)
    let count: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM audit_logs WHERE action = 'tool_call' AND outcome = 'deny'",
    )
    .fetch_one(h.state.db.read_pool())
    .await
    .unwrap();
    assert!(count.0 >= 1);
}

#[tokio::test]
async fn ac_i3_approval_pause_hash_verify_deny_and_timeout_fail_closed() {
    let mut h = TestHarness::new(true).await;
    let (ws_id, ws_dir) = h.create_workspace("apr").await;
    std::fs::write(ws_dir.join("temp.log"), "remove me").unwrap();
    let (_, model_id, mock) = h
        .register_mock_model("mock-apr", "gpt-apr", 16000, true, false, true)
        .await;
    // Even Trusted profile must pause on High-risk `delete_file` (`AC-I3-001`)!
    let agent_id = h
        .create_agent("trusted-ag", "prof_trusted", Some(&ws_id), Some(&model_id))
        .await;

    mock.push_turn(MockTurn::ToolCalls {
        text_prefix: None,
        calls: vec![ToolCallRequest {
            id: "del_1".into(),
            name: "delete_file".into(),
            arguments: serde_json::json!({ "path": "temp.log" }),
        }],
        usage: TokenUsage::default(),
    });
    mock.push_text("File deleted after approval.");

    let task = h
        .state
        .runtime
        .submit_task(SubmitTaskInput {
            agent_id: agent_id.clone(),
            session_id: None,
            workspace_id: Some(ws_id.clone()),
            goal_id: None,
            prompt: "Delete temp.log".into(),
            file_refs: vec![],
            attachments: vec![],
            explicit_model_id: None,
            planning_mode: PlanningMode::Skip,
            initial_plan: None,
            max_iterations: None,
            correlation_id: "cor_apr".into(),
            is_subagent: false,
        })
        .await
        .unwrap();

    let paused = wait_for_task_status(&h.state, &task.id, &[TaskStatus::AwaitingApproval]).await;
    assert_eq!(paused.status, TaskStatus::AwaitingApproval);
    assert!(ws_dir.join("temp.log").exists());

    let pending = h
        .state
        .approvals
        .list(Some("pending"), Some(&task.id))
        .await
        .unwrap();
    assert_eq!(pending.len(), 1);
    let apr_id = pending[0].id.clone();

    // Tampered action hash check must fail closed
    assert!(
        h.state
            .approvals
            .verify_approved_action(&apr_id, "tampered_hash")
            .await
            .is_err()
    );

    // Approve once -> succeeds; approving second time -> 409 conflict
    h.state
        .approvals
        .decide(
            &apr_id,
            ApprovalDecision::Approved,
            Some("ok"),
            "owner",
            "cor_apr",
        )
        .await
        .unwrap();
    let double_decide = h
        .state
        .approvals
        .decide(
            &apr_id,
            ApprovalDecision::Approved,
            None,
            "owner",
            "cor_apr",
        )
        .await;
    assert!(double_decide.is_err());

    let done = wait_for_task_status(
        &h.state,
        &task.id,
        &[TaskStatus::Completed, TaskStatus::Failed],
    )
    .await;
    assert_eq!(done.status, TaskStatus::Completed);
    assert!(!ws_dir.join("temp.log").exists());

    // Now test timeout fail-closed (`approval_timeout_secs = 2` in TestHarness)
    std::fs::write(ws_dir.join("keep.log"), "stay").unwrap();
    mock.push_turn(MockTurn::ToolCalls {
        text_prefix: None,
        calls: vec![ToolCallRequest {
            id: "del_2".into(),
            name: "delete_file".into(),
            arguments: serde_json::json!({ "path": "keep.log" }),
        }],
        usage: TokenUsage::default(),
    });
    mock.push_text("Approval expired so file kept.");

    let task2 = h
        .state
        .runtime
        .submit_task(SubmitTaskInput {
            agent_id,
            session_id: None,
            workspace_id: Some(ws_id),
            goal_id: None,
            prompt: "Delete keep.log".into(),
            file_refs: vec![],
            attachments: vec![],
            explicit_model_id: None,
            planning_mode: PlanningMode::Skip,
            initial_plan: None,
            max_iterations: None,
            correlation_id: "cor_apr_exp".into(),
            is_subagent: false,
        })
        .await
        .unwrap();

    let done2 = wait_for_task_status(
        &h.state,
        &task2.id,
        &[TaskStatus::Completed, TaskStatus::Failed],
    )
    .await;
    assert_eq!(done2.status, TaskStatus::Completed);
    assert!(ws_dir.join("keep.log").exists());
}

#[tokio::test]
async fn ac_m3_clarify_m4_cancel_and_k6_crash_recovery() {
    let mut h = TestHarness::new(true).await;
    let (ws_id, _) = h.create_workspace("steer").await;
    let (_, model_id, mock) = h
        .register_mock_model("mock-steer", "gpt-steer", 16000, true, false, true)
        .await;
    let agent_id = h
        .create_agent("steer-ag", "prof_standard", Some(&ws_id), Some(&model_id))
        .await;
    let session = h
        .state
        .sessions
        .create(
            CreateSessionInput {
                agent_id: agent_id.clone(),
                workspace_id: Some(ws_id.clone()),
                title: Some("Clarify Session".into()),
            },
            "cor_m3",
        )
        .await
        .unwrap();

    // M3 Clarify
    mock.push_turn(MockTurn::ToolCalls {
        text_prefix: None,
        calls: vec![ToolCallRequest {
            id: "ask_1".into(),
            name: "ask_user".into(),
            arguments: serde_json::json!({ "question": "Which DB?", "choices": ["SQLite", "Postgres"] }),
        }],
        usage: TokenUsage::default(),
    });
    mock.push_text("Using SQLite as requested.");

    let (_, task) = h
        .state
        .runtime
        .submit_session_message(SubmitSessionMessageInput {
            session_id: session.id.clone(),
            content: "Setup DB".into(),
            file_refs: vec![],
            attachments: vec![],
            explicit_model_id: None,
            planning_mode: PlanningMode::Skip,
            correlation_id: "cor_m3".into(),
        })
        .await
        .unwrap();

    let waiting = wait_for_task_status(&h.state, &task.id, &[TaskStatus::WaitingForInput]).await;
    assert_eq!(waiting.status, TaskStatus::WaitingForInput);

    h.state
        .runtime
        .steer_session(
            &session.id,
            SteerAction::Clarify,
            Some("Use SQLite".into()),
            "cor_m3",
        )
        .await
        .unwrap();

    let done = wait_for_task_status(&h.state, &task.id, &[TaskStatus::Completed]).await;
    assert_eq!(done.status, TaskStatus::Completed);

    // M4 Cancel mid-sleep
    mock.push_turn(MockTurn::SleepThenError {
        delay: Duration::from_secs(10),
        error: craftoria::providers::ProviderError::Timeout("late".into()),
    });
    let (_, task_cancel) = h
        .state
        .runtime
        .submit_session_message(SubmitSessionMessageInput {
            session_id: session.id.clone(),
            content: "Long task".into(),
            file_refs: vec![],
            attachments: vec![],
            explicit_model_id: None,
            planning_mode: PlanningMode::Skip,
            correlation_id: "cor_m4".into(),
        })
        .await
        .unwrap();

    wait_for_task_status(&h.state, &task_cancel.id, &[TaskStatus::Running]).await;
    let cancelled = h
        .state
        .runtime
        .cancel_task(&task_cancel.id, "cor_m4")
        .await
        .unwrap();
    assert_eq!(cancelled.status, TaskStatus::Cancelled);

    // K6 Startup Recovery: insert orphaned RUNNING task & AWAITING_APPROVAL task, reopen DB
    let mut tx = h.state.db.begin_write().await.unwrap();
    sqlx::query(
        "INSERT INTO tasks (id, agent_id, correlation_id, prompt_redacted, status) VALUES ('tsk_orphan_run', ?, 'cor_k6', 'orphan', 'RUNNING')",
    )
    .bind(&agent_id)
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO tasks (id, agent_id, correlation_id, prompt_redacted, status) VALUES ('tsk_orphan_apr', ?, 'cor_k6', 'apr', 'AWAITING_APPROVAL')",
    )
    .bind(&agent_id)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();

    h.reopen(true).await;

    let rec_run = h
        .state
        .runtime
        .tasks()
        .get_task("tsk_orphan_run")
        .await
        .unwrap()
        .unwrap();
    let rec_apr = h
        .state
        .runtime
        .tasks()
        .get_task("tsk_orphan_apr")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(rec_run.status, TaskStatus::Paused);
    assert_eq!(rec_apr.status, TaskStatus::AwaitingApproval);
}

#[tokio::test]
async fn ac_a1_003_rest_background_execution_replan_recovery_and_approval_deny() {
    let mut h = TestHarness::new(true).await;
    let (ws_id, ws_dir) = h.create_workspace("rest_replan").await;
    std::fs::write(ws_dir.join("real.txt"), "recovered content").unwrap();
    std::fs::write(ws_dir.join("keep.txt"), "do not delete").unwrap();
    let (_, model_id, mock) = h
        .register_mock_model("mock-rest", "gpt-rest", 16000, true, false, true)
        .await;
    let agent_id = h
        .create_agent("rest-ag", "prof_trusted", Some(&ws_id), Some(&model_id))
        .await;
    let addr = h.spawn_http_server().await;
    let client = reqwest::Client::new();

    // 1. AC-A1-003 + Idempotency-Key: submit background task via REST with zero WS clients
    mock.push_text("Background completed without World View or WS");
    let idem_resp1 = client
        .post(format!("http://{addr}/api/v1/tasks"))
        .bearer_auth(&h.token)
        .header("Idempotency-Key", "idem_key_1")
        .json(&serde_json::json!({
            "agent_id": agent_id,
            "workspace_id": ws_id,
            "prompt": "Run background job",
            "planning_mode": "skip"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(idem_resp1.status(), reqwest::StatusCode::ACCEPTED);
    let body1: serde_json::Value = idem_resp1.json().await.unwrap();
    let task_id = body1["data"]["id"].as_str().unwrap().to_string();

    let idem_resp2 = client
        .post(format!("http://{addr}/api/v1/tasks"))
        .bearer_auth(&h.token)
        .header("Idempotency-Key", "idem_key_1")
        .json(&serde_json::json!({
            "agent_id": agent_id,
            "workspace_id": ws_id,
            "prompt": "Run background job",
            "planning_mode": "skip"
        }))
        .send()
        .await
        .unwrap();
    let body2: serde_json::Value = idem_resp2.json().await.unwrap();
    assert_eq!(body2["data"]["id"], task_id);

    let done = wait_for_task_status(&h.state, &task_id, &[TaskStatus::Completed]).await;
    assert_eq!(done.status, TaskStatus::Completed);

    // 2. AC-A2-002 recovery path: step_1 fails -> agent calls update_plan to revise -> completes
    mock.push_text(
        r#"{"steps":[
            {"step_id":"s1","description":"Try old path","status":"in_progress","depends_on":[]},
            {"step_id":"s2","description":"Finish","status":"pending","depends_on":["s1"]}
        ]}"#,
    );
    mock.push_turn(MockTurn::ToolCalls {
        text_prefix: None,
        calls: vec![ToolCallRequest {
            id: "c_miss".into(),
            name: "read_file".into(),
            arguments: serde_json::json!({ "path": "old_missing.txt" }),
        }],
        usage: TokenUsage::default(),
    });
    mock.push_turn(MockTurn::ToolCalls {
        text_prefix: None,
        calls: vec![
            ToolCallRequest {
                id: "c_replan".into(),
                name: "update_plan".into(),
                arguments: serde_json::json!({
                    "steps": [
                        { "step_id": "s1", "description": "Fallback to real.txt", "status": "completed", "depends_on": [] },
                        { "step_id": "s2", "description": "Summarize real.txt", "status": "completed", "depends_on": ["s1"] }
                    ]
                }),
            },
            ToolCallRequest {
                id: "c_read_real".into(),
                name: "read_file".into(),
                arguments: serde_json::json!({ "path": "real.txt" }),
            },
        ],
        usage: TokenUsage::default(),
    });
    mock.push_text("Recovered and read: recovered content");

    let replan_task = h
        .state
        .runtime
        .submit_task(SubmitTaskInput {
            agent_id: agent_id.clone(),
            session_id: None,
            workspace_id: Some(ws_id.clone()),
            goal_id: None,
            prompt: "Read file with replanning".into(),
            file_refs: vec![],
            attachments: vec![],
            explicit_model_id: None,
            planning_mode: PlanningMode::Required,
            initial_plan: None,
            max_iterations: None,
            correlation_id: "cor_replan".into(),
            is_subagent: false,
        })
        .await
        .unwrap();
    let replan_done = wait_for_task_status(
        &h.state,
        &replan_task.id,
        &[TaskStatus::Completed, TaskStatus::Failed],
    )
    .await;
    assert_eq!(replan_done.status, TaskStatus::Completed);

    // 3. AC-I3-002 REST Deny approval flow
    mock.push_turn(MockTurn::ToolCalls {
        text_prefix: None,
        calls: vec![ToolCallRequest {
            id: "c_del".into(),
            name: "delete_file".into(),
            arguments: serde_json::json!({ "path": "keep.txt" }),
        }],
        usage: TokenUsage::default(),
    });
    mock.push_text("Understood, deletion cancelled.");

    let deny_task = h
        .state
        .runtime
        .submit_task(SubmitTaskInput {
            agent_id,
            session_id: None,
            workspace_id: Some(ws_id),
            goal_id: None,
            prompt: "Try deleting keep.txt".into(),
            file_refs: vec![],
            attachments: vec![],
            explicit_model_id: None,
            planning_mode: PlanningMode::Skip,
            initial_plan: None,
            max_iterations: None,
            correlation_id: "cor_deny_rest".into(),
            is_subagent: false,
        })
        .await
        .unwrap();

    wait_for_task_status(&h.state, &deny_task.id, &[TaskStatus::AwaitingApproval]).await;
    let aprs: serde_json::Value = client
        .get(format!(
            "http://{addr}/api/v1/approvals?status=pending&task_id={}",
            deny_task.id
        ))
        .bearer_auth(&h.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let apr_id = aprs["data"][0]["id"].as_str().unwrap();

    let decide_resp = client
        .post(format!("http://{addr}/api/v1/approvals/{apr_id}/decide"))
        .bearer_auth(&h.token)
        .json(&serde_json::json!({ "decision": "denied", "note": "Keep file!" }))
        .send()
        .await
        .unwrap();
    assert_eq!(decide_resp.status(), reqwest::StatusCode::OK);

    // Second decide returns 409 Conflict
    let double_resp = client
        .post(format!("http://{addr}/api/v1/approvals/{apr_id}/decide"))
        .bearer_auth(&h.token)
        .json(&serde_json::json!({ "decision": "approved" }))
        .send()
        .await
        .unwrap();
    assert_eq!(double_resp.status(), reqwest::StatusCode::CONFLICT);

    let deny_done = wait_for_task_status(&h.state, &deny_task.id, &[TaskStatus::Completed]).await;
    assert_eq!(deny_done.status, TaskStatus::Completed);
    assert!(ws_dir.join("keep.txt").exists());
}

#[tokio::test]
async fn m4_live_redirect_steering_and_f9_pause_resume() {
    let mut h = TestHarness::new(true).await;
    let (_, model_id, mock) = h
        .register_mock_model("mock-f9", "gpt-f9", 16000, true, false, true)
        .await;
    let agent_id = h
        .create_agent("f9-ag", "prof_restricted", None, Some(&model_id))
        .await;
    let session = h
        .state
        .sessions
        .create(
            CreateSessionInput {
                agent_id,
                workspace_id: None,
                title: Some("Steer & Pause".into()),
            },
            "cor_f9",
        )
        .await
        .unwrap();

    // 1. Live redirect interrupts sleeping model stream and injects steering prompt on next turn
    mock.push_turn(MockTurn::SleepThenError {
        delay: Duration::from_secs(10),
        error: craftoria::providers::ProviderError::Timeout("late".into()),
    });
    mock.push_text("Redirected response honored.");

    let (_, task_redir) = h
        .state
        .runtime
        .submit_session_message(SubmitSessionMessageInput {
            session_id: session.id.clone(),
            content: "Original slow prompt".into(),
            file_refs: vec![],
            attachments: vec![],
            explicit_model_id: None,
            planning_mode: PlanningMode::Skip,
            correlation_id: "cor_redir".into(),
        })
        .await
        .unwrap();

    wait_for_task_status(&h.state, &task_redir.id, &[TaskStatus::Running]).await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    h.state
        .runtime
        .steer_session(
            &session.id,
            SteerAction::Redirect,
            Some("Switch to concise mode".into()),
            "cor_redir",
        )
        .await
        .unwrap();

    let redir_done = wait_for_task_status(&h.state, &task_redir.id, &[TaskStatus::Completed]).await;
    assert_eq!(redir_done.status, TaskStatus::Completed);
    assert_eq!(
        redir_done.result_summary.as_deref(),
        Some("Redirected response honored.")
    );
    let recorded = mock.recorded_requests();
    assert!(
        recorded
            .last()
            .unwrap()
            .messages
            .iter()
            .any(|m| m.content.contains("Switch to concise mode"))
    );

    // 2. F9 Pause & Resume
    mock.push_turn(MockTurn::SleepThenError {
        delay: Duration::from_secs(10),
        error: craftoria::providers::ProviderError::Timeout("late".into()),
    });
    mock.push_text("Resumed and completed.");

    let (_, task_pause) = h
        .state
        .runtime
        .submit_session_message(SubmitSessionMessageInput {
            session_id: session.id.clone(),
            content: "Long pauseable job".into(),
            file_refs: vec![],
            attachments: vec![],
            explicit_model_id: None,
            planning_mode: PlanningMode::Skip,
            correlation_id: "cor_f9".into(),
        })
        .await
        .unwrap();

    wait_for_task_status(&h.state, &task_pause.id, &[TaskStatus::Running]).await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    h.state
        .runtime
        .pause_task(&task_pause.id, "cor_f9")
        .await
        .unwrap();
    let paused = wait_for_task_status(&h.state, &task_pause.id, &[TaskStatus::Paused]).await;
    assert_eq!(paused.status, TaskStatus::Paused);

    h.state
        .runtime
        .resume_task(&task_pause.id, "cor_f9")
        .await
        .unwrap();
    let resumed_done =
        wait_for_task_status(&h.state, &task_pause.id, &[TaskStatus::Completed]).await;
    assert_eq!(resumed_done.status, TaskStatus::Completed);
    assert_eq!(
        resumed_done.result_summary.as_deref(),
        Some("Resumed and completed.")
    );
}

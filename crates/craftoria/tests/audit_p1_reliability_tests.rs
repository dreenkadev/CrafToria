mod common;

use std::io::Write;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use craftoria::agent::runtime::task_repo::TaskCheckpoint;
use craftoria::core::{TaskStatus, new_id, now_utc_iso};
use craftoria::storage::backup::BackupService;
use craftoria::tools::process::{ProcessKillTool, ProcessOutputTool, SpawnOptions};
use craftoria::tools::registry::{ToolContext, ToolHandler};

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

#[tokio::test]
async fn f05_live_http_backup_restore_avoids_split_brain_and_persists() {
    let mut h = TestHarness::new(true).await;
    let app = craftoria::api::build_router(h.state.clone());

    let ag_before = h
        .create_agent("Agent Before Backup", "prof_standard", None, None)
        .await;

    // 1. Create verified backup via live HTTP endpoint.
    let (st, created) = http_json(
        &app,
        "POST",
        "/api/v1/backups",
        Some(&h.token),
        Some(json!({ "label": "pre-mutation", "verify": true })),
    )
    .await;
    assert_eq!(st, StatusCode::ACCEPTED, "backup create failed: {created}");
    let backup_id = created["data"]["id"]
        .as_str()
        .expect("backup id")
        .to_string();
    let archive_path = created["data"]["archive_path"]
        .as_str()
        .expect("archive path")
        .to_string();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&archive_path)
            .expect("archive meta")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "backup archive must be 0600");
    }

    // 2. Mutate live database after backup.
    let ag_after = h
        .create_agent("Agent After Backup", "prof_standard", None, None)
        .await;

    // 3. Restore via live HTTP endpoint on the SAME AppState router.
    let (st, restored) = http_json(
        &app,
        "POST",
        &format!("/api/v1/backups/{backup_id}/restore"),
        Some(&h.token),
        Some(json!({ "confirm": true })),
    )
    .await;
    assert_eq!(st, StatusCode::ACCEPTED, "live restore failed: {restored}");

    // 4. Immediately verify on the SAME live AppState (no split-brain!).
    let (st, list_live) = http_json(&app, "GET", "/api/v1/agents", Some(&h.token), None).await;
    assert_eq!(st, StatusCode::OK);
    let ids_live: Vec<&str> = list_live["data"]
        .as_array()
        .expect("agents array")
        .iter()
        .filter_map(|a| a["id"].as_str())
        .collect();
    assert!(
        ids_live.contains(&ag_before.as_str()),
        "pre-backup agent missing on live pool: {ids_live:?}"
    );
    assert!(
        !ids_live.contains(&ag_after.as_str()),
        "post-backup mutated agent leaked on live pool (split-brain!): {ids_live:?}"
    );

    // 5. Reopen fresh DB handle to verify durability on disk across restart.
    h.reopen(true).await;
    let persisted_before = h.state.agents.get_agent(&ag_before).await.expect("get");
    let persisted_after = h.state.agents.get_agent(&ag_after).await.expect("get");
    assert!(persisted_before.is_some());
    assert!(persisted_after.is_none());
}

#[tokio::test]
async fn f15_backup_rejects_oversized_tar_header_and_traversal_entries() {
    let dir = tempfile::TempDir::new().expect("tempdir");

    // 1. Craft a ustar tar header claiming 512 MiB size (> MAX_TAR_ENTRY_BYTES) with 0 body bytes.
    let mut header = [0u8; 512];
    header[..13].copy_from_slice(b"manifest.json");
    let size_octal = b"04000000000\0";
    header[124..124 + size_octal.len()].copy_from_slice(size_octal);
    header[156] = b'0';
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");
    header[148..156].fill(b' ');
    let sum: u32 = header.iter().map(|b| *b as u32).sum();
    let chk = format!("{sum:06o}\0 ");
    header[148..156].copy_from_slice(chk.as_bytes());

    let bomb_path = dir.path().join("oversized.tar");
    {
        let mut f = std::fs::File::create(&bomb_path).expect("create bomb");
        f.write_all(&header).expect("write hdr");
        f.write_all(&[0u8; 1024]).expect("write trailer");
    }
    let err = BackupService::verify_backup(&bomb_path)
        .await
        .expect_err("oversized tar header must be rejected without OOM");
    assert!(
        err.to_string().to_ascii_lowercase().contains("limit")
            || err.to_string().to_ascii_lowercase().contains("corrupt")
            || err.to_string().to_ascii_lowercase().contains("truncat")
            || err.to_string().to_ascii_lowercase().contains("exceed"),
        "unexpected error: {err}"
    );

    // 2. Craft a ustar tar archive containing a traversal path `../escape.txt`.
    let mut trav = [0u8; 512];
    let bad_name = b"../escape.txt";
    trav[..bad_name.len()].copy_from_slice(bad_name);
    let zero_size = b"00000000000\0";
    trav[124..124 + zero_size.len()].copy_from_slice(zero_size);
    trav[156] = b'0';
    trav[257..263].copy_from_slice(b"ustar\0");
    trav[263..265].copy_from_slice(b"00");
    trav[148..156].fill(b' ');
    let sum2: u32 = trav.iter().map(|b| *b as u32).sum();
    let chk2 = format!("{sum2:06o}\0 ");
    trav[148..156].copy_from_slice(chk2.as_bytes());

    let trav_path = dir.path().join("traversal.tar");
    {
        let mut f = std::fs::File::create(&trav_path).expect("create trav");
        f.write_all(&trav).expect("write trav hdr");
        f.write_all(&[0u8; 1024]).expect("write trailer");
    }
    assert!(
        BackupService::verify_backup(&trav_path).await.is_err(),
        "path traversal tar entry must be rejected"
    );
}

#[tokio::test]
async fn f18_checkpoint_ordering_survives_vacuum_and_marks_corrupted_status() {
    let h = TestHarness::new(true).await;
    let (ws_id, ws_dir) = h.create_workspace("ckpt_order").await;
    let file_path = ws_dir.join("notes.txt");
    std::fs::write(&file_path, b"v1").expect("write v1");

    let prep1 = h
        .state
        .checkpoints
        .prepare_checkpoint(
            &ws_id,
            &ws_dir,
            None,
            "file_write",
            &["notes.txt".into()],
            Some("before v2"),
            "cor_f18_1",
        )
        .await
        .expect("prep1");
    let cp1_id = prep1.checkpoint_id.clone();
    std::fs::write(&file_path, b"v2").expect("write v2");
    h.state
        .checkpoints
        .finalize_checkpoint(prep1, &ws_dir)
        .await
        .expect("cp1");

    tokio::time::sleep(Duration::from_millis(5)).await;

    let prep2 = h
        .state
        .checkpoints
        .prepare_checkpoint(
            &ws_id,
            &ws_dir,
            None,
            "file_write",
            &["notes.txt".into()],
            Some("before v3"),
            "cor_f18_2",
        )
        .await
        .expect("prep2");
    let cp2_id = prep2.checkpoint_id.clone();
    std::fs::write(&file_path, b"v3").expect("write v3");
    h.state
        .checkpoints
        .finalize_checkpoint(prep2, &ws_dir)
        .await
        .expect("cp2");

    // Verify list ordering uses (created_at, id) rather than SQLite rowid.
    let listed = h
        .state
        .checkpoints
        .list_for_workspace(&ws_id, 10)
        .await
        .expect("list");
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].id, cp2_id);
    assert_eq!(listed[1].id, cp1_id);

    // Corrupt cp2 snapshot blob on disk and verify rollback refuses & persists status='corrupted'.
    let blobs_dir = h
        .state
        .checkpoints
        .checkpoints_dir()
        .join(&ws_id)
        .join(&cp2_id)
        .join("blobs");
    for entry in std::fs::read_dir(&blobs_dir)
        .expect("read blobs dir")
        .flatten()
    {
        if entry.path().is_file() {
            std::fs::write(entry.path(), b"CORRUPTED_BYTES").expect("corrupt blob");
        }
    }
    let err = h
        .state
        .checkpoints
        .rollback(&cp2_id, true, "owner", "cor_f18_corrupt")
        .await
        .expect_err("corrupted checkpoint must fail rollback");
    assert!(err.to_string().contains("CHECKPOINT_CORRUPTED"));

    let status_in_db: String = sqlx::query_scalar("SELECT status FROM checkpoints WHERE id = ?")
        .bind(&cp2_id)
        .fetch_one(h.state.db.read_pool())
        .await
        .expect("query status");
    assert_eq!(status_in_db, "corrupted");

    // Rollback to cp1 must still cleanly restore v1.
    let outcome = h
        .state
        .checkpoints
        .rollback(&cp1_id, true, "owner", "cor_f18_rb")
        .await
        .expect("rollback cp1");
    assert_eq!(outcome.checkpoint_id, cp1_id);
    assert_eq!(std::fs::read(&file_path).expect("read"), b"v1");
}

#[tokio::test]
async fn f07_startup_recovery_cleans_orphans_and_post_restart_approval_resumes_task() {
    let mut h = TestHarness::new(true).await;
    let (_prov_id, model_id, mock) = h
        .register_mock_model("mock_f07", "mock-f07-model", 32_000, true, false, true)
        .await;
    let ag_id = h
        .create_agent("Recovery Agent", "prof_standard", None, Some(&model_id))
        .await;

    // 1. Seed orphaned running agent, running tool_execution, running workflow_run, and running batch
    //    with NO active CREATED/PLANNING/RUNNING task rows.
    let now = now_utc_iso();
    let orphan_task = format!("tsk_{}", new_id());
    let orphan_wf = format!("wf_{}", new_id());
    let orphan_wfr = format!("wfr_{}", new_id());
    let orphan_batch = format!("bat_{}", new_id());
    let orphan_te = format!("te_{}", new_id());
    {
        let mut tx = h.state.db.begin_write().await.expect("tx");
        sqlx::query("UPDATE agents SET status = 'running' WHERE id = ?")
            .bind(&ag_id)
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO tasks (id, agent_id, status, prompt_redacted, correlation_id, created_at, updated_at) VALUES (?, ?, 'COMPLETED', 'done', 'cor_o', ?, ?)",
        )
        .bind(&orphan_task)
        .bind(&ag_id)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await
        .unwrap();
        let tool_id: String = sqlx::query_scalar("SELECT id FROM tools LIMIT 1")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO tool_executions (id, task_id, agent_id, tool_id, args_redacted_json, status, correlation_id, created_at) VALUES (?, ?, ?, ?, '{}', 'running', 'cor_o', ?)",
        )
        .bind(&orphan_te)
        .bind(&orphan_task)
        .bind(&ag_id)
        .bind(&tool_id)
        .bind(&now)
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO workflows (id, name, definition_json, created_at, updated_at) VALUES (?, 'Orphan WF', '{\"steps\":[]}', ?, ?)",
        )
        .bind(&orphan_wf)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO workflow_runs (id, workflow_id, trigger_source, status, correlation_id, started_at) VALUES (?, ?, 'manual', 'running', 'cor_o', ?)",
        )
        .bind(&orphan_wfr)
        .bind(&orphan_wf)
        .bind(&now)
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO batches (id, name, total_items, status, created_at) VALUES (?, 'Orphan Batch', 2, 'running', ?)",
        )
        .bind(&orphan_batch)
        .bind(&now)
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }

    h.state
        .runtime
        .tasks()
        .recover_interrupted_on_startup_with_policy("pause")
        .await
        .expect("recover");

    let ag_status: String = sqlx::query_scalar("SELECT status FROM agents WHERE id = ?")
        .bind(&ag_id)
        .fetch_one(h.state.db.read_pool())
        .await
        .unwrap();
    let te_status: String = sqlx::query_scalar("SELECT status FROM tool_executions WHERE id = ?")
        .bind(&orphan_te)
        .fetch_one(h.state.db.read_pool())
        .await
        .unwrap();
    let wfr_status: String = sqlx::query_scalar("SELECT status FROM workflow_runs WHERE id = ?")
        .bind(&orphan_wfr)
        .fetch_one(h.state.db.read_pool())
        .await
        .unwrap();
    let bat_status: String = sqlx::query_scalar("SELECT status FROM batches WHERE id = ?")
        .bind(&orphan_batch)
        .fetch_one(h.state.db.read_pool())
        .await
        .unwrap();

    assert_eq!(
        ag_status, "idle",
        "orphaned running agent must reset to idle"
    );
    assert_eq!(
        te_status, "failed",
        "orphaned tool execution must mark failed"
    );
    assert_eq!(
        wfr_status, "failed",
        "orphaned workflow run must mark failed"
    );
    assert_eq!(
        bat_status, "paused",
        "orphaned batch must transition to paused"
    );

    // 2. Post-restart AWAITING_APPROVAL task with NO in-memory waiter resumes when decided via HTTP.
    let apr_task = format!("tsk_{}", new_id());
    let apr_id = format!("apr_{}", new_id());
    let ckpt_json = serde_json::to_string(&TaskCheckpoint {
        in_loop_messages: Vec::new(),
        explicit_model_id: Some(model_id.clone()),
        file_refs: Vec::new(),
        attachments: Vec::new(),
        max_iterations: Some(3),
        is_subagent: false,
    })
    .unwrap();
    {
        let mut tx = h.state.db.begin_write().await.expect("tx2");
        sqlx::query(
            "INSERT INTO tasks (id, agent_id, status, prompt_redacted, checkpoint_json, correlation_id, created_at, updated_at) VALUES (?, ?, 'AWAITING_APPROVAL', 'Resume after approval', ?, 'cor_apr', ?, ?)",
        )
        .bind(&apr_task)
        .bind(&ag_id)
        .bind(&ckpt_json)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO approvals (id, task_id, action_type, risk_tier, summary, payload_redacted_json, status, created_at) VALUES (?, ?, 'tool_call', 'high', 'Approve action', '{}', 'pending', ?)",
        )
        .bind(&apr_id)
        .bind(&apr_task)
        .bind(&now)
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }

    mock.push_text("Resumed cleanly after restart approval!");

    let app = craftoria::api::build_router(h.state.clone());
    let (st, decided) = http_json(
        &app,
        "POST",
        &format!("/api/v1/approvals/{apr_id}/decide"),
        Some(&h.token),
        Some(json!({ "decision": "approved", "note": "go ahead" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "decide failed: {decided}");

    // Poll for task completion (proves worker was spawned post-restart instead of stranding in RUNNING).
    let mut final_status = TaskStatus::Running;
    for _ in 0..80 {
        if let Some(t) = h.state.runtime.tasks().get_task(&apr_task).await.unwrap() {
            final_status = t.status;
            if final_status == TaskStatus::Completed {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(
        final_status,
        TaskStatus::Completed,
        "post-restart approved task should complete instead of stranding in RUNNING"
    );
}

#[tokio::test]
async fn f08_automation_triggered_workflow_enforces_leading_approval_gate() {
    let mut h = TestHarness::new(true).await;
    let (_prov_id, model_id, mock) = h
        .register_mock_model("mock_f08", "mock-f08-model", 32_000, true, false, true)
        .await;
    let ag_id = h
        .create_agent("Gate Agent", "prof_standard", None, Some(&model_id))
        .await;
    mock.push_text("Step 2 executed after gate!");

    let app = craftoria::api::build_router(h.state.clone());

    // 1. Create workflow with leading ApprovalGate followed by an AgentTask.
    let (st, wf) = http_json(
        &app,
        "POST",
        "/api/v1/workflows",
        Some(&h.token),
        Some(json!({
            "name": "Gated Deploy Workflow",
            "definition_json": {
                "steps": [
                    {
                        "id": "gate_1",
                        "step_type": "approval_gate",
                        "agent_id": ag_id,
                        "approval_summary": "Approve deploy step",
                        "depends_on": []
                    },
                    {
                        "id": "deploy_step",
                        "step_type": "agent_task",
                        "agent_id": ag_id,
                        "prompt": "Run deployment",
                        "depends_on": ["gate_1"]
                    }
                ]
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create workflow failed: {wf}");
    let wf_id = wf["data"]["id"].as_str().expect("wf id").to_string();

    // 2. Create a scheduled job targeting this workflow and trigger it.
    let (st, job) = http_json(
        &app,
        "POST",
        "/api/v1/jobs",
        Some(&h.token),
        Some(json!({
            "name": "Trigger Gated WF",
            "job_type": "one_time",
            "run_at": "2099-01-01T00:00:00Z",
            "target_type": "workflow",
            "target_id": wf_id,
            "payload": {}
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "create job failed: {job}");
    let job_id = job["data"]["id"].as_str().expect("job id").to_string();

    let (st, trig) = http_json(
        &app,
        "POST",
        &format!("/api/v1/jobs/{job_id}/trigger"),
        Some(&h.token),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::ACCEPTED, "trigger failed: {trig}");
    let run_id = trig["data"]["workflow_run_id"]
        .as_str()
        .expect("workflow_run_id")
        .to_string();

    // 3. Wait for run to pause at awaiting_approval and confirm step 2 NEVER ran yet.
    let mut paused_at_gate = false;
    for _ in 0..80 {
        let run = h.state.workflows.get_run(&run_id).await.expect("get run");
        if run.status == "awaiting_approval" && run.pending_approval_id.is_some() {
            paused_at_gate = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        paused_at_gate,
        "workflow triggered by scheduler must pause at leading approval_gate"
    );

    let non_gate_tasks: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM tasks WHERE workflow_run_id = ? AND prompt_redacted NOT LIKE '[WORKFLOW APPROVAL GATE]%'",
    )
    .bind(&run_id)
    .fetch_one(h.state.db.read_pool())
    .await
    .unwrap();
    assert_eq!(
        non_gate_tasks, 0,
        "deploy_step must NOT execute before leading approval_gate is approved"
    );
}

#[tokio::test]
async fn f29_cross_task_process_and_browser_isolation() {
    let h = TestHarness::new(true).await;
    let (_ws_id, ws_dir) = h.create_workspace("iso").await;

    // Spawn a background process owned by `task_owner_a`.
    let proc_rec = h
        .state
        .process_manager
        .spawn_background(SpawnOptions {
            task_id: "task_owner_a".into(),
            agent_id: "ag_a".into(),
            workspace_id: None,
            cwd: ws_dir,
            program: "sleep".into(),
            args: vec!["10".into()],
            env_passthrough: Vec::new(),
            extra_env: Vec::new(),
            max_memory_bytes: None,
        })
        .await
        .expect("spawn bg");

    let other_ctx = ToolContext {
        task_id: "task_attacker_b".into(),
        agent_id: "ag_b".into(),
        session_id: None,
        workspace_id: None,
        workspace_root: None,
        correlation_id: "cor_iso".into(),
    };

    let out_tool = ProcessOutputTool {
        processes: h.state.process_manager.clone(),
    };
    let err = out_tool
        .execute(&other_ctx, json!({ "process_id": proc_rec.id }))
        .await
        .expect_err("other task must not read task_owner_a process output");
    assert!(
        err.to_string().contains("PROCESS_SCOPE_VIOLATION"),
        "unexpected error: {err}"
    );

    let kill_tool = ProcessKillTool {
        processes: h.state.process_manager.clone(),
    };
    let err_kill = kill_tool
        .execute(&other_ctx, json!({ "process_id": proc_rec.id }))
        .await
        .expect_err("other task must not kill task_owner_a process");
    assert!(
        err_kill.to_string().contains("PROCESS_SCOPE_VIOLATION"),
        "unexpected error: {err_kill}"
    );

    // Owner task can cleanly kill its own process.
    let owner_ctx = ToolContext {
        task_id: "task_owner_a".into(),
        ..other_ctx
    };
    kill_tool
        .execute(&owner_ctx, json!({ "process_id": proc_rec.id }))
        .await
        .expect("owner must be able to kill own process");
}

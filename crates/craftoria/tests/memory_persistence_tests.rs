use std::path::PathBuf;

use craftoria::core::{CraftoriaError, new_uuid};
use craftoria::events::EventBus;
use craftoria::memory::{
    CreateMemoryInput, MemoryPrecedenceTier, MemoryRuntimePort, MemoryScope, MemoryScopeType,
    MemorySearchQuery, MemoryService, MemoryServiceConfig, PromoteSessionMemoryInput,
    RuntimeMemoryContextRequest,
};
use craftoria::security::{CallerContext, SecretRedactor};
use craftoria::storage::{SqliteStorage, SqliteStorageConfig};

struct TempDb {
    dir: PathBuf,
    db_path: PathBuf,
}

impl TempDb {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("craftoria_{name}_{}", new_uuid()));
        std::fs::create_dir_all(&dir).expect("create temp test dir");
        let db_path = dir.join("craftoria.db");
        Self { dir, db_path }
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn seed_workspace_and_session(
    storage: &SqliteStorage,
    workspace_id: &str,
    workspace_root: &str,
    agent_id: &str,
    session_id: &str,
) {
    let ws = workspace_id.to_owned();
    let root = workspace_root.to_owned();
    let ag = agent_id.to_owned();
    let sess = session_id.to_owned();

    storage
        .write_tx(move |tx| {
            Box::pin(async move {
                sqlx::query(
                    r#"
                    INSERT OR IGNORE INTO permission_profiles (id, name, rules_json, default_risk_policy, is_builtin)
                    VALUES ('prof_std', 'Test Standard', '{"allow":["read_file"],"deny":[]}', 'ask_medium', 1)
                    "#,
                )
                .execute(&mut **tx)
                .await?;

                sqlx::query(
                    r#"
                    INSERT OR IGNORE INTO agent_roles (id, name, system_prompt, is_builtin)
                    VALUES ('role_main', 'Main', 'Main assistant role', 1)
                    "#,
                )
                .execute(&mut **tx)
                .await?;

                sqlx::query(
                    r#"
                    INSERT OR IGNORE INTO workspaces (id, name, root_path, default_profile_id)
                    VALUES (?1, ?2, ?3, 'prof_std')
                    "#,
                )
                .bind(&ws)
                .bind(format!("Workspace {ws}"))
                .bind(&root)
                .execute(&mut **tx)
                .await?;

                sqlx::query(
                    r#"
                    INSERT OR IGNORE INTO agents (id, name, role_id, workspace_id, permission_profile_id)
                    VALUES (?1, ?2, 'role_main', ?3, 'prof_std')
                    "#,
                )
                .bind(&ag)
                .bind(format!("Agent {ag}"))
                .bind(&ws)
                .execute(&mut **tx)
                .await?;

                sqlx::query(
                    r#"
                    INSERT OR IGNORE INTO sessions (id, title, agent_id, workspace_id)
                    VALUES (?1, 'Test Session', ?2, ?3)
                    "#,
                )
                .bind(&sess)
                .bind(&ag)
                .bind(&ws)
                .execute(&mut **tx)
                .await?;

                Ok(())
            })
        })
        .await
        .expect("seed workspace and session");
}

#[tokio::test]
async fn ac_b1_001_persistent_memory_survives_backend_restart() {
    let tmp = TempDb::new("ac_b1_001");
    let owner = CallerContext::owner("default", ["memories:read", "memories:write"]);

    // Session 1: store persistent user and project memories, then shut down storage completely.
    let stored_id = {
        let storage = SqliteStorage::connect(SqliteStorageConfig::for_file(&tmp.db_path))
            .await
            .expect("connect initial db");
        let svc = MemoryService::with_defaults(storage.clone());

        let mut user_mem = CreateMemoryInput::new(
            MemoryScope::user("default"),
            "Always reply with concise Rust 2021 code examples.",
        );
        user_mem.tags = vec!["preference".into(), "Rust".into()];

        let outcome = svc
            .store_memory(&owner, user_mem)
            .await
            .expect("store persistent memory");
        assert!(outcome.created);

        storage.shutdown().await.expect("shutdown initial db");
        outcome.memory.id
    };

    // Session 2 after simulated backend restart: reopen DB and verify retrieval & FTS5 search.
    let storage_reopened = SqliteStorage::connect(SqliteStorageConfig::for_file(&tmp.db_path))
        .await
        .expect("reopen db after restart");
    let svc_reopened = MemoryService::with_defaults(storage_reopened.clone());

    let fetched = svc_reopened
        .get_memory(&owner, &stored_id)
        .await
        .expect("fetch persisted memory after restart");
    assert_eq!(
        fetched.content,
        "Always reply with concise Rust 2021 code examples."
    );
    assert_eq!(fetched.tags, vec!["preference", "rust"]);

    let mut query = MemorySearchQuery::for_scope(MemoryScope::user("default"));
    query.q = Some("concise rust".into());
    let results = svc_reopened
        .search_scoped(&owner, query)
        .await
        .expect("search persisted memory after restart");
    assert_eq!(results.items.len(), 1);
    assert_eq!(results.items[0].memory.id, stored_id);

    storage_reopened
        .shutdown()
        .await
        .expect("shutdown reopened db");
}

#[tokio::test]
async fn ac_b2_001_user_memory_crosses_workspaces_with_project_precedence() {
    let tmp = TempDb::new("ac_b2_001");
    let storage = SqliteStorage::connect(SqliteStorageConfig::for_file(&tmp.db_path))
        .await
        .expect("connect db");
    seed_workspace_and_session(&storage, "ws_a", "/tmp/ws_a", "ag_1", "sess_a").await;
    seed_workspace_and_session(&storage, "ws_b", "/tmp/ws_b", "ag_2", "sess_b").await;

    let svc = MemoryService::with_defaults(storage.clone());
    let owner = CallerContext::owner("default", ["memories:read", "memories:write"]);

    // Save User Memory preference + Project B rule.
    svc.store_memory(
        &owner,
        CreateMemoryInput::new(
            MemoryScope::user("default"),
            "User preference: concise explanations and minimal logging.",
        ),
    )
    .await
    .expect("save user memory");

    svc.store_memory(
        &owner,
        CreateMemoryInput::new(
            MemoryScope::project("ws_b"),
            "Project rule: verbose audit logging is mandatory in Workspace B.",
        ),
    )
    .await
    .expect("save project B memory");

    // Agent running a new session in Workspace B retrieves both Project B rule and User preference,
    // with Project rule ordered strictly ahead of User preference (`FR-B2-002`).
    let agent_b = CallerContext::main_agent("ag_2", Some("ws_b".into()), Some("sess_b".into()));
    let mut req = RuntimeMemoryContextRequest::new("ag_2");
    req.workspace_id = Some("ws_b".into());
    req.session_id = Some("sess_b".into());
    req.query = Some("logging".into());

    let bundle = svc
        .retrieve_for_context(&agent_b, req)
        .await
        .expect("retrieve context in workspace B");

    assert_eq!(bundle.project_memories.len(), 1);
    assert_eq!(bundle.user_memories.len(), 1);

    let ordered = bundle.precedence_ordered();
    assert_eq!(ordered[0].0, MemoryPrecedenceTier::Project);
    assert!(ordered[0].1.memory.content.contains("Workspace B"));
    assert_eq!(ordered[1].0, MemoryPrecedenceTier::User);
    assert!(ordered[1].1.memory.content.contains("User preference"));

    storage.shutdown().await.expect("shutdown db");
}

#[tokio::test]
async fn ac_b3_001_project_memory_isolated_and_cascades_on_workspace_delete() {
    let tmp = TempDb::new("ac_b3_001");
    let storage = SqliteStorage::connect(SqliteStorageConfig::for_file(&tmp.db_path))
        .await
        .expect("connect db");
    seed_workspace_and_session(&storage, "ws_a", "/tmp/ws_a", "ag_a", "sess_a").await;
    seed_workspace_and_session(&storage, "ws_b", "/tmp/ws_b", "ag_b", "sess_b").await;

    let svc = MemoryService::new(
        storage.clone(),
        SecretRedactor::new(),
        EventBus::default(),
        MemoryServiceConfig {
            require_existing_workspace: true,
            ..Default::default()
        },
    );

    let owner = CallerContext::owner("default", ["memories:read", "memories:write"]);

    // Nonexistent workspace must be rejected when require_existing_workspace = true.
    let missing_ws_err = svc
        .store_memory(
            &owner,
            CreateMemoryInput::new(MemoryScope::project("ws_missing"), "Should fail"),
        )
        .await
        .expect_err("reject missing workspace");
    assert_eq!(missing_ws_err.error_code(), "WORKSPACE_NOT_FOUND");

    // Store project memory for Workspace A.
    let mem_a = svc
        .store_memory(
            &owner,
            CreateMemoryInput::new(
                MemoryScope::project("ws_a"),
                "Project A uses custom protobuf wire format.",
            ),
        )
        .await
        .expect("store project A memory");

    // Session in Workspace B must NOT retrieve Workspace A's project memory.
    let agent_b = CallerContext::main_agent("ag_b", Some("ws_b".into()), Some("sess_b".into()));
    let mut req_b = RuntimeMemoryContextRequest::new("ag_b");
    req_b.workspace_id = Some("ws_b".into());
    req_b.session_id = Some("sess_b".into());
    req_b.query = Some("protobuf".into());

    let bundle_b = svc
        .retrieve_for_context(&agent_b, req_b)
        .await
        .expect("retrieve in ws_b");
    assert!(bundle_b.project_memories.is_empty());

    // Direct cross-workspace read or search from Agent B must be rejected (`403`).
    let cross_err = svc
        .get_memory(&agent_b, &mem_a.memory.id)
        .await
        .expect_err("cross-workspace read forbidden");
    assert!(matches!(cross_err, CraftoriaError::Forbidden { .. }));

    // Session without a workspace skips project memory lookup cleanly (`FR-B3`).
    let agent_no_ws = CallerContext::main_agent("ag_b", None, Some("sess_b".into()));
    let mut req_no_ws = RuntimeMemoryContextRequest::new("ag_b");
    req_no_ws.workspace_id = None;
    req_no_ws.session_id = Some("sess_b".into());
    let bundle_no_ws = svc
        .retrieve_for_context(&agent_no_ws, req_no_ws)
        .await
        .expect("no-workspace context skips project lookup");
    assert!(bundle_no_ws.project_memories.is_empty());

    // Deleting workspace A cascades project memories and removes FTS entries (`trg_workspaces_delete_project_memories`).
    storage
        .write_tx(|tx| {
            Box::pin(async move {
                sqlx::query("DELETE FROM workspaces WHERE id = 'ws_a'")
                    .execute(&mut **tx)
                    .await?;
                Ok(())
            })
        })
        .await
        .expect("delete workspace A");

    let mut post_delete_query = MemorySearchQuery::for_scope(MemoryScope::project("ws_a"));
    post_delete_query.q = Some("protobuf".into());
    let after_delete = svc
        .search_scoped(&owner, post_delete_query)
        .await
        .expect("search deleted workspace");
    assert!(after_delete.items.is_empty());

    storage.shutdown().await.expect("shutdown db");
}

#[tokio::test]
async fn ac_b4_001_session_memory_isolation_and_explicit_promotion() {
    let tmp = TempDb::new("ac_b4_001");
    let storage = SqliteStorage::connect(SqliteStorageConfig::for_file(&tmp.db_path))
        .await
        .expect("connect db");
    seed_workspace_and_session(&storage, "ws_1", "/tmp/ws_1", "ag_1", "sess_1").await;
    seed_workspace_and_session(&storage, "ws_1", "/tmp/ws_1", "ag_1", "sess_2").await;

    let svc = MemoryService::with_defaults(storage.clone());
    let agent_s1 = CallerContext::main_agent("ag_1", Some("ws_1".into()), Some("sess_1".into()));
    let agent_s2 = CallerContext::main_agent("ag_1", Some("ws_1".into()), Some("sess_2".into()));

    let mut note = CreateMemoryInput::new(
        MemoryScope::session("sess_1"),
        "Temporary hypothesis: deadlock happens in WAL checkpoint.",
    );
    note.source_session_id = Some("sess_1".into());
    let saved_s1 = svc
        .store_memory(&agent_s1, note)
        .await
        .expect("save session 1 memory");

    // Session 2 must NOT see Session 1's session memory.
    let mut req_s2 = RuntimeMemoryContextRequest::new("ag_1");
    req_s2.workspace_id = Some("ws_1".into());
    req_s2.session_id = Some("sess_2".into());
    req_s2.query = Some("deadlock".into());

    let bundle_s2 = svc
        .retrieve_for_context(&agent_s2, req_s2)
        .await
        .expect("retrieve in session 2");
    assert!(bundle_s2.session_memories.is_empty());
    assert!(bundle_s2.project_memories.is_empty()); // Session memory did NOT auto-promote to B3!

    // Direct attempt by Session 2 agent to read Session 1's memory is rejected.
    let s2_err = svc
        .get_memory(&agent_s2, &saved_s1.memory.id)
        .await
        .expect_err("cross-session read rejected");
    assert!(matches!(s2_err, CraftoriaError::Forbidden { .. }));

    // Explicit promotion moves the session finding into persistent Project Memory (`B3`).
    let promoted = svc
        .promote_session_memory(
            &agent_s1,
            PromoteSessionMemoryInput {
                session_memory_id: saved_s1.memory.id.clone(),
                target_scope: MemoryScope::project("ws_1"),
                edited_content: Some(
                    "Confirmed root cause: keep SQLite transactions under 10ms.".into(),
                ),
                additional_tags: vec!["sqlite".into()],
                secret_policy: Default::default(),
            },
        )
        .await
        .expect("promote session 1 memory to project");
    assert_eq!(promoted.memory.scope_type, MemoryScopeType::Project);
    assert_eq!(promoted.memory.source_session_id.as_deref(), Some("sess_1"));

    // Deleting Session 1 removes its temporary session memory, while preserving the promoted Project Memory (`ON DELETE SET NULL`).
    storage
        .write_tx(|tx| {
            Box::pin(async move {
                sqlx::query("DELETE FROM sessions WHERE id = 'sess_1'")
                    .execute(&mut **tx)
                    .await?;
                Ok(())
            })
        })
        .await
        .expect("delete session 1");

    let owner = CallerContext::owner("default", ["memories:read", "memories:write"]);
    let err_deleted_session_mem = svc
        .get_memory(&owner, &saved_s1.memory.id)
        .await
        .expect_err("session scratch deleted with session");
    assert_eq!(err_deleted_session_mem.error_code(), "MEMORY_NOT_FOUND");

    let persisted_promoted = svc
        .get_memory(&owner, &promoted.memory.id)
        .await
        .expect("promoted project memory preserved");
    assert_eq!(persisted_promoted.source_session_id, None);
    assert!(persisted_promoted.content.contains("Confirmed root cause"));

    storage.shutdown().await.expect("shutdown db");
}

#[tokio::test]
async fn validation_rejects_empty_oversized_bad_timestamp_and_missing_fk() {
    let tmp = TempDb::new("validation");
    let storage = SqliteStorage::connect(SqliteStorageConfig::for_file(&tmp.db_path))
        .await
        .expect("connect db");
    let svc = MemoryService::with_defaults(storage.clone());
    let owner = CallerContext::owner("default", ["memories:read", "memories:write"]);

    // Empty / whitespace content
    let empty_err = svc
        .store_memory(
            &owner,
            CreateMemoryInput::new(MemoryScope::user("default"), "   \n  "),
        )
        .await
        .expect_err("empty content rejected");
    assert_eq!(empty_err.error_code(), "EMPTY_MEMORY_CONTENT");

    // Oversized content > 32 KiB
    let huge = "a".repeat(33 * 1024);
    let big_err = svc
        .store_memory(
            &owner,
            CreateMemoryInput::new(MemoryScope::user("default"), huge),
        )
        .await
        .expect_err("oversized content rejected");
    assert_eq!(big_err.error_code(), "MEMORY_CONTENT_TOO_LARGE");

    // Bad expires_at timestamp
    let mut bad_ts = CreateMemoryInput::new(MemoryScope::user("default"), "Valid content");
    bad_ts.expires_at = Some("not-a-timestamp".into());
    let ts_err = svc
        .store_memory(&owner, bad_ts)
        .await
        .expect_err("invalid timestamp rejected");
    assert_eq!(ts_err.error_code(), "INVALID_TIMESTAMP");

    // Nonexistent source_session_id triggers FK protection mapped cleanly without raw SQL leak
    let mut bad_fk = CreateMemoryInput::new(MemoryScope::user("default"), "Valid content");
    bad_fk.source_session_id = Some("nonexistent_sess".into());
    let fk_err = svc
        .store_memory(&owner, bad_fk)
        .await
        .expect_err("missing FK rejected");
    assert_eq!(fk_err.error_code(), "INVALID_REFERENCE");

    storage.shutdown().await.expect("shutdown db");
}

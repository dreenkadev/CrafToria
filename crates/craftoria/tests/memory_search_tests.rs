use std::path::PathBuf;

use craftoria::core::new_uuid;
use craftoria::memory::{
    CreateMemoryInput, MemoryRuntimePort, MemoryScope, MemorySearchQuery, MemoryService,
    SearchMatchMode,
};
use craftoria::security::CallerContext;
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

#[tokio::test]
async fn ac_b5_001_scoped_fts5_search_ranking_tags_and_expiry() {
    let tmp = TempDb::new("ac_b5_001");
    let storage = SqliteStorage::connect(SqliteStorageConfig::for_file(&tmp.db_path))
        .await
        .expect("connect db");
    let svc = MemoryService::with_defaults(storage.clone());
    let owner = CallerContext::owner("default", ["memories:read", "memories:write"]);

    // Workspace A records with varying relevance to "sqlite"
    let mut m_high = CreateMemoryInput::new(
        MemoryScope::project("ws_a"),
        "SQLite WAL mode: SQLite single writer prevents SQLite busy errors.",
    );
    m_high.tags = vec!["Database".into(), "SQLite".into()];
    let high = svc.store_memory(&owner, m_high).await.expect("store high");

    let mut m_low = CreateMemoryInput::new(
        MemoryScope::project("ws_a"),
        "Use TypeScript strict mode and SQLite persistence.",
    );
    m_low.tags = vec!["frontend".into()];
    let low = svc.store_memory(&owner, m_low).await.expect("store low");

    // Expired memory in Workspace A must be excluded by default.
    let mut m_expired = CreateMemoryInput::new(
        MemoryScope::project("ws_a"),
        "Expired SQLite scratch note that should not appear.",
    );
    m_expired.expires_at = Some("2020-01-01T00:00:00.000Z".into());
    svc.store_memory(&owner, m_expired)
        .await
        .expect("store expired");

    // Workspace B record matching the exact same keyword must never appear in Workspace A search.
    svc.store_memory(
        &owner,
        CreateMemoryInput::new(
            MemoryScope::project("ws_b"),
            "SQLite secret project B convention.",
        ),
    )
    .await
    .expect("store ws_b");

    // Scoped search in Workspace A
    let mut q = MemorySearchQuery::for_scope(MemoryScope::project("ws_a"));
    q.q = Some("sqlite".into());
    let page = svc.search_scoped(&owner, q).await.expect("search ws_a");

    assert_eq!(page.items.len(), 2);
    assert_eq!(page.items[0].memory.id, high.memory.id);
    assert_eq!(page.items[1].memory.id, low.memory.id);
    assert!(page.items[0].relevance_score >= page.items[1].relevance_score);

    // Tag filtering narrows to matching tag
    let mut q_tag = MemorySearchQuery::for_scope(MemoryScope::project("ws_a"));
    q_tag.q = Some("sqlite".into());
    q_tag.tags = vec!["database".into()];
    let tag_page = svc
        .search_scoped(&owner, q_tag)
        .await
        .expect("search with tag filter");
    assert_eq!(tag_page.items.len(), 1);
    assert_eq!(tag_page.items[0].memory.id, high.memory.id);

    // Include expired explicitly when requested for curation
    let mut q_exp = MemorySearchQuery::for_scope(MemoryScope::project("ws_a"));
    q_exp.q = Some("sqlite".into());
    q_exp.include_expired = true;
    let exp_page = svc
        .search_scoped(&owner, q_exp)
        .await
        .expect("search including expired");
    assert_eq!(exp_page.items.len(), 3);

    storage.shutdown().await.expect("shutdown db");
}

#[tokio::test]
async fn fts5_sanitizes_adversarial_syntax_and_supports_natural_prompts() {
    let tmp = TempDb::new("fts_sanitize");
    let storage = SqliteStorage::connect(SqliteStorageConfig::for_file(&tmp.db_path))
        .await
        .expect("connect db");
    let svc = MemoryService::with_defaults(storage.clone());
    let owner = CallerContext::owner("default", ["memories:read", "memories:write"]);

    svc.store_memory(
        &owner,
        CreateMemoryInput::new(
            MemoryScope::user("default"),
            "Use cargo test --offline for unit verification.",
        ),
    )
    .await
    .expect("store memory");

    // Adversarial FTS5 operator/punctuation payloads must never cause SQLite syntax errors.
    for nasty in [
        r#"foo:bar OR (unclosed "quote" NEAR/5 * ^ ---"#,
        "'; DROP TABLE memories; --",
        "*** ??? !!!",
        "cargo-test --offline AND NOT (bad)",
    ] {
        let mut q = MemorySearchQuery::for_scope(MemoryScope::user("default"));
        q.q = Some(nasty.to_owned());
        let res = svc
            .search_scoped(&owner, q)
            .await
            .expect("sanitized search must not fail");
        let _ = res.items.len();
    }

    // Natural-language conversational prompt using AnyTermRanked finds relevant memory.
    let mut prompt_q = MemorySearchQuery::for_scope(MemoryScope::user("default"));
    prompt_q.q = Some("Please tell me how to run cargo verification in this repo".into());
    prompt_q.match_mode = SearchMatchMode::AnyTermRanked;
    let prompt_hits = svc
        .search_scoped(&owner, prompt_q)
        .await
        .expect("natural prompt search");
    assert_eq!(prompt_hits.items.len(), 1);

    storage.shutdown().await.expect("shutdown db");
}

#[tokio::test]
async fn cursor_pagination_covers_recent_and_ranked_without_duplicates_or_skips() {
    let tmp = TempDb::new("cursor_page");
    let storage = SqliteStorage::connect(SqliteStorageConfig::for_file(&tmp.db_path))
        .await
        .expect("connect db");
    let svc = MemoryService::with_defaults(storage.clone());
    let owner = CallerContext::owner("default", ["memories:read", "memories:write"]);

    for i in 0..13 {
        svc.store_memory(
            &owner,
            CreateMemoryInput::new(
                MemoryScope::user("default"),
                format!("Architecture guideline item #{i} for Craftoria backend."),
            ),
        )
        .await
        .expect("store item");
    }

    // 1. Recent listing pagination (`limit = 5` across 13 items -> 5, 5, 3)
    let mut collected_recent = Vec::new();
    let mut cursor = None;
    loop {
        let mut q = MemorySearchQuery::for_scope(MemoryScope::user("default"));
        q.limit = 5;
        q.cursor = cursor;
        let page = svc.search_scoped(&owner, q).await.expect("page recent");
        collected_recent.extend(page.items.into_iter().map(|h| h.memory.id));
        if page.next_cursor.is_none() {
            break;
        }
        cursor = page.next_cursor;
    }
    assert_eq!(collected_recent.len(), 13);
    collected_recent.sort();
    collected_recent.dedup();
    assert_eq!(collected_recent.len(), 13);

    // 2. Ranked FTS5 pagination (`limit = 4` across 13 items -> 4, 4, 4, 1)
    let mut collected_ranked = Vec::new();
    let mut cursor = None;
    loop {
        let mut q = MemorySearchQuery::for_scope(MemoryScope::user("default"));
        q.q = Some("craftoria guideline".into());
        q.limit = 4;
        q.cursor = cursor;
        let page = svc.search_scoped(&owner, q).await.expect("page ranked");
        collected_ranked.extend(page.items.into_iter().map(|h| h.memory.id));
        if page.next_cursor.is_none() {
            break;
        }
        cursor = page.next_cursor;
    }
    assert_eq!(collected_ranked.len(), 13);
    collected_ranked.sort();
    collected_ranked.dedup();
    assert_eq!(collected_ranked.len(), 13);

    // 3. Invalid cursor returns BadRequest INVALID_CURSOR
    let mut bad_q = MemorySearchQuery::for_scope(MemoryScope::user("default"));
    bad_q.cursor = Some("tampered_cursor".into());
    let err = svc
        .search_scoped(&owner, bad_q)
        .await
        .expect_err("invalid cursor rejected");
    assert_eq!(err.error_code(), "INVALID_CURSOR");

    storage.shutdown().await.expect("shutdown db");
}

use std::path::PathBuf;

use http::{Method, Request, StatusCode};
use tower::ServiceExt;

use craftoria::api::{ApiEnvelope, MemoryRouter, MemoryResponseDto};
use craftoria::core::new_uuid;
use craftoria::events::EventBus;
use craftoria::memory::{MemoryScopeType, MemoryService, MemoryServiceConfig};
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

fn build_req(
    method: Method,
    uri: &str,
    body: &str,
    caller: Option<CallerContext>,
    idempotency_key: Option<&str>,
) -> Request<String> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .header("x-request-id", "req_test_1");

    if let Some(key) = idempotency_key {
        builder = builder.header("idempotency-key", key);
    }

    let mut req = builder.body(body.to_owned()).expect("valid request");
    if let Some(c) = caller {
        req.extensions_mut().insert(c);
    }
    req
}

#[tokio::test]
async fn group_g_rest_contract_enforces_authn_authz_idempotency_and_events() {
    let tmp = TempDb::new("api_contract");
    let storage = SqliteStorage::connect(SqliteStorageConfig::for_file(&tmp.db_path))
        .await
        .expect("connect db");
    let bus = EventBus::new(64);
    let mut events_rx = bus.subscribe();

    let svc = MemoryService::new(
        storage.clone(),
        SecretRedactor::new(),
        bus,
        MemoryServiceConfig::default(),
    );
    let router = MemoryRouter::new(svc);

    let read_only_owner = CallerContext::owner("default", ["memories:read"]);
    let full_owner = CallerContext::owner("default", ["memories:read", "memories:write"]);

    // 1. Unauthenticated request -> 401
    let unauth = router
        .clone()
        .oneshot(build_req(
            Method::GET,
            "/api/v1/memories?scope_type=user&scope_id=default",
            "",
            None,
            None,
        ))
        .await
        .expect("router call");
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    // 2. Missing write scope -> 403
    let forbidden_write = router
        .clone()
        .oneshot(build_req(
            Method::POST,
            "/api/v1/memories",
            r#"{"scope_type":"user","scope_id":"default","content":"Test"}"#,
            Some(read_only_owner.clone()),
            None,
        ))
        .await
        .expect("router call");
    assert_eq!(forbidden_write.status(), StatusCode::FORBIDDEN);

    // 3. Missing scope params on GET -> 400
    let missing_scope = router
        .clone()
        .oneshot(build_req(
            Method::GET,
            "/api/v1/memories?q=sqlite",
            "",
            Some(read_only_owner.clone()),
            None,
        ))
        .await
        .expect("router call");
    assert_eq!(missing_scope.status(), StatusCode::BAD_REQUEST);

    // 4. POST /api/v1/memories -> 201 Created + memory.updated event
    let post_body =
        r#"{"scope_type":"project","scope_id":"ws_1","content":"Use SQLite WAL mode","tags":["db"]}"#;
    let created = router
        .clone()
        .oneshot(build_req(
            Method::POST,
            "/api/v1/memories",
            post_body,
            Some(full_owner.clone()),
            Some("idem_mem_1"),
        ))
        .await
        .expect("create call");
    assert_eq!(created.status(), StatusCode::CREATED);
    let created_json: ApiEnvelope<MemoryResponseDto> =
        serde_json::from_str(created.body()).expect("parse create envelope");
    assert_eq!(created_json.data.scope_type, MemoryScopeType::Project);
    assert_eq!(created_json.meta.request_id, "req_test_1");

    let evt = events_rx.recv().await.expect("receive memory.updated");
    assert_eq!(evt.event_type, "memory.updated");
    assert_eq!(evt.aggregate_id, "ws_1");
    assert_eq!(evt.payload["action"], "created");

    // 5. Idempotency-Key replay with identical payload returns same memory without duplicating
    let replay = router
        .clone()
        .oneshot(build_req(
            Method::POST,
            "/api/v1/memories",
            post_body,
            Some(full_owner.clone()),
            Some("idem_mem_1"),
        ))
        .await
        .expect("replay call");
    assert_eq!(replay.status(), StatusCode::OK);
    let replay_json: ApiEnvelope<MemoryResponseDto> =
        serde_json::from_str(replay.body()).expect("parse replay envelope");
    assert_eq!(replay_json.data.id, created_json.data.id);

    // Idempotency-Key reused with different payload -> 409 Conflict
    let conflict = router
        .clone()
        .oneshot(build_req(
            Method::POST,
            "/api/v1/memories",
            r#"{"scope_type":"project","scope_id":"ws_1","content":"Different payload"}"#,
            Some(full_owner.clone()),
            Some("idem_mem_1"),
        ))
        .await
        .expect("conflict call");
    assert_eq!(conflict.status(), StatusCode::CONFLICT);

    // 6. Session scope writes stay isolated internally (never published to global memory.updated stream)
    let sess_resp = router
        .clone()
        .oneshot(build_req(
            Method::POST,
            "/api/v1/memories",
            r#"{"scope_type":"session","scope_id":"sess_priv","content":"Internal session scratch"}"#,
            Some(full_owner.clone()),
            None,
        ))
        .await
        .expect("create session memory");
    assert_eq!(sess_resp.status(), StatusCode::CREATED);
    assert!(events_rx.try_recv().is_err());

    // 7. GET /api/v1/memories?scope_type=project&scope_id=ws_1&q=sqlite
    let list_resp = router
        .clone()
        .oneshot(build_req(
            Method::GET,
            "/api/v1/memories?scope_type=project&scope_id=ws_1&q=sqlite",
            "",
            Some(read_only_owner.clone()),
            None,
        ))
        .await
        .expect("list call");
    assert_eq!(list_resp.status(), StatusCode::OK);
    let list_json: ApiEnvelope<Vec<MemoryResponseDto>> =
        serde_json::from_str(list_resp.body()).expect("parse list envelope");
    assert_eq!(list_json.data.len(), 1);
    assert_eq!(list_json.data[0].content, "Use SQLite WAL mode");

    // 8. PATCH /api/v1/memories/{id}
    let patch_uri = format!("/api/v1/memories/{}", created_json.data.id);
    let patch_resp = router
        .clone()
        .oneshot(build_req(
            Method::PATCH,
            &patch_uri,
            r#"{"content":"Use SQLite WAL mode with single writer"}"#,
            Some(full_owner.clone()),
            None,
        ))
        .await
        .expect("patch call");
    assert_eq!(patch_resp.status(), StatusCode::OK);
    let evt_upd = events_rx.recv().await.expect("receive update event");
    assert_eq!(evt_upd.payload["action"], "updated");

    // 9. DELETE /api/v1/memories/{id} -> 204, second delete -> 404
    let del_resp = router
        .clone()
        .oneshot(build_req(
            Method::DELETE,
            &patch_uri,
            "",
            Some(full_owner.clone()),
            None,
        ))
        .await
        .expect("delete call");
    assert_eq!(del_resp.status(), StatusCode::NO_CONTENT);
    let evt_del = events_rx.recv().await.expect("receive delete event");
    assert_eq!(evt_del.payload["action"], "deleted");

    let del_again = router
        .clone()
        .oneshot(build_req(
            Method::DELETE,
            &patch_uri,
            "",
            Some(full_owner.clone()),
            None,
        ))
        .await
        .expect("second delete call");
    assert_eq!(del_again.status(), StatusCode::NOT_FOUND);

    // 10. Invalid UUID -> 400
    let bad_uuid = router
        .clone()
        .oneshot(build_req(
            Method::DELETE,
            "/api/v1/memories/not-a-uuid",
            "",
            Some(full_owner),
            None,
        ))
        .await
        .expect("bad uuid call");
    assert_eq!(bad_uuid.status(), StatusCode::BAD_REQUEST);

    storage.shutdown().await.expect("shutdown db");
}

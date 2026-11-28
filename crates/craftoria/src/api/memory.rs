use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::str::FromStr;
use std::task::{Context, Poll};

use http::{Method, Request, Response, StatusCode};
use serde::{Deserialize, Serialize};
use tower::Service;
use uuid::Uuid;

use crate::core::{CraftoriaError, ErrorDetail, new_uuid, now_utc_rfc3339};
use crate::memory::{
    CreateMemoryInput, MemoryRecord, MemoryRuntimePort, MemoryScope, MemoryScopeType,
    MemorySearchQuery, MemoryService, MemoryTrustLevel, SearchMatchMode, SecretHandlingPolicy,
    UpdateMemoryInput,
};
use crate::security::CallerContext;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MemoryMeta {
    pub request_id: String,
    pub timestamp: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ApiEnvelope<T> {
    pub data: T,
    pub meta: MemoryMeta,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ApiErrorEnvelope {
    pub error: ErrorDetail,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MemoryResponseDto {
    pub id: String,
    pub scope_type: MemoryScopeType,
    pub scope_id: String,
    pub content: String,
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<String>,
    pub trust_level: MemoryTrustLevel,
    pub created_at: String,
    pub updated_at: String,
}

impl From<MemoryRecord> for MemoryResponseDto {
    fn from(m: MemoryRecord) -> Self {
        Self {
            id: m.id,
            scope_type: m.scope_type,
            scope_id: m.scope_id,
            content: m.content,
            tags: m.tags,
            source_session_id: m.source_session_id,
            expires_at: m.expires_at,
            superseded_by: m.superseded_by,
            trust_level: m.trust_level,
            created_at: m.created_at,
            updated_at: m.updated_at,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateMemoryRequest {
    pub scope_type: MemoryScopeType,
    pub scope_id: String,
    pub content: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub source_session_id: Option<String>,
    pub expires_at: Option<String>,
    pub supersedes_memory_id: Option<String>,
    pub deduplicate: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateMemoryRequest {
    pub content: Option<String>,
    pub tags: Option<Vec<String>>,
    pub expires_at: Option<Option<String>>,
    pub superseded_by: Option<Option<String>>,
}

/// Group G HTTP REST adapter (`GET/POST /api/v1/memories`, `PATCH/DELETE /api/v1/memories/{id}`)
/// implementing `tower::Service` for gateway composition (`CRAFTORIA-API-CONTRACT.md` Section 8.G).
#[derive(Debug, Clone)]
pub struct MemoryRouter {
    service: MemoryService,
}

impl MemoryRouter {
    pub fn new(service: MemoryService) -> Self {
        Self { service }
    }

    pub async fn handle_request(&self, req: Request<String>) -> Response<String> {
        let request_id = header_value(&req, "x-request-id").unwrap_or_else(new_uuid);
        let correlation_id =
            header_value(&req, "x-correlation-id").unwrap_or_else(|| request_id.clone());

        let result = self.dispatch(req, &request_id, &correlation_id).await;

        match result {
            Ok(resp) => resp,
            Err(err) => error_response(&err, &request_id),
        }
    }

    async fn dispatch(
        &self,
        req: Request<String>,
        request_id: &str,
        correlation_id: &str,
    ) -> Result<Response<String>, CraftoriaError> {
        let caller = req
            .extensions()
            .get::<CallerContext>()
            .cloned()
            .ok_or_else(|| {
                CraftoriaError::Unauthorized(
                    "Authentication is required to access memory endpoints.".to_owned(),
                )
            })?
            .with_correlation_id(correlation_id.to_owned())
            .with_request_id(request_id.to_owned());

        let method = req.method().clone();
        let path = req.uri().path().trim_end_matches('/').to_owned();
        let query_raw = req.uri().query().unwrap_or("").to_owned();

        match (method, path.as_str()) {
            (Method::GET, "/api/v1/memories") => {
                self.handle_list(&caller, &query_raw, request_id).await
            }
            (Method::POST, "/api/v1/memories") => {
                let idempotency_key = header_value(&req, "idempotency-key");
                self.handle_create(&caller, req.body(), idempotency_key.as_deref(), request_id)
                    .await
            }
            (Method::PATCH, path) if path.starts_with("/api/v1/memories/") => {
                let id = &path["/api/v1/memories/".len()..];
                validate_memory_id(id)?;
                self.handle_patch(&caller, id, req.body(), request_id).await
            }
            (Method::DELETE, path) if path.starts_with("/api/v1/memories/") => {
                let id = &path["/api/v1/memories/".len()..];
                validate_memory_id(id)?;
                self.handle_delete(&caller, id).await
            }
            _ => Err(CraftoriaError::NotFound {
                code: "ROUTE_NOT_FOUND",
                message: "Requested memory endpoint does not exist.".to_owned(),
            }),
        }
    }

    async fn handle_list(
        &self,
        caller: &CallerContext,
        query_raw: &str,
        request_id: &str,
    ) -> Result<Response<String>, CraftoriaError> {
        let params = parse_query_params(query_raw)?;

        let scope_type_raw =
            params
                .first("scope_type")
                .ok_or_else(|| CraftoriaError::BadRequest {
                    code: "MISSING_SCOPE_TYPE",
                    message: "Query parameter 'scope_type' is required for memory isolation."
                        .to_owned(),
                })?;
        let scope_type = MemoryScopeType::from_str(scope_type_raw)?;

        let scope_id = params
            .first("scope_id")
            .ok_or_else(|| CraftoriaError::BadRequest {
                code: "MISSING_SCOPE_ID",
                message: "Query parameter 'scope_id' is required for memory isolation.".to_owned(),
            })?;

        let limit = match params.first("limit") {
            Some(raw) => raw
                .parse::<usize>()
                .map_err(|_| CraftoriaError::BadRequest {
                    code: "INVALID_LIMIT",
                    message: "Query parameter 'limit' must be a positive integer.".to_owned(),
                })?,
            None => 50,
        };
        if limit == 0 || limit > 100 {
            return Err(CraftoriaError::BadRequest {
                code: "INVALID_LIMIT",
                message: "Query parameter 'limit' must be between 1 and 100.".to_owned(),
            });
        }

        let include_expired = parse_bool_param(params.first("include_expired"), "include_expired")?;
        let include_superseded =
            parse_bool_param(params.first("include_superseded"), "include_superseded")?;

        let tags = params
            .all("tags")
            .iter()
            .flat_map(|v| v.split(','))
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>();

        let search_query = MemorySearchQuery {
            scope: MemoryScope::new(scope_type, scope_id.to_owned()),
            q: params.first("q").map(str::to_owned),
            tags,
            match_mode: SearchMatchMode::AllTerms,
            include_expired,
            include_superseded,
            include_untrusted: false,
            cursor: params.first("cursor").map(str::to_owned),
            limit,
        };

        let page = self.service.search_scoped(caller, search_query).await?;
        let data: Vec<MemoryResponseDto> = page
            .items
            .into_iter()
            .map(|hit| MemoryResponseDto::from(hit.memory))
            .collect();

        json_response(
            StatusCode::OK,
            &ApiEnvelope {
                data,
                meta: MemoryMeta {
                    request_id: request_id.to_owned(),
                    timestamp: now_utc_rfc3339(),
                    next_cursor: page.next_cursor,
                },
            },
        )
    }

    async fn handle_create(
        &self,
        caller: &CallerContext,
        body: &str,
        idempotency_key: Option<&str>,
        request_id: &str,
    ) -> Result<Response<String>, CraftoriaError> {
        let payload: CreateMemoryRequest =
            serde_json::from_str(body).map_err(|e| CraftoriaError::BadRequest {
                code: "INVALID_JSON",
                message: format!("Malformed JSON request body: {e}"),
            })?;

        let mut input = CreateMemoryInput::new(
            MemoryScope::new(payload.scope_type, payload.scope_id),
            payload.content,
        );
        input.tags = payload.tags;
        input.source_session_id = payload.source_session_id;
        input.expires_at = payload.expires_at;
        input.supersedes_memory_id = payload.supersedes_memory_id;
        input.trust_level = MemoryTrustLevel::UserCurated;
        input.secret_policy = SecretHandlingPolicy::Redact;
        if let Some(dedup) = payload.deduplicate {
            input.deduplicate = dedup;
        }

        let outcome = self
            .service
            .create_memory_with_idempotency(caller, input, idempotency_key)
            .await?;

        let status = if outcome.created {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        };

        json_response(
            status,
            &ApiEnvelope {
                data: MemoryResponseDto::from(outcome.memory),
                meta: MemoryMeta {
                    request_id: request_id.to_owned(),
                    timestamp: now_utc_rfc3339(),
                    next_cursor: None,
                },
            },
        )
    }

    async fn handle_patch(
        &self,
        caller: &CallerContext,
        id: &str,
        body: &str,
        request_id: &str,
    ) -> Result<Response<String>, CraftoriaError> {
        let payload: UpdateMemoryRequest =
            serde_json::from_str(body).map_err(|e| CraftoriaError::BadRequest {
                code: "INVALID_JSON",
                message: format!("Malformed JSON request body: {e}"),
            })?;

        let updated = self
            .service
            .update_memory(
                caller,
                id,
                UpdateMemoryInput {
                    content: payload.content,
                    tags: payload.tags,
                    expires_at: payload.expires_at,
                    superseded_by: payload.superseded_by,
                    secret_policy: SecretHandlingPolicy::Redact,
                },
            )
            .await?;

        json_response(
            StatusCode::OK,
            &ApiEnvelope {
                data: MemoryResponseDto::from(updated),
                meta: MemoryMeta {
                    request_id: request_id.to_owned(),
                    timestamp: now_utc_rfc3339(),
                    next_cursor: None,
                },
            },
        )
    }

    async fn handle_delete(
        &self,
        caller: &CallerContext,
        id: &str,
    ) -> Result<Response<String>, CraftoriaError> {
        self.service.delete_memory(caller, id).await?;
        Response::builder()
            .status(StatusCode::NO_CONTENT)
            .body(String::new())
            .map_err(|e| CraftoriaError::Internal(format!("response build error: {e}")))
    }
}

impl Service<Request<String>> for MemoryRouter {
    type Response = Response<String>;
    type Error = std::convert::Infallible;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Self::Error>> + Send>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, req: Request<String>) -> Self::Future {
        let router = self.clone();
        Box::pin(async move { Ok(router.handle_request(req).await) })
    }
}

fn validate_memory_id(id: &str) -> Result<(), CraftoriaError> {
    if id.contains('/') || Uuid::parse_str(id).is_err() {
        return Err(CraftoriaError::BadRequest {
            code: "INVALID_MEMORY_ID",
            message: "Memory id must be a valid UUID.".to_owned(),
        });
    }
    Ok(())
}

fn header_value(req: &Request<String>, name: &str) -> Option<String> {
    req.headers()
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

fn json_response<T: Serialize>(
    status: StatusCode,
    payload: &T,
) -> Result<Response<String>, CraftoriaError> {
    let body = serde_json::to_string(payload)
        .map_err(|e| CraftoriaError::Internal(format!("JSON serialization failed: {e}")))?;
    Response::builder()
        .status(status)
        .header("content-type", "application/json")
        .body(body)
        .map_err(|e| CraftoriaError::Internal(format!("response build failed: {e}")))
}

fn error_response(err: &CraftoriaError, request_id: &str) -> Response<String> {
    if matches!(
        err,
        CraftoriaError::Storage(_) | CraftoriaError::Internal(_)
    ) {
        tracing::error!(request_id = %request_id, error = %err, "internal error on memory API");
    }
    let envelope = ApiErrorEnvelope {
        error: err.to_error_detail(request_id),
    };
    let body = serde_json::to_string(&envelope).unwrap_or_else(|_| {
        r#"{"error":{"code":"INTERNAL_ERROR","message":"Internal error","retryable":false,"details":{},"request_id":""}}"#
            .to_owned()
    });
    Response::builder()
        .status(err.http_status())
        .header("content-type", "application/json")
        .body(body)
        .expect("valid error HTTP response")
}

struct QueryParams {
    map: BTreeMap<String, Vec<String>>,
}

impl QueryParams {
    fn first(&self, key: &str) -> Option<&str> {
        self.map
            .get(key)
            .and_then(|v| v.first())
            .map(String::as_str)
    }

    fn all(&self, key: &str) -> &[String] {
        self.map.get(key).map(Vec::as_slice).unwrap_or(&[])
    }
}

const ALLOWED_LIST_QUERY_KEYS: &[&str] = &[
    "scope_type",
    "scope_id",
    "q",
    "tags",
    "cursor",
    "limit",
    "include_expired",
    "include_superseded",
];

fn parse_query_params(raw: &str) -> Result<QueryParams, CraftoriaError> {
    let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    if raw.is_empty() {
        return Ok(QueryParams { map });
    }

    for pair in raw.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k_raw, v_raw) = pair.split_once('=').unwrap_or((pair, ""));
        let key = percent_decode(k_raw)?;
        if !ALLOWED_LIST_QUERY_KEYS.contains(&key.as_str()) {
            return Err(CraftoriaError::BadRequest {
                code: "UNKNOWN_QUERY_PARAM",
                message: format!("Unsupported query parameter '{key}'."),
            });
        }
        let val = percent_decode(v_raw)?;
        map.entry(key).or_default().push(val);
    }

    Ok(QueryParams { map })
}

fn parse_bool_param(val: Option<&str>, name: &str) -> Result<bool, CraftoriaError> {
    match val {
        None => Ok(false),
        Some("true") | Some("1") => Ok(true),
        Some("false") | Some("0") => Ok(false),
        Some(other) => Err(CraftoriaError::BadRequest {
            code: "INVALID_QUERY_PARAM",
            message: format!("Query parameter '{name}' has invalid boolean value '{other}'."),
        }),
    }
}

fn percent_decode(input: &str) -> Result<String, CraftoriaError> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' => {
                if i + 2 >= bytes.len() {
                    return Err(CraftoriaError::BadRequest {
                        code: "INVALID_QUERY_ENCODING",
                        message: "Malformed percent-encoding in query string.".to_owned(),
                    });
                }
                let hi = from_hex(bytes[i + 1])?;
                let lo = from_hex(bytes[i + 2])?;
                out.push((hi << 4) | lo);
                i += 3;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| CraftoriaError::BadRequest {
        code: "INVALID_QUERY_ENCODING",
        message: "Query string contains non-UTF-8 sequences.".to_owned(),
    })
}

fn from_hex(b: u8) -> Result<u8, CraftoriaError> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(CraftoriaError::BadRequest {
            code: "INVALID_QUERY_ENCODING",
            message: "Malformed hex escape in query string.".to_owned(),
        }),
    }
}

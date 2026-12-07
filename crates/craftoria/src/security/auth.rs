use std::sync::OnceLock;

use argon2::password_hash::SaltString;
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use rand::RngCore;
use rand::rngs::OsRng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::Row;
use tokio::sync::broadcast;

use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::{new_id, now_utc_iso, parse_utc_timestamp};
use crate::core::types::SourceDomain;
use crate::events::{EventBus, EventEnvelope};
use crate::security::audit::{AuditEntry, AuditLogger};
use crate::storage::{Database, insert_outbox_event};

const VALID_DEVICE_TYPES: &[&str] = &["browser", "cli", "mobile", "api_client"];

/// Immediate session/device revocation signal consumed by `H4` WebSockets (`AC-H10-001`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthRevocationEvent {
    Device(String),
    Session(String),
}

/// Authenticated caller identity (`I8`/`I9`).
#[derive(Debug, Clone)]
pub struct AuthPrincipal {
    pub user_id: String,
    pub device_id: Option<String>,
    pub auth_session_id: Option<String>,
    pub scopes: Vec<String>,
}

impl AuthPrincipal {
    pub fn has_scope(&self, required: &str) -> bool {
        self.scopes.iter().any(|s| s == "*" || s == required)
    }

    /// Enforce non-escalation (`I9`): callers cannot issue credentials with scopes they do not hold.
    pub fn allows_requested_scopes(&self, requested: &[String]) -> bool {
        if self.has_scope("*") {
            return true;
        }
        let mut any = false;
        for req in requested {
            let trimmed = req.trim();
            if trimmed.is_empty() {
                continue;
            }
            any = true;
            if trimmed == "*" || !self.has_scope(trimmed) {
                return false;
            }
        }
        any
    }
}

/// Non-secret device view returned by `GET /api/v1/devices` (`H10`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceRecord {
    pub id: String,
    pub user_id: String,
    pub name: String,
    pub device_type: String,
    pub scopes: Vec<String>,
    pub user_agent: Option<String>,
    pub last_seen_at: Option<String>,
    pub revoked_at: Option<String>,
    pub created_at: String,
}

/// Issued credential returned once at login / pairing (`H10`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IssuedDeviceSession {
    pub token: String,
    pub token_type: String,
    pub expires_at: String,
    pub device: DeviceRecord,
    pub auth_session_id: String,
}

/// Short-lived pairing code metadata (`H10`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairingCodeIssued {
    pub id: String,
    pub code: String,
    pub device_name: String,
    pub device_type: String,
    pub scopes: Vec<String>,
    pub expires_at: String,
}

#[derive(Debug, Clone)]
pub struct IssueDeviceInput<'a> {
    pub user_id: &'a str,
    pub device_name: &'a str,
    pub device_type: &'a str,
    pub scopes: Vec<String>,
    pub user_agent: Option<&'a str>,
    pub ttl_hours: i64,
}

#[derive(Debug, Clone)]
pub struct LoginInput<'a> {
    pub username: &'a str,
    pub password: &'a str,
    pub device_name: &'a str,
    pub device_type: &'a str,
    pub user_agent: Option<&'a str>,
    pub ttl_hours: i64,
    pub correlation_id: &'a str,
}

/// Authentication and token verification service (`I8`, `H10`).
#[derive(Clone)]
pub struct AuthService {
    db: Database,
    audit: AuditLogger,
    events: Option<EventBus>,
    rate_limiter: Option<crate::api::rate_limit::GatewayRateLimiter>,
    revocations_tx: broadcast::Sender<AuthRevocationEvent>,
}

impl AuthService {
    pub fn new(db: Database, audit: AuditLogger) -> Self {
        let (revocations_tx, _) = broadcast::channel(256);
        Self {
            db,
            audit,
            events: None,
            rate_limiter: None,
            revocations_tx,
        }
    }

    pub fn with_events(mut self, events: EventBus) -> Self {
        self.events = Some(events);
        self
    }

    pub fn with_rate_limiter(
        mut self,
        rate_limiter: crate::api::rate_limit::GatewayRateLimiter,
    ) -> Self {
        self.rate_limiter = Some(rate_limiter);
        self
    }

    pub fn subscribe_revocations(&self) -> broadcast::Receiver<AuthRevocationEvent> {
        self.revocations_tx.subscribe()
    }

    pub fn hash_password(password: &str) -> Result<String> {
        let salt = SaltString::generate(&mut OsRng);
        Argon2::default()
            .hash_password(password.as_bytes(), &salt)
            .map(|h| h.to_string())
            .map_err(|e| CraftoriaError::Internal(format!("password hashing failed: {e}")))
    }

    pub fn verify_password(password: &str, hash: &str) -> bool {
        let Ok(parsed) = PasswordHash::new(hash) else {
            return false;
        };
        Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok()
    }

    pub fn generate_token() -> String {
        let mut bytes = [0u8; 32];
        OsRng.fill_bytes(&mut bytes);
        format!("crft_{}", hex::encode(bytes))
    }

    pub fn generate_pairing_code() -> String {
        let mut bytes = [0u8; 16];
        OsRng.fill_bytes(&mut bytes);
        format!("cpair_{}", hex::encode(bytes))
    }

    pub fn hash_token(token: &str) -> String {
        let mut hasher = Sha256::new();
        hasher.update(token.as_bytes());
        hex::encode(hasher.finalize())
    }

    pub async fn owner_initialized(&self) -> Result<bool> {
        let cnt: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE is_active = 1")
            .fetch_one(self.db.read_pool())
            .await?;
        Ok(cnt > 0)
    }

    /// Ensure default owner exists for local setups/CLI bootstrap/tests.
    pub async fn ensure_owner_user(&self, username: &str, password: &str) -> Result<String> {
        let uname = username.trim();
        if uname.is_empty() {
            return Err(CraftoriaError::validation(
                "INVALID_USERNAME",
                "username cannot be empty",
            ));
        }
        if let Some((id,)) =
            sqlx::query_as::<_, (String,)>("SELECT id FROM users WHERE username = ?")
                .bind(uname)
                .fetch_optional(self.db.read_pool())
                .await?
        {
            return Ok(id);
        }

        let user_id = format!("usr_{}", new_id());
        let password_hash = Self::hash_password(password)?;
        let now = now_utc_iso();

        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            "INSERT INTO users (id, username, password_hash, is_active, created_at, updated_at) VALUES (?, ?, ?, 1, ?, ?)",
        )
        .bind(&user_id)
        .bind(uname)
        .bind(&password_hash)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;

        Ok(user_id)
    }

    /// Authenticate username + Argon2id password and issue a per-device token (`Group U`, `I8`, `H10`).
    pub async fn login_with_password(&self, input: LoginInput<'_>) -> Result<IssuedDeviceSession> {
        let uname = input.username.trim();
        let dev_name = sanitize_device_name(input.device_name, "Web Browser")?;
        validate_device_type(input.device_type)?;

        if uname.is_empty() || input.password.is_empty() {
            let _ = self
                .audit
                .record(AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: None,
                    action: "auth.login_failed".to_string(),
                    target_resource: "auth:login".to_string(),
                    outcome: "deny".to_string(),
                    metadata: serde_json::json!({ "reason": "missing_credentials" }),
                    correlation_id: Some(input.correlation_id.to_string()),
                })
                .await;
            return Err(CraftoriaError::Unauthorized("INVALID_CREDENTIALS".into()));
        }

        let row = sqlx::query("SELECT id, password_hash, is_active FROM users WHERE username = ?")
            .bind(uname)
            .fetch_optional(self.db.read_pool())
            .await?;

        let (user_id, pass_hash, is_active) = match row {
            Some(r) => (
                r.get::<String, _>("id"),
                r.get::<String, _>("password_hash"),
                r.get::<i64, _>("is_active") == 1,
            ),
            None => {
                // Verify against static dummy Argon2 hash to reduce timing oracle.
                let _ = Self::verify_password(input.password, dummy_argon2_hash());
                let _ = self
                    .audit
                    .record(AuditEntry {
                        actor_type: "user".to_string(),
                        actor_id: None,
                        action: "auth.login_failed".to_string(),
                        target_resource: "auth:login".to_string(),
                        outcome: "deny".to_string(),
                        metadata: serde_json::json!({ "reason": "invalid_credentials" }),
                        correlation_id: Some(input.correlation_id.to_string()),
                    })
                    .await;
                return Err(CraftoriaError::Unauthorized("INVALID_CREDENTIALS".into()));
            }
        };

        if !is_active || !Self::verify_password(input.password, &pass_hash) {
            let _ = self
                .audit
                .record(AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(user_id),
                    action: "auth.login_failed".to_string(),
                    target_resource: "auth:login".to_string(),
                    outcome: "deny".to_string(),
                    metadata: serde_json::json!({ "reason": "invalid_credentials" }),
                    correlation_id: Some(input.correlation_id.to_string()),
                })
                .await;
            return Err(CraftoriaError::Unauthorized("INVALID_CREDENTIALS".into()));
        }

        let issued = self
            .issue_scoped_device_session(
                IssueDeviceInput {
                    user_id: &user_id,
                    device_name: &dev_name,
                    device_type: input.device_type,
                    scopes: vec!["*".to_string()],
                    user_agent: input.user_agent,
                    ttl_hours: input.ttl_hours,
                },
                Some(input.correlation_id),
                "auth.login_succeeded",
            )
            .await?;

        Ok(issued)
    }

    /// Issue a full-scope persistent device + session token (`auth_sessions` + `devices`).
    pub async fn issue_device_session(
        &self,
        user_id: &str,
        device_name: &str,
        device_type: &str,
        ttl_hours: i64,
    ) -> Result<(String, String, String)> {
        let dev_name = sanitize_device_name(device_name, "client-device")?;
        validate_device_type(device_type)?;
        let issued = self
            .issue_scoped_device_session(
                IssueDeviceInput {
                    user_id,
                    device_name: &dev_name,
                    device_type,
                    scopes: vec!["*".to_string()],
                    user_agent: None,
                    ttl_hours,
                },
                None,
                "device.paired",
            )
            .await?;
        Ok((issued.token, issued.device.id, issued.auth_session_id))
    }

    /// Issue a scoped persistent device + session token storing only SHA-256 hashes (`H10`).
    pub async fn issue_scoped_device_session(
        &self,
        input: IssueDeviceInput<'_>,
        correlation_id: Option<&str>,
        audit_action: &str,
    ) -> Result<IssuedDeviceSession> {
        let dev_name = sanitize_device_name(input.device_name, "client-device")?;
        validate_device_type(input.device_type)?;
        let clean_scopes = normalize_scopes(input.scopes)?;

        let raw_token = Self::generate_token();
        let token_hash = Self::hash_token(&raw_token);
        let device_token_hash = Self::hash_token(&Self::generate_token());
        let device_id = format!("dev_{}", new_id());
        let session_id = format!("ases_{}", new_id());
        let now = now_utc_iso();
        let expires_at = (chrono::Utc::now() + chrono::Duration::hours(input.ttl_hours.max(1)))
            .format("%Y-%m-%dT%H:%M:%S%.3fZ")
            .to_string();
        let scopes_json = serde_json::to_string(&clean_scopes)
            .map_err(|e| CraftoriaError::Internal(format!("serialize device scopes: {e}")))?;
        let user_agent = input
            .user_agent
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(256).collect::<String>());

        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            r#"
            INSERT INTO devices (id, user_id, name, device_type, token_hash, scopes_json, user_agent, last_seen_at, created_at)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&device_id)
        .bind(input.user_id)
        .bind(&dev_name)
        .bind(input.device_type)
        .bind(&device_token_hash)
        .bind(&scopes_json)
        .bind(&user_agent)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            r#"
            INSERT INTO auth_sessions (id, user_id, device_id, token_hash, scopes_json, expires_at, last_used_at, created_at)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&session_id)
        .bind(input.user_id)
        .bind(&device_id)
        .bind(&token_hash)
        .bind(&scopes_json)
        .bind(&expires_at)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        self.audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(input.user_id.to_string()),
                    action: audit_action.to_string(),
                    target_resource: format!("device:{device_id}"),
                    outcome: "allow".to_string(),
                    metadata: serde_json::json!({
                        "device_id": device_id,
                        "device_type": input.device_type,
                        "scopes": clean_scopes,
                    }),
                    correlation_id: correlation_id.map(str::to_string),
                },
            )
            .await?;

        tx.commit().await?;

        Ok(IssuedDeviceSession {
            token: raw_token,
            token_type: "Bearer".to_string(),
            expires_at,
            auth_session_id: session_id,
            device: DeviceRecord {
                id: device_id,
                user_id: input.user_id.to_string(),
                name: dev_name,
                device_type: input.device_type.to_string(),
                scopes: clean_scopes,
                user_agent,
                last_seen_at: Some(now.clone()),
                revoked_at: None,
                created_at: now,
            },
        })
    }

    /// Generate a short-lived single-use device pairing code (`H10`).
    pub async fn create_pairing_code(
        &self,
        user_id: &str,
        device_name: &str,
        device_type: &str,
        scopes: Vec<String>,
        ttl_secs: u64,
        correlation_id: &str,
    ) -> Result<PairingCodeIssued> {
        let dev_name = sanitize_device_name(device_name, "Paired Device")?;
        validate_device_type(device_type)?;
        let clean_scopes = normalize_scopes(scopes)?;
        let code = Self::generate_pairing_code();
        let code_hash = Self::hash_token(&code);
        let id = format!("pair_{}", new_id());
        let now = now_utc_iso();
        let expires_at = (chrono::Utc::now() + chrono::Duration::seconds(ttl_secs.max(30) as i64))
            .format("%Y-%m-%dT%H:%M:%S%.3fZ")
            .to_string();
        let scopes_json = serde_json::to_string(&clean_scopes)
            .map_err(|e| CraftoriaError::Internal(format!("serialize pairing scopes: {e}")))?;

        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            r#"
            INSERT INTO device_pairing_codes (id, user_id, device_name, device_type, scopes_json, code_hash, expires_at, created_at)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&id)
        .bind(user_id)
        .bind(&dev_name)
        .bind(device_type)
        .bind(&scopes_json)
        .bind(&code_hash)
        .bind(&expires_at)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        self.audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(user_id.to_string()),
                    action: "device.pairing_code_created".to_string(),
                    target_resource: format!("pairing_code:{id}"),
                    outcome: "allow".to_string(),
                    metadata: serde_json::json!({
                        "device_type": device_type,
                        "scopes": clean_scopes,
                        "expires_at": expires_at,
                    }),
                    correlation_id: Some(correlation_id.to_string()),
                },
            )
            .await?;
        tx.commit().await?;

        Ok(PairingCodeIssued {
            id,
            code,
            device_name: dev_name,
            device_type: device_type.to_string(),
            scopes: clean_scopes,
            expires_at,
        })
    }

    /// Atomically redeem a single-use pairing code and issue a unique device token (`H10`).
    pub async fn redeem_pairing_code(
        &self,
        raw_code: &str,
        override_name: Option<&str>,
        override_type: Option<&str>,
        user_agent: Option<&str>,
        session_ttl_hours: i64,
        correlation_id: &str,
    ) -> Result<IssuedDeviceSession> {
        let code_trimmed = raw_code.trim();
        if code_trimmed.is_empty() {
            return Err(CraftoriaError::Unauthorized("INVALID_PAIRING_CODE".into()));
        }
        let code_hash = Self::hash_token(code_trimmed);
        let now = now_utc_iso();

        let mut tx = self.db.begin_write().await?;
        let row = sqlx::query(
            r#"
            SELECT id, user_id, device_name, device_type, scopes_json, expires_at, used_at
            FROM device_pairing_codes
            WHERE code_hash = ?
            "#,
        )
        .bind(&code_hash)
        .fetch_optional(&mut *tx)
        .await?;

        let Some(r) = row else {
            tx.rollback().await?;
            let _ = self
                .audit
                .record(AuditEntry {
                    actor_type: "device".to_string(),
                    actor_id: None,
                    action: "device.pairing_failed".to_string(),
                    target_resource: "devices:pair".to_string(),
                    outcome: "deny".to_string(),
                    metadata: serde_json::json!({ "reason": "unknown_code" }),
                    correlation_id: Some(correlation_id.to_string()),
                })
                .await;
            return Err(CraftoriaError::Unauthorized("INVALID_PAIRING_CODE".into()));
        };

        let pair_id: String = r.get("id");
        let user_id: String = r.get("user_id");
        let default_name: String = r.get("device_name");
        let default_type: String = r.get("device_type");
        let scopes_json: String = r.get("scopes_json");
        let expires_at: String = r.get("expires_at");
        let used_at: Option<String> = r.get("used_at");

        if used_at.is_some() || expires_at <= now {
            tx.rollback().await?;
            let _ = self
                .audit
                .record(AuditEntry {
                    actor_type: "device".to_string(),
                    actor_id: Some(user_id),
                    action: "device.pairing_failed".to_string(),
                    target_resource: format!("pairing_code:{pair_id}"),
                    outcome: "deny".to_string(),
                    metadata: serde_json::json!({ "reason": "expired_or_reused" }),
                    correlation_id: Some(correlation_id.to_string()),
                })
                .await;
            return Err(CraftoriaError::Unauthorized("INVALID_PAIRING_CODE".into()));
        }

        let updated = sqlx::query(
            "UPDATE device_pairing_codes SET used_at = ? WHERE id = ? AND used_at IS NULL",
        )
        .bind(&now)
        .bind(&pair_id)
        .execute(&mut *tx)
        .await?;
        if updated.rows_affected() != 1 {
            tx.rollback().await?;
            return Err(CraftoriaError::Unauthorized("INVALID_PAIRING_CODE".into()));
        }

        let dev_name = match override_name {
            Some(n) if !n.trim().is_empty() => sanitize_device_name(n, &default_name)?,
            _ => default_name,
        };
        let dev_type = override_type
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(default_type.as_str())
            .to_string();
        validate_device_type(&dev_type)?;
        let scopes = parse_scopes_fail_closed(&scopes_json);

        let raw_token = Self::generate_token();
        let token_hash = Self::hash_token(&raw_token);
        let device_token_hash = Self::hash_token(&Self::generate_token());
        let device_id = format!("dev_{}", new_id());
        let session_id = format!("ases_{}", new_id());
        let sess_expires_at = (chrono::Utc::now()
            + chrono::Duration::hours(session_ttl_hours.max(1)))
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string();
        let ua_clean = user_agent
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(256).collect::<String>());

        sqlx::query(
            r#"
            INSERT INTO devices (id, user_id, name, device_type, token_hash, scopes_json, user_agent, last_seen_at, created_at)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&device_id)
        .bind(&user_id)
        .bind(&dev_name)
        .bind(&dev_type)
        .bind(&device_token_hash)
        .bind(&scopes_json)
        .bind(&ua_clean)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            r#"
            INSERT INTO auth_sessions (id, user_id, device_id, token_hash, scopes_json, expires_at, last_used_at, created_at)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&session_id)
        .bind(&user_id)
        .bind(&device_id)
        .bind(&token_hash)
        .bind(&scopes_json)
        .bind(&sess_expires_at)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        self.audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "device".to_string(),
                    actor_id: Some(device_id.clone()),
                    action: "device.paired_via_code".to_string(),
                    target_resource: format!("device:{device_id}"),
                    outcome: "allow".to_string(),
                    metadata: serde_json::json!({
                        "pairing_id": pair_id,
                        "device_type": dev_type,
                        "scopes": scopes,
                    }),
                    correlation_id: Some(correlation_id.to_string()),
                },
            )
            .await?;

        tx.commit().await?;

        Ok(IssuedDeviceSession {
            token: raw_token,
            token_type: "Bearer".to_string(),
            expires_at: sess_expires_at,
            auth_session_id: session_id,
            device: DeviceRecord {
                id: device_id,
                user_id,
                name: dev_name,
                device_type: dev_type,
                scopes,
                user_agent: ua_clean,
                last_seen_at: Some(now.clone()),
                revoked_at: None,
                created_at: now,
            },
        })
    }

    pub async fn list_devices(
        &self,
        user_id: &str,
        include_revoked: bool,
    ) -> Result<Vec<DeviceRecord>> {
        let rows = if include_revoked {
            sqlx::query(
                r#"
                SELECT id, user_id, name, device_type, scopes_json, user_agent, last_seen_at, revoked_at, created_at
                FROM devices
                WHERE user_id = ?
                ORDER BY created_at DESC
                "#,
            )
            .bind(user_id)
            .fetch_all(self.db.read_pool())
            .await?
        } else {
            sqlx::query(
                r#"
                SELECT id, user_id, name, device_type, scopes_json, user_agent, last_seen_at, revoked_at, created_at
                FROM devices
                WHERE user_id = ? AND revoked_at IS NULL
                ORDER BY created_at DESC
                "#,
            )
            .bind(user_id)
            .fetch_all(self.db.read_pool())
            .await?
        };

        Ok(rows.into_iter().map(row_to_device).collect())
    }

    pub async fn get_device(&self, user_id: &str, device_id: &str) -> Result<Option<DeviceRecord>> {
        let row = sqlx::query(
            r#"
            SELECT id, user_id, name, device_type, scopes_json, user_agent, last_seen_at, revoked_at, created_at
            FROM devices
            WHERE id = ? AND user_id = ?
            "#,
        )
        .bind(device_id)
        .bind(user_id)
        .fetch_optional(self.db.read_pool())
        .await?;
        Ok(row.map(row_to_device))
    }

    /// Immediately revoke a device and all its auth sessions, emitting audit + instant WS close (`H10`, `AC-H10-001`).
    pub async fn revoke_device(
        &self,
        user_id: &str,
        device_id: &str,
        actor_id: &str,
        correlation_id: &str,
    ) -> Result<DeviceRecord> {
        let now = now_utc_iso();
        let mut tx = self.db.begin_write().await?;

        let existing = sqlx::query(
            r#"
            SELECT id, user_id, name, device_type, scopes_json, user_agent, last_seen_at, revoked_at, created_at
            FROM devices
            WHERE id = ? AND user_id = ?
            "#,
        )
        .bind(device_id)
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await?;

        let Some(row) = existing else {
            tx.rollback().await?;
            return Err(CraftoriaError::not_found(
                "DEVICE_NOT_FOUND",
                format!("device '{device_id}' not found"),
            ));
        };

        let mut rec = row_to_device(row);
        if rec.revoked_at.is_none() {
            sqlx::query("UPDATE devices SET revoked_at = ? WHERE id = ?")
                .bind(&now)
                .bind(device_id)
                .execute(&mut *tx)
                .await?;
            sqlx::query(
                "UPDATE auth_sessions SET revoked_at = COALESCE(revoked_at, ?) WHERE device_id = ?",
            )
            .bind(&now)
            .bind(device_id)
            .execute(&mut *tx)
            .await?;
            rec.revoked_at = Some(now.clone());

            self.audit
                .record_in_tx(
                    &mut tx,
                    AuditEntry {
                        actor_type: "user".to_string(),
                        actor_id: Some(actor_id.to_string()),
                        action: "device.revoked".to_string(),
                        target_resource: format!("device:{device_id}"),
                        outcome: "revoke".to_string(),
                        metadata: serde_json::json!({
                            "device_id": device_id,
                            "device_name": rec.name,
                            "device_type": rec.device_type,
                        }),
                        correlation_id: Some(correlation_id.to_string()),
                    },
                )
                .await?;

            let evt = EventEnvelope::new(
                "security.device_revoked",
                "security-svc",
                SourceDomain::Security,
                device_id.to_string(),
                correlation_id.to_string(),
                None,
                serde_json::json!({
                    "device_id": device_id,
                    "revoked_at": now,
                }),
            );
            insert_outbox_event(&mut tx, &evt).await?;
            tx.commit().await?;

            if let Some(bus) = &self.events {
                bus.publish(evt);
            }
        } else {
            tx.commit().await?;
        }

        let _ = self
            .revocations_tx
            .send(AuthRevocationEvent::Device(device_id.to_string()));
        Ok(rec)
    }

    pub async fn logout_session(
        &self,
        auth_session_id: &str,
        actor_id: &str,
        correlation_id: &str,
    ) -> Result<()> {
        let now = now_utc_iso();
        let mut tx = self.db.begin_write().await?;
        let res = sqlx::query(
            "UPDATE auth_sessions SET revoked_at = COALESCE(revoked_at, ?) WHERE id = ?",
        )
        .bind(&now)
        .bind(auth_session_id)
        .execute(&mut *tx)
        .await?;

        if res.rows_affected() > 0 {
            self.audit
                .record_in_tx(
                    &mut tx,
                    AuditEntry {
                        actor_type: "user".to_string(),
                        actor_id: Some(actor_id.to_string()),
                        action: "auth.logout".to_string(),
                        target_resource: format!("auth_session:{auth_session_id}"),
                        outcome: "revoke".to_string(),
                        metadata: serde_json::json!({ "auth_session_id": auth_session_id }),
                        correlation_id: Some(correlation_id.to_string()),
                    },
                )
                .await?;
        }
        tx.commit().await?;

        let _ = self
            .revocations_tx
            .send(AuthRevocationEvent::Session(auth_session_id.to_string()));
        Ok(())
    }

    /// Host-local owner password recovery (`SECURITY-ARCHITECTURE` §10.2, `FR-I8-002`):
    /// validates non-weak password, stores fresh Argon2id hash, revokes ALL active sessions,
    /// closes active WebSockets via broadcast, and records an immutable `I7` audit log entry.
    pub async fn reset_password(
        &self,
        username: &str,
        new_password: &str,
        correlation_id: &str,
    ) -> Result<usize> {
        let uname = username.trim();
        if uname.is_empty() {
            return Err(CraftoriaError::validation(
                "INVALID_USERNAME",
                "username cannot be empty",
            ));
        }
        if new_password.trim().len() < 8 {
            return Err(CraftoriaError::validation_field(
                "WEAK_PASSWORD",
                "password",
                "password must be at least 8 non-whitespace characters",
                "password does not meet minimum strength requirement",
            ));
        }

        let new_hash = Self::hash_password(new_password)?;
        let now = now_utc_iso();
        let mut tx = self.db.begin_write().await?;

        let user_id: String = sqlx::query_scalar("SELECT id FROM users WHERE username = ?")
            .bind(uname)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| {
                CraftoriaError::not_found(
                    "USER_NOT_FOUND",
                    format!("user '{uname}' does not exist"),
                )
            })?;

        sqlx::query("UPDATE users SET password_hash = ?, updated_at = ? WHERE id = ?")
            .bind(&new_hash)
            .bind(&now)
            .bind(&user_id)
            .execute(&mut *tx)
            .await?;

        let active_session_ids: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM auth_sessions WHERE user_id = ? AND revoked_at IS NULL",
        )
        .bind(&user_id)
        .fetch_all(&mut *tx)
        .await?;

        if !active_session_ids.is_empty() {
            sqlx::query(
                "UPDATE auth_sessions SET revoked_at = COALESCE(revoked_at, ?) WHERE user_id = ?",
            )
            .bind(&now)
            .bind(&user_id)
            .execute(&mut *tx)
            .await?;
        }
        // Also revoke any legacy direct `devices.token_hash` rows on password reset (`F-34`).
        sqlx::query("UPDATE devices SET revoked_at = COALESCE(revoked_at, ?) WHERE user_id = ?")
            .bind(&now)
            .bind(&user_id)
            .execute(&mut *tx)
            .await?;

        if let Some(ref limiter) = self.rate_limiter {
            limiter.clear_login_failures_for_user(uname).await;
        }

        self.audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "system".to_string(),
                    actor_id: Some(user_id.clone()),
                    action: "auth.password_reset".to_string(),
                    target_resource: format!("user:{user_id}"),
                    outcome: "allow".to_string(),
                    metadata: serde_json::json!({
                        "username": uname,
                        "revoked_sessions": active_session_ids.len(),
                    }),
                    correlation_id: Some(correlation_id.to_string()),
                },
            )
            .await?;

        tx.commit().await?;

        for sid in &active_session_ids {
            let _ = self
                .revocations_tx
                .send(AuthRevocationEvent::Session(sid.clone()));
        }

        Ok(active_session_ids.len())
    }

    pub async fn get_principal_details(
        &self,
        principal: &AuthPrincipal,
    ) -> Result<serde_json::Value> {
        let username: Option<String> =
            sqlx::query_scalar("SELECT username FROM users WHERE id = ?")
                .bind(&principal.user_id)
                .fetch_optional(self.db.read_pool())
                .await?;

        let device = if let Some(dev_id) = &principal.device_id {
            self.get_device(&principal.user_id, dev_id).await?
        } else {
            None
        };

        Ok(serde_json::json!({
            "user_id": principal.user_id,
            "username": username.unwrap_or_else(|| "owner".to_string()),
            "device": device,
            "auth_session_id": principal.auth_session_id,
            "scopes": principal.scopes,
        }))
    }

    pub async fn verify_bearer_token(&self, token: &str) -> Result<AuthPrincipal> {
        let token_hash = Self::hash_token(token);

        let row = sqlx::query(
            r#"
            SELECT s.id AS session_id, s.user_id, s.device_id, s.expires_at, s.revoked_at,
                   s.scopes_json AS session_scopes_json,
                   d.revoked_at AS device_revoked_at,
                   d.scopes_json AS device_scopes_json,
                   u.is_active
            FROM auth_sessions s
            INNER JOIN users u ON u.id = s.user_id
            LEFT JOIN devices d ON d.id = s.device_id
            WHERE s.token_hash = ?
            "#,
        )
        .bind(&token_hash)
        .fetch_optional(self.db.read_pool())
        .await?;

        if let Some(row) = row {
            let revoked: Option<String> = row.get("revoked_at");
            let dev_revoked: Option<String> = row.get("device_revoked_at");
            let expires_at: String = row.get("expires_at");
            let is_active: i64 = row.get("is_active");
            let dev_id: Option<String> = row.get("device_id");
            let session_scopes: String = row.get("session_scopes_json");
            let device_scopes: Option<String> = row.get("device_scopes_json");

            let not_expired = parse_utc_timestamp(&expires_at)
                .map(|exp| exp > chrono::Utc::now())
                .unwrap_or(false);

            if revoked.is_none() && dev_revoked.is_none() && is_active == 1 && not_expired {
                // Fail closed if JSON is corrupted, and use device scopes if more restrictive.
                let s_scopes = parse_scopes_fail_closed(&session_scopes);
                let effective = match device_scopes {
                    Some(ds) => intersect_scopes(&s_scopes, &parse_scopes_fail_closed(&ds)),
                    None => s_scopes,
                };
                return Ok(AuthPrincipal {
                    user_id: row.get("user_id"),
                    device_id: dev_id,
                    auth_session_id: Some(row.get("session_id")),
                    scopes: effective,
                });
            }
        }

        // Also support direct device API token lookup.
        let dev_row = sqlx::query(
            r#"
            SELECT d.id AS device_id, d.user_id, d.revoked_at, d.scopes_json, u.is_active
            FROM devices d
            INNER JOIN users u ON u.id = d.user_id
            WHERE d.token_hash = ?
            "#,
        )
        .bind(&token_hash)
        .fetch_optional(self.db.read_pool())
        .await?;

        if let Some(row) = dev_row {
            let revoked: Option<String> = row.get("revoked_at");
            let is_active: i64 = row.get("is_active");
            let dev_scopes: String = row.get("scopes_json");
            if revoked.is_none() && is_active == 1 {
                return Ok(AuthPrincipal {
                    user_id: row.get("user_id"),
                    device_id: Some(row.get("device_id")),
                    auth_session_id: None,
                    scopes: parse_scopes_fail_closed(&dev_scopes),
                });
            }
        }

        Err(CraftoriaError::Unauthorized(
            "invalid or expired authentication token".to_string(),
        ))
    }

    pub async fn audit_auth_failure(
        &self,
        target: &str,
        reason: &str,
        correlation_id: Option<&str>,
    ) {
        let _ = self
            .audit
            .record(AuditEntry {
                actor_type: "system".to_string(),
                actor_id: None,
                action: "auth_failed".to_string(),
                target_resource: target.to_string(),
                outcome: "deny".to_string(),
                metadata: serde_json::json!({ "reason": reason }),
                correlation_id: correlation_id.map(str::to_string),
            })
            .await;
    }
}

fn validate_device_type(device_type: &str) -> Result<()> {
    if VALID_DEVICE_TYPES.contains(&device_type) {
        Ok(())
    } else {
        Err(CraftoriaError::validation_field(
            "INVALID_DEVICE_TYPE",
            "device_type",
            "must be one of: browser, cli, mobile, api_client",
            format!("unsupported device_type '{device_type}'"),
        ))
    }
}

fn sanitize_device_name(name: &str, fallback: &str) -> Result<String> {
    let trimmed = name.trim();
    let candidate = if trimmed.is_empty() {
        fallback
    } else {
        trimmed
    };
    if candidate.len() > 120 {
        return Err(CraftoriaError::validation_field(
            "INVALID_DEVICE_NAME",
            "device_name",
            "device name must be <= 120 characters",
            "device name too long",
        ));
    }
    Ok(candidate.to_string())
}

fn normalize_scopes(scopes: Vec<String>) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for raw in scopes {
        let s = raw.trim();
        if s.is_empty() {
            continue;
        }
        if !out.iter().any(|existing| existing == s) {
            out.push(s.to_string());
        }
    }
    if out.is_empty() {
        return Err(CraftoriaError::validation_field(
            "EMPTY_SCOPES",
            "scopes",
            "device scopes cannot be empty",
            "device scopes cannot be empty",
        ));
    }
    Ok(out)
}

fn parse_scopes_fail_closed(scopes_json: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(scopes_json).unwrap_or_default()
}

fn intersect_scopes(a: &[String], b: &[String]) -> Vec<String> {
    if a.iter().any(|s| s == "*") {
        return b.to_vec();
    }
    if b.iter().any(|s| s == "*") {
        return a.to_vec();
    }
    a.iter()
        .filter(|s| b.iter().any(|bs| bs == *s))
        .cloned()
        .collect()
}

fn row_to_device(r: sqlx::sqlite::SqliteRow) -> DeviceRecord {
    let scopes_json: String = r.get("scopes_json");
    DeviceRecord {
        id: r.get("id"),
        user_id: r.get("user_id"),
        name: r.get("name"),
        device_type: r.get("device_type"),
        scopes: parse_scopes_fail_closed(&scopes_json),
        user_agent: r.get("user_agent"),
        last_seen_at: r.get("last_seen_at"),
        revoked_at: r.get("revoked_at"),
        created_at: r.get("created_at"),
    }
}

fn dummy_argon2_hash() -> &'static str {
    static HASH: OnceLock<String> = OnceLock::new();
    HASH.get_or_init(|| {
        AuthService::hash_password("craftoria-dummy-constant-time-check")
            .unwrap_or_else(|_| "$argon2id$v=19$m=19456,t=2,p=1$AAAAAAAAAAAAAAAAAAAAAA$AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_string())
    })
}

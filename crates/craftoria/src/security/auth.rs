use argon2::password_hash::SaltString;
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use rand::RngCore;
use rand::rngs::OsRng;
use sha2::{Digest, Sha256};
use sqlx::Row;

use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::{new_id, now_utc_iso};
use crate::security::audit::{AuditEntry, AuditLogger};
use crate::storage::Database;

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
}

/// Authentication and token verification service (`I8`, `H10`).
#[derive(Clone)]
pub struct AuthService {
    db: Database,
    audit: AuditLogger,
}

impl AuthService {
    pub fn new(db: Database, audit: AuditLogger) -> Self {
        Self { db, audit }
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

    pub fn hash_token(token: &str) -> String {
        let mut hasher = Sha256::new();
        hasher.update(token.as_bytes());
        hex::encode(hasher.finalize())
    }

    /// Ensure default owner + an optional initial device token exists for local setups/tests.
    pub async fn ensure_owner_user(&self, username: &str, password: &str) -> Result<String> {
        if let Some((id,)) =
            sqlx::query_as::<_, (String,)>("SELECT id FROM users WHERE username = ?")
                .bind(username)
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
        .bind(username)
        .bind(&password_hash)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;

        Ok(user_id)
    }

    /// Issue a persistent device + session token (`auth_sessions` + `devices`), storing only SHA-256 hashes.
    pub async fn issue_device_session(
        &self,
        user_id: &str,
        device_name: &str,
        device_type: &str,
        ttl_hours: i64,
    ) -> Result<(String, String, String)> {
        let raw_token = Self::generate_token();
        let token_hash = Self::hash_token(&raw_token);
        let device_token_hash = Self::hash_token(&Self::generate_token());
        let device_id = format!("dev_{}", new_id());
        let session_id = format!("ases_{}", new_id());
        let now = now_utc_iso();
        let expires_at = (chrono::Utc::now() + chrono::Duration::hours(ttl_hours.max(1)))
            .format("%Y-%m-%dT%H:%M:%S%.3fZ")
            .to_string();

        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            "INSERT INTO devices (id, user_id, name, device_type, token_hash, last_seen_at, created_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&device_id)
        .bind(user_id)
        .bind(device_name)
        .bind(device_type)
        .bind(&device_token_hash)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            "INSERT INTO auth_sessions (id, user_id, device_id, token_hash, expires_at, created_at) VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(&session_id)
        .bind(user_id)
        .bind(&device_id)
        .bind(&token_hash)
        .bind(&expires_at)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;

        Ok((raw_token, device_id, session_id))
    }

    pub async fn verify_bearer_token(&self, token: &str) -> Result<AuthPrincipal> {
        let token_hash = Self::hash_token(token);
        let now = now_utc_iso();

        let row = sqlx::query(
            r#"
            SELECT s.id AS session_id, s.user_id, s.device_id, s.expires_at, s.revoked_at,
                   d.revoked_at AS device_revoked_at, u.is_active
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

            if revoked.is_none() && dev_revoked.is_none() && is_active == 1 && expires_at > now {
                return Ok(AuthPrincipal {
                    user_id: row.get("user_id"),
                    device_id: row.get("device_id"),
                    auth_session_id: Some(row.get("session_id")),
                    scopes: vec!["*".to_string()],
                });
            }
        }

        // Also support direct device API token lookup.
        let dev_row = sqlx::query(
            r#"
            SELECT d.id AS device_id, d.user_id, d.revoked_at, u.is_active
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
            if revoked.is_none() && is_active == 1 {
                return Ok(AuthPrincipal {
                    user_id: row.get("user_id"),
                    device_id: Some(row.get("device_id")),
                    auth_session_id: None,
                    scopes: vec!["*".to_string()],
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

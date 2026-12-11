//! API tokens: `vos_` + 8-char lookup id + 32-char secret, Argon2id-hashed.
//!
//! The first 12 characters (`vos_xxxxxxxx`) are stored in clear as `token_prefix` and used to
//! find the row. Every request reads that row (so revocation and expiry apply immediately, also
//! when done through the CLI); only the Argon2id verification is cached.

use std::collections::HashMap;
use std::sync::Mutex;

use argon2::password_hash::{SaltString, rand_core::OsRng};
use argon2::{Algorithm, Argon2, Params, PasswordHash, PasswordHasher, PasswordVerifier, Version};
use chrono::Utc;
use rand::Rng;
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use sqlx::types::Json;
use vos_core::config::AuthConfig;
use vos_core::{ApiToken, CreateTokenRequest, Error, Result, Scope, TokenClaims, new_id};

const PREFIX_LEN: usize = 12;
const SECRET_LEN: usize = 32;
/// `last_used_at` is written at most this often per token.
const LAST_USED_RESOLUTION: chrono::TimeDelta = chrono::TimeDelta::seconds(60);

pub struct Tokens {
    pool: SqlitePool,
    params: Params,
    default_ttl_days: u64,
    /// SHA-256 of a plaintext token → the stored hash it was verified against.
    verified: Mutex<HashMap<[u8; 32], String>>,
}

impl Tokens {
    pub fn new(pool: SqlitePool, config: &AuthConfig) -> Result<Self> {
        let params = Params::new(config.argon2_memory_kib, config.argon2_iterations, config.argon2_parallelism, Some(32))
            .map_err(|e| Error::Validation(format!("invalid argon2 parameters: {e}")))?;
        Ok(Self { pool, params, default_ttl_days: config.token_ttl_default_days, verified: Mutex::default() })
    }

    /// Create a token. Returns the row and the plaintext (shown once).
    pub async fn create(&self, request: CreateTokenRequest) -> Result<(ApiToken, String)> {
        let mut scopes: Vec<Scope> = Vec::new();
        for scope in request.scopes {
            if !scopes.contains(&scope) {
                scopes.push(scope);
            }
        }
        if scopes.is_empty() {
            return Err(Error::Validation("at least one scope is required".into()));
        }
        let ttl = request.ttl_days.unwrap_or(self.default_ttl_days);
        let plaintext = format!("vos_{}", random_alnum(PREFIX_LEN - 4 + SECRET_LEN));
        let params = self.params.clone();
        let secret = plaintext.clone();
        let token_hash = tokio::task::spawn_blocking(move || hash(&params, &secret))
            .await
            .map_err(|e| Error::Internal(format!("token hashing failed: {e}")))??;
        let token = ApiToken {
            id: new_id(),
            token_hash,
            token_prefix: plaintext[..PREFIX_LEN].to_string(),
            name: Some(request.name.trim().to_string()).filter(|n| !n.is_empty()),
            scopes: Json(scopes),
            project_ids: request.project_ids.filter(|ids| !ids.is_empty()).map(Json),
            expires_at: (ttl > 0).then(|| Utc::now() + chrono::Duration::days(ttl as i64)),
            created_at: Utc::now(),
            last_used_at: None,
        };
        sqlx::query(
            "INSERT INTO api_tokens (id, token_hash, token_prefix, name, scopes, project_ids, expires_at, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&token.id)
        .bind(&token.token_hash)
        .bind(&token.token_prefix)
        .bind(&token.name)
        .bind(&token.scopes)
        .bind(&token.project_ids)
        .bind(token.expires_at)
        .bind(token.created_at)
        .execute(&self.pool)
        .await?;
        Ok((token, plaintext))
    }

    pub async fn list(&self) -> Result<Vec<ApiToken>> {
        Ok(sqlx::query_as("SELECT * FROM api_tokens ORDER BY created_at DESC").fetch_all(&self.pool).await?)
    }

    pub async fn revoke(&self, id: &str) -> Result<bool> {
        Ok(sqlx::query("DELETE FROM api_tokens WHERE id = ?").bind(id).execute(&self.pool).await?.rows_affected() > 0)
    }

    /// Claims of a valid, unexpired token; `None` otherwise.
    pub async fn validate(&self, plaintext: &str) -> Result<Option<TokenClaims>> {
        let Some(prefix) = lookup_prefix(plaintext) else { return Ok(None) };
        let token: Option<ApiToken> = sqlx::query_as("SELECT * FROM api_tokens WHERE token_prefix = ?")
            .bind(prefix)
            .fetch_optional(&self.pool)
            .await?;
        let Some(token) = token else { return Ok(None) };
        let now = Utc::now();
        if token.expires_at.is_some_and(|e| e <= now) {
            return Ok(None);
        }

        let key: [u8; 32] = Sha256::digest(plaintext.as_bytes()).into();
        let cached = self.verified.lock().expect("token cache poisoned").get(&key) == Some(&token.token_hash);
        if !cached {
            let (secret, stored) = (plaintext.to_string(), token.token_hash.clone());
            let ok = tokio::task::spawn_blocking(move || verify(&secret, &stored))
                .await
                .map_err(|e| Error::Internal(format!("token verification failed: {e}")))??;
            if !ok {
                return Ok(None);
            }
            self.verified.lock().expect("token cache poisoned").insert(key, token.token_hash.clone());
        }

        if token.last_used_at.is_none_or(|t| now - t >= LAST_USED_RESOLUTION) {
            sqlx::query("UPDATE api_tokens SET last_used_at = ? WHERE id = ?").bind(now).bind(&token.id).execute(&self.pool).await?;
        }
        Ok(Some(TokenClaims { token_id: token.id, scopes: token.scopes.0, project_ids: token.project_ids.map(|p| p.0) }))
    }
}

fn random_alnum(n: usize) -> String {
    rand::thread_rng().sample_iter(rand::distributions::Alphanumeric).take(n).map(char::from).collect()
}

/// Lookup prefix of a well-formed plaintext token.
fn lookup_prefix(plaintext: &str) -> Option<&str> {
    let ok = plaintext.len() == PREFIX_LEN + SECRET_LEN
        && plaintext.starts_with("vos_")
        && plaintext[4..].chars().all(|c| c.is_ascii_alphanumeric());
    ok.then(|| &plaintext[..PREFIX_LEN])
}

fn hash(params: &Params, plaintext: &str) -> Result<String> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params.clone())
        .hash_password(plaintext.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| Error::Internal(format!("argon2 hash failed: {e}")))
}

/// Parameters come from the stored hash, so changing the config does not invalidate old tokens.
fn verify(plaintext: &str, stored: &str) -> Result<bool> {
    let parsed = PasswordHash::new(stored).map_err(|e| Error::Internal(format!("stored token hash is invalid: {e}")))?;
    Ok(Argon2::default().verify_password(plaintext.as_bytes(), &parsed).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_format_and_hashing() {
        let params = Params::new(1024, 1, 1, Some(32)).unwrap();
        let plaintext = format!("vos_{}", random_alnum(PREFIX_LEN - 4 + SECRET_LEN));
        assert_eq!(plaintext.len(), 44);
        assert_eq!(lookup_prefix(&plaintext), Some(&plaintext[..12]));
        assert_eq!(lookup_prefix("vos_short"), None);
        assert_eq!(lookup_prefix(&plaintext.replacen("vos_", "xyz_", 1)), None);
        let stored = hash(&params, &plaintext).unwrap();
        assert!(verify(&plaintext, &stored).unwrap());
        assert!(!verify(&format!("{}x", &plaintext[..43]), &stored).unwrap());
    }
}

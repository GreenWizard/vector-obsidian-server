//! Authentication and authorization types and traits.

use async_trait::async_trait;
use crate::{models::*, Result};

pub use crate::models::{Scope, TokenClaims};

/// Token hasher trait (Argon2id).
#[async_trait]
pub trait TokenHasher: Send + Sync {
    fn hash(&self, plaintext: &str) -> Result<String>;
    fn verify(&self, plaintext: &str, hash: &str) -> Result<bool>;
}

/// Token generator (creates secure random tokens with prefix).
pub trait TokenGenerator: Send + Sync {
    fn generate(&self, prefix: &str) -> (String, String); // (plaintext, hash)
}

/// Authorization context for request handling.
#[derive(Debug, Clone)]
pub struct AuthContext {
    pub claims: TokenClaims,
    pub token_prefix: String,
}

/// Authorization decisions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthDecision {
    Allow,
    Deny,
}

/// Authorization trait for endpoint-level access control.
#[async_trait]
pub trait Authorizer: Send + Sync {
    async fn authorize(&self, ctx: &AuthContext, required_scope: Scope, resource_project_id: Option<&str>) -> Result<AuthDecision>;
}

/// Scope requirement for endpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequiredScope {
    Read,
    Write,
    Admin,
}

impl RequiredScope {
    pub fn as_scope(&self) -> Scope {
        match self {
            RequiredScope::Read => Scope::Read,
            RequiredScope::Write => Scope::Write,
            RequiredScope::Admin => Scope::Admin,
        }
    }
}

/// Default authorizer implementation.
pub struct DefaultAuthorizer;

#[async_trait]
impl Authorizer for DefaultAuthorizer {
    async fn authorize(&self, ctx: &AuthContext, required_scope: Scope, resource_project_id: Option<&str>) -> Result<AuthDecision> {
        // Check scope hierarchy: admin > write > read
        let has_scope = match required_scope {
            Scope::Read => ctx.claims.scopes.iter().any(|s| matches!(s, Scope::Read | Scope::Write | Scope::Admin)),
            Scope::Write => ctx.claims.scopes.iter().any(|s| matches!(s, Scope::Write | Scope::Admin)),
            Scope::Admin => ctx.claims.scopes.iter().any(|s| matches!(s, Scope::Admin)),
        };

        if !has_scope {
            return Ok(AuthDecision::Deny);
        }

        // Check project access (if resource is project-scoped)
        if let Some(project_id) = resource_project_id {
            if let Some(allowed) = &ctx.claims.project_ids {
                if !allowed.contains(&project_id.to_string()) {
                    return Ok(AuthDecision::Deny);
                }
            }
            // If claims.project_ids is None, token is global - allow
        }

        Ok(AuthDecision::Allow)
    }
}
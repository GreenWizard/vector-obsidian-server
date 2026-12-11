//! Authentication and authorization middleware.

use axum::{
    extract::{Request, State},
    http::{HeaderMap, StatusCode},
    middleware::Next,
    response::Response,
};
use std::sync::Arc;
use vos_core::auth::{AuthContext, Authorizer, DefaultAuthorizer, RequiredScope, Scope, TokenClaims};
use vos_core::services::TokenService;
use vos_core::{Error, Result};

/// Extension for authenticated requests.
pub struct AuthExtension {
    pub claims: TokenClaims,
    pub token_prefix: String,
}

/// Extract token from Authorization header.
fn extract_token(headers: &HeaderMap) -> Option<String> {
    headers
        .get("authorization")
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "))
        .map(|s| s.to_string())
}

/// Authentication middleware.
pub async fn auth_middleware<S>(
    State(state): State<Arc<S>>,
    mut request: Request,
    next: Next,
) -> std::result::Result<Response, StatusCode>
where
    S: TokenService + Send + Sync + 'static,
{
    let headers = request.headers().clone();
    let token = extract_token(&headers).ok_or(StatusCode::UNAUTHORIZED)?;

    let claims = state.tokens().validate_token(&token).await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::UNAUTHORIZED)?;

    // Extract prefix from token
    let prefix = token.split('_').take(2).collect::<Vec<_>>().join("_");

    request.extensions_mut().insert(AuthExtension {
        claims,
        token_prefix: prefix,
    });

    Ok(next.run(request).await)
}

/// Authorization middleware factory.
pub fn require_scope(scope: RequiredScope) -> impl Fn(Request, Next) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Response, StatusCode>> + Send>> + Clone + Send + Sync {
    move |mut request: Request, next: Next| {
        let scope = scope;
        async move {
            let auth_ext = request.extensions().get::<AuthExtension>()
                .ok_or(StatusCode::UNAUTHORIZED)?;

            let authorizer = DefaultAuthorizer;
            let resource_project_id = request.extensions().get::<String>(); // Optional project context

            let decision = authorizer.authorize(
                &AuthContext {
                    claims: auth_ext.claims.clone(),
                    token_prefix: auth_ext.token_prefix.clone(),
                },
                scope.as_scope(),
                resource_project_id.as_deref(),
            ).await.map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

            match decision {
                vos_core::auth::AuthDecision::Allow => Ok(next.run(request).await),
                vos_core::auth::AuthDecision::Deny => Err(StatusCode::FORBIDDEN),
            }
        }
    }
}

/// Optional: Extract project_id from path for authorization.
pub async fn extract_project_id(
    mut request: Request,
    next: Next,
) -> std::result::Result<Response, StatusCode> {
    // Try to extract project_id from path parameters
    if let Some(project_id) = request.uri().path().split('/').nth(2) {
        if !project_id.is_empty() && project_id != "projects" && project_id != "tokens" && project_id != "search" && project_id != "health" && project_id != "status" {
            request.extensions_mut().insert(project_id.to_string());
        }
    }
    Ok(next.run(request).await)
}
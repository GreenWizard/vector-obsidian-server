//! Bearer-token authentication middleware and authorization helpers.

use std::sync::Arc;

use axum::{
    extract::{Request, State},
    middleware::Next,
    response::{IntoResponse, Response},
};
use vos_core::{Error, Scope, TokenClaims};

use crate::error::ApiError;
use crate::state::AppState;

/// Authenticated caller, inserted into request extensions by [`auth_middleware`].
#[derive(Debug, Clone)]
pub struct Caller(pub TokenClaims);

impl Caller {
    /// Require `scope` (admin > write > read).
    pub fn require(&self, scope: Scope) -> Result<(), Error> {
        if self.0.scopes.iter().any(|s| s.satisfies(scope)) {
            Ok(())
        } else {
            Err(Error::Forbidden(format!("token lacks '{scope}' scope")))
        }
    }

    /// Require access to `project_id` (a resolved project id).
    pub fn require_access(&self, project_id: &str) -> Result<(), Error> {
        if self.can_access(project_id) {
            Ok(())
        } else {
            Err(Error::Forbidden("token is not allowed to access this project".into()))
        }
    }

    /// Not restricted to a list of projects.
    pub fn is_global(&self) -> bool {
        self.0.project_ids.is_none()
    }

    pub fn can_access(&self, project_id: &str) -> bool {
        match &self.0.project_ids {
            None => true,
            Some(ids) => ids.iter().any(|id| id == project_id),
        }
    }

    /// Effective project filter for a cross-project query.
    ///
    /// `None` = all projects. Requesting a project outside the token's restriction is an error.
    pub fn project_scope(&self, requested: Option<Vec<String>>) -> Result<Option<Vec<String>>, Error> {
        let requested = requested.filter(|r| !r.is_empty());
        match (requested, &self.0.project_ids) {
            (None, None) => Ok(None),
            (None, Some(allowed)) => Ok(Some(allowed.clone())),
            (Some(req), _) => {
                if let Some(bad) = req.iter().find(|id| !self.can_access(id)) {
                    return Err(Error::Forbidden(format!("token is not allowed to access project {bad}")));
                }
                Ok(Some(req))
            }
        }
    }
}

fn bearer(request: &Request) -> Option<&str> {
    let value = request.headers().get(axum::http::header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    scheme.eq_ignore_ascii_case("bearer").then_some(token.trim()).filter(|t| !t.is_empty())
}

/// Validate the Bearer token and attach the [`Caller`].
pub async fn auth_middleware(State(state): State<Arc<AppState>>, mut request: Request, next: Next) -> Response {
    let Some(token) = bearer(&request) else {
        return ApiError(Error::Auth("missing bearer token".into())).into_response();
    };
    match state.tokens.validate(token).await {
        Ok(Some(claims)) => {
            request.extensions_mut().insert(Caller(claims));
            next.run(request).await
        }
        Ok(None) => ApiError(Error::Auth("invalid or expired token".into())).into_response(),
        Err(e) => ApiError(e).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caller(scopes: &[Scope], projects: Option<&[&str]>) -> Caller {
        Caller(TokenClaims {
            token_id: "t".into(),
            scopes: scopes.to_vec(),
            project_ids: projects.map(|p| p.iter().map(|s| s.to_string()).collect()),
        })
    }

    #[test]
    fn scope_hierarchy() {
        let admin = caller(&[Scope::Admin], None);
        assert!(admin.require(Scope::Read).is_ok() && admin.require(Scope::Write).is_ok());
        let read = caller(&[Scope::Read], None);
        assert!(read.require(Scope::Read).is_ok());
        assert!(read.require(Scope::Write).is_err());
        assert!(caller(&[Scope::Write], None).require(Scope::Admin).is_err());
    }

    #[test]
    fn project_scoping() {
        let global = caller(&[Scope::Read], None);
        assert_eq!(global.project_scope(None).unwrap(), None);
        assert_eq!(global.project_scope(Some(vec!["a".into()])).unwrap(), Some(vec!["a".to_string()]));

        let restricted = caller(&[Scope::Read], Some(&["a", "b"]));
        assert_eq!(restricted.project_scope(None).unwrap(), Some(vec!["a".to_string(), "b".to_string()]));
        assert_eq!(restricted.project_scope(Some(vec!["b".into()])).unwrap(), Some(vec!["b".to_string()]));
        assert!(restricted.project_scope(Some(vec!["c".into()])).is_err());
        assert!(restricted.require_access("c").is_err());
        assert!(restricted.require_access("a").is_ok());
    }
}

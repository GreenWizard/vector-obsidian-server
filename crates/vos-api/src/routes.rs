//! HTTP route definitions.

use axum::{
    routing::{get, post, put, delete, patch},
    Router,
};
use std::sync::Arc;
use crate::state::AppState;
use crate::handlers::*;
use crate::middleware::{auth_middleware, require_scope, extract_project_id};
use vos_core::auth::RequiredScope;

/// Create the main router with all routes.
pub fn create_router(state: Arc<AppState>) -> Router {
    // Public routes (no auth)
    let public_routes = Router::new()
        .route("/health", get(health))
        .with_state(state.clone());

    // Protected routes (require authentication)
    let protected_routes = Router::new()
        // Status
        .route("/status", get(status))
        // Projects
        .route("/projects", post(create_project))
        .route("/projects", get(list_projects))
        .route("/projects/:id", get(get_project))
        .route("/projects/:id", delete(delete_project))
        // Tokens (admin only)
        .route("/tokens", get(list_tokens))
        .route("/tokens/:id", delete(revoke_token))
        // Search
        .route("/search", post(search))
        // Specs
        .route("/specs", post(create_spec))
        .route("/specs/:path", get(get_spec))
        .route("/specs/:path", put(update_spec))
        .route("/specs/:path", delete(delete_spec))
        .route("/specs", get(list_specs))
        // Attachments
        .route("/attachments", post(upload_attachment))
        .route("/attachments/:path", get(download_attachment))
        .route("/attachments/:path", delete(delete_attachment))
        // Tasks
        .route("/tasks", post(create_task))
        .route("/tasks", get(list_tasks))
        .route("/tasks/:id", get(get_task))
        .route("/tasks/:id", patch(update_task))
        .route("/tasks/:id", delete(delete_task))
        .route("/tasks/poll", get(poll_tasks))
        .layer(axum::middleware::from_fn_with_state(state.clone(), auth_middleware))
        .layer(axum::middleware::from_fn(extract_project_id))
        .with_state(state.clone());

    // Admin routes (require admin scope)
    let admin_routes = Router::new()
        .route("/projects", post(create_project))
        .route("/projects", get(list_projects))
        .route("/projects/:id", delete(delete_project))
        .route("/tokens", get(list_tokens))
        .route("/tokens/:id", delete(revoke_token))
        .layer(axum::middleware::from_fn_with_state(state.clone(), auth_middleware))
        .layer(axum::middleware::from_fn(require_scope(RequiredScope::Admin)))
        .with_state(state.clone());

    Router::new()
        .merge(public_routes)
        .merge(protected_routes)
        .merge(admin_routes)
}
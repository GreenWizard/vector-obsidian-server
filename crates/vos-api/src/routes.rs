//! HTTP route definitions.

use std::sync::Arc;
use std::time::Duration;

use axum::{
    Router,
    extract::{DefaultBodyLimit, Request},
    http::{HeaderName, Response},
    middleware,
    routing::{delete, get, post},
};
use tower_http::request_id::{MakeRequestId, PropagateRequestIdLayer, RequestId, SetRequestIdLayer};
use tower_http::trace::TraceLayer;
use tracing::Span;

use crate::auth::auth_middleware;
use crate::handlers::*;
use crate::state::AppState;

const REQUEST_ID: HeaderName = HeaderName::from_static("x-request-id");

#[derive(Clone, Default)]
struct UlidRequestId;

impl MakeRequestId for UlidRequestId {
    fn make_request_id<B>(&mut self, _: &axum::http::Request<B>) -> Option<RequestId> {
        ulid::Ulid::generate().to_string().parse().ok().map(RequestId::new)
    }
}

/// Build the application router.
pub fn create_router(state: Arc<AppState>) -> Router {
    let protected = Router::new()
        .route("/status", get(status))
        .route("/projects", post(create_project).get(list_projects))
        .route("/projects/:id", get(get_project).delete(delete_project))
        .route("/projects/:id/ingest", post(ingest_project))
        .route("/tokens", get(list_tokens))
        .route("/tokens/:id", delete(revoke_token))
        .route("/search", post(search))
        .route("/specs", post(create_spec).get(list_specs))
        .route("/specs/*path", get(get_spec).put(update_spec).delete(delete_spec))
        .route("/attachments", post(upload_attachment).get(list_attachments))
        .route("/attachments/*path", get(download_attachment).delete(delete_attachment))
        .route("/sources/*path", delete(delete_source))
        .route("/tasks", post(create_task).get(list_tasks))
        .route("/tasks/:id", get(get_task).patch(update_task).delete(delete_task))
        .route_layer(middleware::from_fn_with_state(state.clone(), auth_middleware));

    let max_body = state.config.server.max_body_mb.max(1) * 1024 * 1024;

    Router::new()
        .route("/health", get(health))
        .merge(protected)
        .layer(DefaultBodyLimit::max(max_body))
        .layer(
            TraceLayer::new_for_http()
                .make_span_with(|req: &Request| {
                    let request_id = req.headers().get(&REQUEST_ID).and_then(|v| v.to_str().ok()).unwrap_or("");
                    // `project_id` is recorded by the handler once the project is resolved.
                    tracing::info_span!(
                        "request",
                        method = %req.method(),
                        path = %req.uri().path(),
                        request_id = %request_id,
                        project_id = tracing::field::Empty,
                    )
                })
                .on_response(|res: &Response<_>, latency: Duration, _span: &Span| {
                    tracing::info!(status = res.status().as_u16(), latency_ms = latency.as_millis() as u64, "response");
                }),
        )
        .layer(PropagateRequestIdLayer::new(REQUEST_ID))
        .layer(SetRequestIdLayer::new(REQUEST_ID, UlidRequestId))
        .with_state(state)
}

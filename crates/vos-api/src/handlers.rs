//! HTTP request handlers.

use axum::{
    extract::{Path, Query, State, Multipart},
    http::StatusCode,
    response::{Json, IntoResponse},
    body::Bytes,
};
use std::sync::Arc;
use vos_core::models::*;
use vos_core::services::*;
use vos_core::auth::*;
use vos_core::{Error, Result};
use crate::state::AppState;

/// Health check handler.
pub async fn health(State(state): State<Arc<AppState>>) -> Result<Json<HealthResponse>> {
    let health = state.status().health().await?;
    Ok(Json(health))
}

/// Server status handler.
pub async fn status(State(state): State<Arc<AppState>>) -> Result<Json<StatusResponse>> {
    let status = state.status().status().await?;
    Ok(Json(status))
}

/// Create project handler.
pub async fn create_project(
    State(state): State<Arc<AppState>>,
    Json(request): Json<CreateProjectRequest>,
) -> Result<Json<Project>> {
    let project = state.projects().create_project(request).await?;
    Ok(Json(project))
}

/// List projects handler.
pub async fn list_projects(State(state): State<Arc<AppState>>) -> Result<Json<Vec<Project>>> {
    let projects = state.projects().list_projects().await?;
    Ok(Json(projects))
}

/// Get project handler.
pub async fn get_project(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Project>> {
    let project = state.projects().get_project(&id).await?
        .ok_or_else(|| Error::NotFound("Project not found".into()))?;
    Ok(Json(project))
}

/// Delete project handler.
pub async fn delete_project(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    let deleted = state.projects().delete_project(&id).await?;
    if deleted {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(Error::NotFound("Project not found".into()))
    }
}

/// List tokens handler.
pub async fn list_tokens(State(state): State<Arc<AppState>>) -> Result<Json<Vec<TokenResponse>>> {
    let tokens = state.tokens().list_tokens().await?;
    Ok(Json(tokens))
}

/// Revoke token handler.
pub async fn revoke_token(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    let deleted = state.tokens().revoke_token(&id).await?;
    if deleted {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(Error::NotFound("Token not found".into()))
    }
}

/// Search handler.
pub async fn search(
    State(state): State<Arc<AppState>>,
    Json(request): Json<SearchRequest>,
) -> Result<Json<SearchResponse>> {
    // Get claims from auth extension
    // For now, use a default global claim
    let claims = TokenClaims {
        token_id: "api".to_string(),
        scopes: vec![Scope::Read],
        project_ids: None,
    };
    let response = state.search().search(request, &claims).await?;
    Ok(Json(response))
}

/// Create spec handler.
pub async fn create_spec(
    State(state): State<Arc<AppState>>,
    Json(request): Json<CreateSpecRequest>,
) -> Result<Json<SpecResponse>> {
    let spec = state.specs().create_spec(request).await?;
    Ok(Json(spec))
}

/// Update spec handler.
pub async fn update_spec(
    State(state): State<Arc<AppState>>,
    Path(path): Path<String>,
    Json(request): Json<UpdateSpecRequest>,
) -> Result<Json<SpecResponse>> {
    // Extract project_id from auth context - for now use a default
    let project_id = "default".to_string(); // TODO: extract from auth
    let spec = state.specs().update_spec(&project_id, &path, request).await?;
    Ok(Json(spec))
}

/// Delete spec handler.
pub async fn delete_spec(
    State(state): State<Arc<AppState>>,
    Path(path): Path<String>,
) -> Result<StatusCode> {
    let project_id = "default".to_string(); // TODO: extract from auth
    let deleted = state.specs().delete_spec(&project_id, &path).await?;
    if deleted {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(Error::NotFound("Spec not found".into()))
    }
}

/// Get spec handler.
pub async fn get_spec(
    State(state): State<Arc<AppState>>,
    Path(path): Path<String>,
) -> Result<Json<SpecResponse>> {
    let project_id = "default".to_string(); // TODO: extract from auth
    let spec = state.specs().get_spec(&project_id, &path).await?
        .ok_or_else(|| Error::NotFound("Spec not found".into()))?;
    Ok(Json(spec))
}

/// List specs handler.
pub async fn list_specs(
    State(state): State<Arc<AppState>>,
    Query(params): Query<ListSpecsParams>,
) -> Result<Json<Vec<SpecResponse>>> {
    let project_id = "default".to_string(); // TODO: extract from auth
    let specs = state.specs().list_specs(&project_id, params.prefix.as_deref()).await?;
    Ok(Json(specs))
}

#[derive(Debug, serde::Deserialize)]
pub struct ListSpecsParams {
    pub prefix: Option<String>,
}

/// Upload attachment handler.
pub async fn upload_attachment(
    State(state): State<Arc<AppState>>,
    mut multipart: Multipart,
) -> Result<Json<AttachmentMeta>> {
    let mut project_id = None;
    let mut path = None;
    let mut content = None;
    let mut mime_type = None;

    while let Some(field) = multipart.next_field().await.map_err(|e| Error::Internal(e.to_string()))? {
        let name = field.name().unwrap_or("").to_string();
        match name.as_str() {
            "project_id" => project_id = Some(field.text().await.map_err(|e| Error::Internal(e.to_string()))?),
            "path" => path = Some(field.text().await.map_err(|e| Error::Internal(e.to_string()))?),
            "file" => {
                let data = field.bytes().await.map_err(|e| Error::Internal(e.to_string()))?;
                content = Some(data.to_vec());
                mime_type = field.content_type().map(|s| s.to_string());
            }
            _ => {}
        }
    }

    let project_id = project_id.ok_or_else(|| Error::Validation("project_id required".into()))?;
    let path = path.ok_or_else(|| Error::Validation("path required".into()))?;
    let content = content.ok_or_else(|| Error::Validation("file required".into()))?;

    let meta = state.attachments().upload_attachment(&project_id, &path, &content, mime_type.as_deref()).await?;
    Ok(Json(meta))
}

/// Download attachment handler.
pub async fn download_attachment(
    State(state): State<Arc<AppState>>,
    Path(path): Path<String>,
    Query(params): Query<DownloadAttachmentParams>,
) -> Result<impl IntoResponse> {
    let content = state.attachments().download_attachment(&params.project_id, &path).await?
        .ok_or_else(|| Error::NotFound("Attachment not found".into()))?;

    Ok((StatusCode::OK, content))
}

#[derive(Debug, serde::Deserialize)]
pub struct DownloadAttachmentParams {
    pub project_id: String,
}

/// Delete attachment handler.
pub async fn delete_attachment(
    State(state): State<Arc<AppState>>,
    Path(path): Path<String>,
    Json(params): Json<DeleteAttachmentParams>,
) -> Result<StatusCode> {
    let deleted = state.attachments().delete_attachment(&params.project_id, &path).await?;
    if deleted {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(Error::NotFound("Attachment not found".into()))
    }
}

#[derive(Debug, serde::Deserialize)]
pub struct DeleteAttachmentParams {
    pub project_id: String,
}

/// Create task handler.
pub async fn create_task(
    State(state): State<Arc<AppState>>,
    Json(request): Json<CreateTaskRequest>,
) -> Result<Json<Task>> {
    let task = state.tasks().create_task(request).await?;
    Ok(Json(task))
}

/// List tasks handler.
pub async fn list_tasks(
    State(state): State<Arc<AppState>>,
    Query(filters): Query<TaskFilters>,
) -> Result<Json<Vec<Task>>> {
    let limit = filters.limit.unwrap_or(50).min(100);
    let offset = filters.offset.unwrap_or(0);
    let tasks = state.tasks().list_tasks(filters, limit, offset).await?;
    Ok(Json(tasks))
}

/// Get task handler.
pub async fn get_task(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Task>> {
    let task = state.tasks().get_task(&id).await?
        .ok_or_else(|| Error::NotFound("Task not found".into()))?;
    Ok(Json(task))
}

/// Update task handler.
pub async fn update_task(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(request): Json<UpdateTaskRequest>,
) -> Result<Json<Task>> {
    let task = state.tasks().update_task(&id, request).await?;
    Ok(Json(task))
}

/// Delete task handler.
pub async fn delete_task(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    let deleted = state.tasks().delete_task(&id).await?;
    if deleted {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(Error::NotFound("Task not found".into()))
    }
}

/// Poll tasks handler (for agents).
pub async fn poll_tasks(
    State(state): State<Arc<AppState>>,
    Query(params): Query<PollTasksParams>,
) -> Result<Json<Vec<Task>>> {
    let since = params.since;
    let limit = params.limit.unwrap_or(50).min(100);
    let tasks = state.tasks().poll_tasks(params.assignee_type, &params.assignee_id, since, limit).await?;
    Ok(Json(tasks))
}

#[derive(Debug, serde::Deserialize)]
pub struct PollTasksParams {
    pub assignee_type: AssigneeType,
    pub assignee_id: String,
    pub since: Option<chrono::DateTime<chrono::Utc>>,
    pub limit: Option<usize>,
}
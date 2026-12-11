//! HTTP request handlers.
//!
//! Projects can be referenced by id or by name wherever a `project_id` is accepted.
//! Path-addressed endpoints (`/specs/*path`, `/attachments/*path`, `/sources/*path`) take
//! `project_id` from the query string or the JSON body.

use std::sync::Arc;

use axum::{
    Extension, Json,
    body::Bytes,
    extract::{Multipart, Path, Query, State},
    http::{StatusCode, header},
    response::IntoResponse,
};
use axum_extra::extract::Query as MultiQuery;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use vos_core::{
    ApiToken, AssigneeType, AttachmentMeta, CreateProjectRequest, CreateSpecRequest, CreateTaskRequest, Error, HealthResponse,
    Project, Scope, SearchRequest, SearchResponse, SpecResponse, StatusResponse, Task, TaskFilters, TaskStatus,
    UpdateSpecRequest, UpdateTaskRequest,
};
use vos_ingest::IngestJob;

use crate::auth::Caller;
use crate::error::ApiResult;
use crate::state::AppState;
use crate::{attachments, specs};

type AppStateRef = State<Arc<AppState>>;

#[derive(Debug, Default, Deserialize)]
pub struct ProjectParam {
    #[serde(default)]
    pub project_id: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct ListParams {
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub prefix: Option<String>,
}

/// Resolve the project named by `key` and check the caller's access to it.
async fn target(state: &AppState, caller: &Caller, scope: Scope, key: Option<String>) -> Result<Project, Error> {
    caller.require(scope)?;
    let key = key.ok_or_else(|| Error::Validation("project_id is required".into()))?;
    let project = state.project(&key).await?;
    caller.require_access(&project.id)?;
    Ok(project)
}

/// `project_id` from an optional JSON body (DELETE requests).
fn body_project_id(body: &[u8]) -> Result<Option<String>, Error> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(None);
    }
    serde_json::from_slice::<ProjectParam>(body)
        .map(|p| p.project_id)
        .map_err(|e| Error::Validation(format!("invalid JSON body: {e}")))
}

/// Resolve project ids or names (repeated and/or comma-separated) to ids.
async fn resolve_project_ids(state: &AppState, keys: &[String]) -> Result<Vec<String>, Error> {
    let mut ids = Vec::new();
    for key in keys.iter().flat_map(|k| k.split(',')).map(str::trim).filter(|k| !k.is_empty()) {
        ids.push(state.projects.get(key).await?.id);
    }
    tracing::Span::current().record("project_id", ids.join(","));
    Ok(ids)
}

// ---------------------------------------------------------------------------------------------
// System
// ---------------------------------------------------------------------------------------------

pub async fn health(State(state): AppStateRef) -> ApiResult<Json<HealthResponse>> {
    sqlx::query("SELECT 1").execute(&state.pool).await.map_err(Error::from)?;
    Ok(Json(HealthResponse { status: "ok".into(), timestamp: Utc::now() }))
}

pub async fn status(State(state): AppStateRef) -> ApiResult<Json<StatusResponse>> {
    Ok(Json(state.status().await?))
}

// ---------------------------------------------------------------------------------------------
// Projects
// ---------------------------------------------------------------------------------------------

pub async fn create_project(
    State(state): AppStateRef,
    Extension(caller): Extension<Caller>,
    Json(request): Json<CreateProjectRequest>,
) -> ApiResult<(StatusCode, Json<Project>)> {
    // A token restricted to some projects could not use a new one, so creating needs a global token.
    caller.require(Scope::Write)?;
    if !caller.is_global() {
        return Err(Error::Forbidden("a token restricted to projects cannot create projects".into()).into());
    }
    let project = state.projects.create(request).await?;
    state.activate_project(&project);
    Ok((StatusCode::CREATED, Json(project)))
}

/// The projects the caller can access.
pub async fn list_projects(State(state): AppStateRef, Extension(caller): Extension<Caller>) -> ApiResult<Json<Vec<Project>>> {
    caller.require(Scope::Read)?;
    let mut projects = state.projects.list().await?;
    projects.retain(|p| caller.can_access(&p.id));
    Ok(Json(projects))
}

pub async fn get_project(
    State(state): AppStateRef,
    Extension(caller): Extension<Caller>,
    Path(id): Path<String>,
) -> ApiResult<Json<Project>> {
    Ok(Json(target(&state, &caller, Scope::Read, Some(id)).await?))
}

pub async fn delete_project(
    State(state): AppStateRef,
    Extension(caller): Extension<Caller>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let project = target(&state, &caller, Scope::Admin, Some(id)).await?;
    state.deactivate_project(&project.id);
    state.projects.delete(&project.id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Serialize)]
pub struct Queued {
    pub queued: bool,
    pub queue_depth: usize,
}

/// Queue a full re-index of a project (unchanged files are skipped).
pub async fn ingest_project(
    State(state): AppStateRef,
    Extension(caller): Extension<Caller>,
    Path(id): Path<String>,
) -> ApiResult<(StatusCode, Json<Queued>)> {
    let project = target(&state, &caller, Scope::Write, Some(id)).await?;
    state.queue.enqueue(IngestJob::Project { project_id: project.id, root: project.vault_path.into() });
    Ok((StatusCode::ACCEPTED, Json(Queued { queued: true, queue_depth: state.queue.depth() })))
}

// ---------------------------------------------------------------------------------------------
// Tokens
// ---------------------------------------------------------------------------------------------

pub async fn list_tokens(State(state): AppStateRef, Extension(caller): Extension<Caller>) -> ApiResult<Json<Vec<ApiToken>>> {
    caller.require(Scope::Admin)?;
    Ok(Json(state.tokens.list().await?))
}

pub async fn revoke_token(
    State(state): AppStateRef,
    Extension(caller): Extension<Caller>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    caller.require(Scope::Admin)?;
    if state.tokens.revoke(&id).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(Error::NotFound("token not found".into()).into())
    }
}

// ---------------------------------------------------------------------------------------------
// Search
// ---------------------------------------------------------------------------------------------

pub async fn search(
    State(state): AppStateRef,
    Extension(caller): Extension<Caller>,
    Json(request): Json<SearchRequest>,
) -> ApiResult<Json<SearchResponse>> {
    caller.require(Scope::Read)?;
    let requested = match request.project_ids.as_deref() {
        Some(keys) if !keys.is_empty() => Some(resolve_project_ids(&state, keys).await?),
        _ => None,
    };
    let projects = caller.project_scope(requested)?;
    let response = state.search.search(&request.query, projects.as_deref(), request.limit.unwrap_or(10)).await?;
    Ok(Json(response))
}

// ---------------------------------------------------------------------------------------------
// Specs
// ---------------------------------------------------------------------------------------------

/// Index a spec the API just wrote. The write has succeeded either way; an indexing failure is
/// logged and repaired by the next re-index.
async fn index_spec(state: &AppState, project: &Project, path: &str) {
    let job = IngestJob::File { project_id: project.id.clone(), root: project.vault_path.clone().into(), path: path.to_string() };
    if let Err(e) = state.queue.run(job).await {
        tracing::error!(path, error = %e, "spec written but not indexed");
    }
}

pub async fn create_spec(
    State(state): AppStateRef,
    Extension(caller): Extension<Caller>,
    Json(request): Json<CreateSpecRequest>,
) -> ApiResult<(StatusCode, Json<SpecResponse>)> {
    let project = target(&state, &caller, Scope::Write, Some(request.project_id)).await?;
    let spec = specs::create(&project, &request.path, &request.content, request.frontmatter).await?;
    index_spec(&state, &project, &spec.path).await;
    Ok((StatusCode::CREATED, Json(spec)))
}

pub async fn update_spec(
    State(state): AppStateRef,
    Extension(caller): Extension<Caller>,
    Path(path): Path<String>,
    Query(param): Query<ProjectParam>,
    Json(body): Json<UpdateSpecRequest>,
) -> ApiResult<Json<SpecResponse>> {
    let project = target(&state, &caller, Scope::Write, param.project_id.or(body.project_id)).await?;
    let spec = specs::update(&project, &path, body.content.as_deref(), body.frontmatter).await?;
    index_spec(&state, &project, &spec.path).await;
    Ok(Json(spec))
}

/// Delete a spec file and its chunks.
pub async fn delete_spec(
    State(state): AppStateRef,
    Extension(caller): Extension<Caller>,
    Path(path): Path<String>,
    Query(param): Query<ProjectParam>,
    body: Bytes,
) -> ApiResult<StatusCode> {
    let project = target(&state, &caller, Scope::Write, param.project_id.or(body_project_id(&body)?)).await?;
    let (rel, existed) = specs::delete(&project, &path).await?;
    state.queue.run(IngestJob::Remove { project_id: project.id, path: rel }).await?;
    if existed { Ok(StatusCode::NO_CONTENT) } else { Err(Error::NotFound("spec not found".into()).into()) }
}

pub async fn get_spec(
    State(state): AppStateRef,
    Extension(caller): Extension<Caller>,
    Path(path): Path<String>,
    Query(param): Query<ProjectParam>,
) -> ApiResult<Json<SpecResponse>> {
    let project = target(&state, &caller, Scope::Read, param.project_id).await?;
    let spec = specs::get(&project, &path).await?.ok_or_else(|| Error::NotFound("spec not found".into()))?;
    Ok(Json(spec))
}

pub async fn list_specs(
    State(state): AppStateRef,
    Extension(caller): Extension<Caller>,
    Query(params): Query<ListParams>,
) -> ApiResult<Json<Vec<SpecResponse>>> {
    let project = target(&state, &caller, Scope::Read, params.project_id).await?;
    Ok(Json(specs::list(&project, params.prefix.as_deref()).await?))
}

// ---------------------------------------------------------------------------------------------
// Attachments
// ---------------------------------------------------------------------------------------------

/// Multipart fields: `project_id`, `file`, optional `path` (relative to `attachments/`; defaults
/// to the file name) and `overwrite` (`true` to replace an existing file).
pub async fn upload_attachment(
    State(state): AppStateRef,
    Extension(caller): Extension<Caller>,
    mut multipart: Multipart,
) -> ApiResult<(StatusCode, Json<AttachmentMeta>)> {
    caller.require(Scope::Write)?;
    let (mut project_id, mut path, mut content, mut file_name, mut overwrite) = (None, None, None, None, false);
    let bad = |e: axum::extract::multipart::MultipartError| Error::Validation(format!("invalid multipart body: {e}"));
    while let Some(field) = multipart.next_field().await.map_err(bad)? {
        match field.name().unwrap_or("") {
            "project_id" => project_id = Some(field.text().await.map_err(bad)?),
            "path" => path = Some(field.text().await.map_err(bad)?),
            "overwrite" => overwrite = matches!(field.text().await.map_err(bad)?.trim(), "true" | "1"),
            "file" => {
                file_name = field.file_name().map(str::to_string);
                content = Some(field.bytes().await.map_err(bad)?);
            }
            _ => {}
        }
    }
    let project = target(&state, &caller, Scope::Write, project_id).await?;
    let path = path.or(file_name).ok_or_else(|| Error::Validation("path is required".into()))?;
    let content = content.ok_or_else(|| Error::Validation("file is required".into()))?;
    let meta = attachments::upload(&project, &path, &content, overwrite).await?;
    Ok((StatusCode::CREATED, Json(meta)))
}

pub async fn download_attachment(
    State(state): AppStateRef,
    Extension(caller): Extension<Caller>,
    Path(path): Path<String>,
    Query(param): Query<ProjectParam>,
) -> ApiResult<impl IntoResponse> {
    let project = target(&state, &caller, Scope::Read, param.project_id).await?;
    let (rel, content) =
        attachments::download(&project, &path).await?.ok_or_else(|| Error::NotFound("attachment not found".into()))?;
    let mime = mime_guess::from_path(&rel).first_or_octet_stream();
    Ok(([(header::CONTENT_TYPE, mime.essence_str().to_string())], content))
}

pub async fn list_attachments(
    State(state): AppStateRef,
    Extension(caller): Extension<Caller>,
    Query(params): Query<ListParams>,
) -> ApiResult<Json<Vec<AttachmentMeta>>> {
    let project = target(&state, &caller, Scope::Read, params.project_id).await?;
    Ok(Json(attachments::list(&project, params.prefix.as_deref()).await?))
}

pub async fn delete_attachment(
    State(state): AppStateRef,
    Extension(caller): Extension<Caller>,
    Path(path): Path<String>,
    Query(param): Query<ProjectParam>,
    body: Bytes,
) -> ApiResult<StatusCode> {
    let project = target(&state, &caller, Scope::Write, param.project_id.or(body_project_id(&body)?)).await?;
    if attachments::delete(&project, &path).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(Error::NotFound("attachment not found".into()).into())
    }
}

// ---------------------------------------------------------------------------------------------
// Sources
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct DeletedChunks {
    pub deleted_chunks: usize,
}

/// Remove a source file's chunks (or a folder's) from the index; the files are untouched, so
/// the next change to them or the next re-index brings them back (the vault is the source of truth).
pub async fn delete_source(
    State(state): AppStateRef,
    Extension(caller): Extension<Caller>,
    Path(path): Path<String>,
    Query(param): Query<ProjectParam>,
    body: Bytes,
) -> ApiResult<Json<DeletedChunks>> {
    let project = target(&state, &caller, Scope::Write, param.project_id.or(body_project_id(&body)?)).await?;
    let rel = crate::paths::clean_relative(&path)?;
    let deleted_chunks = state.queue.run(IngestJob::Remove { project_id: project.id, path: rel }).await?;
    Ok(Json(DeletedChunks { deleted_chunks }))
}

// ---------------------------------------------------------------------------------------------
// Tasks
// ---------------------------------------------------------------------------------------------

/// Task list filters. List parameters accept repeated keys (`project_ids=a&project_ids=b`),
/// the `project_ids[]=` form, or comma-separated values.
#[derive(Debug, Default, Deserialize)]
pub struct TaskQuery {
    #[serde(default, alias = "project_ids[]", alias = "project_id")]
    pub project_ids: Vec<String>,
    pub assignee_type: Option<AssigneeType>,
    pub assignee_id: Option<String>,
    pub status: Option<TaskStatus>,
    #[serde(default, alias = "tags[]", alias = "tag")]
    pub tags: Vec<String>,
    pub since: Option<DateTime<Utc>>,
    pub since_id: Option<String>,
    pub limit: Option<usize>,
    pub offset: Option<usize>,
}

/// A task the caller may access; tasks of other projects are reported as not found.
async fn load_task(state: &AppState, caller: &Caller, scope: Scope, id: &str) -> Result<Task, Error> {
    caller.require(scope)?;
    match state.tasks.get(id).await? {
        Some(task) if caller.can_access(&task.project_id) => {
            tracing::Span::current().record("project_id", task.project_id.as_str());
            Ok(task)
        }
        _ => Err(Error::NotFound("task not found".into())),
    }
}

pub async fn create_task(
    State(state): AppStateRef,
    Extension(caller): Extension<Caller>,
    Json(mut request): Json<CreateTaskRequest>,
) -> ApiResult<(StatusCode, Json<Task>)> {
    let project = target(&state, &caller, Scope::Write, Some(request.project_id.clone())).await?;
    request.project_id = project.id;
    Ok((StatusCode::CREATED, Json(state.tasks.create(request).await?)))
}

/// List / poll tasks. Agents poll with `?assignee_type=agent&assignee_id=X&since=<updated_at>&since_id=<id>`
/// of the last task received; with `since`, results are ordered oldest change first.
pub async fn list_tasks(
    State(state): AppStateRef,
    Extension(caller): Extension<Caller>,
    MultiQuery(query): MultiQuery<TaskQuery>,
) -> ApiResult<Json<Vec<Task>>> {
    caller.require(Scope::Read)?;
    let requested =
        if query.project_ids.is_empty() { None } else { Some(resolve_project_ids(&state, &query.project_ids).await?) };
    let filters = TaskFilters {
        project_ids: caller.project_scope(requested)?,
        assignee_type: query.assignee_type,
        assignee_id: query.assignee_id,
        status: query.status,
        tags: query.tags.iter().flat_map(|t| t.split(',')).map(str::trim).filter(|t| !t.is_empty()).map(String::from).collect(),
        since: query.since,
        since_id: query.since_id,
        limit: query.limit.unwrap_or(50).clamp(1, 500),
        offset: query.offset.unwrap_or(0),
    };
    Ok(Json(state.tasks.list(&filters).await?))
}

pub async fn get_task(
    State(state): AppStateRef,
    Extension(caller): Extension<Caller>,
    Path(id): Path<String>,
) -> ApiResult<Json<Task>> {
    Ok(Json(load_task(&state, &caller, Scope::Read, &id).await?))
}

pub async fn update_task(
    State(state): AppStateRef,
    Extension(caller): Extension<Caller>,
    Path(id): Path<String>,
    Json(request): Json<UpdateTaskRequest>,
) -> ApiResult<Json<Task>> {
    let task = load_task(&state, &caller, Scope::Write, &id).await?;
    Ok(Json(state.tasks.update(task, request).await?))
}

pub async fn delete_task(
    State(state): AppStateRef,
    Extension(caller): Extension<Caller>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let task = load_task(&state, &caller, Scope::Write, &id).await?;
    state.tasks.delete(&task.id).await?;
    Ok(StatusCode::NO_CONTENT)
}

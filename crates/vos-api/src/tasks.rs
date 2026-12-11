//! Task tracker (human + agent tasks).

use chrono::Utc;
use sqlx::types::Json;
use sqlx::{QueryBuilder, Sqlite, SqlitePool};
use vos_core::{CreateTaskRequest, Error, Result, Task, TaskFilters, TaskStatus, UpdateTaskRequest, new_id};

#[derive(Clone)]
pub struct Tasks {
    pool: SqlitePool,
}

impl Tasks {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    /// `request.project_id` must already be a resolved project id.
    pub async fn create(&self, request: CreateTaskRequest) -> Result<Task> {
        let status = request.status.unwrap_or(TaskStatus::Open);
        let now = Utc::now();
        let task = Task {
            id: new_id(),
            project_id: request.project_id,
            title: clean_title(&request.title)?,
            description: request.description,
            status,
            priority: check_priority(request.priority.unwrap_or(3))?,
            assignee_type: request.assignee_type,
            assignee_id: request.assignee_id,
            due_date: request.due_date,
            tags: request.tags.map(clean_tags),
            metadata: request.metadata.map(Json),
            created_at: now,
            updated_at: now,
            completed_at: (status == TaskStatus::Done).then_some(now),
        };
        check_assignee(&task)?;
        sqlx::query(
            "INSERT INTO tasks (id, project_id, title, description, status, priority, assignee_type, assignee_id,
                                due_date, tags, metadata, created_at, updated_at, completed_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&task.id)
        .bind(&task.project_id)
        .bind(&task.title)
        .bind(&task.description)
        .bind(task.status)
        .bind(task.priority)
        .bind(task.assignee_type)
        .bind(&task.assignee_id)
        .bind(task.due_date)
        .bind(&task.tags)
        .bind(&task.metadata)
        .bind(task.created_at)
        .bind(task.updated_at)
        .bind(task.completed_at)
        .execute(&self.pool)
        .await?;
        Ok(task)
    }

    pub async fn get(&self, id: &str) -> Result<Option<Task>> {
        Ok(sqlx::query_as("SELECT * FROM tasks WHERE id = ?").bind(id).fetch_optional(&self.pool).await?)
    }

    /// Apply a PATCH: absent fields are kept, `null` clears nullable ones.
    pub async fn update(&self, mut task: Task, request: UpdateTaskRequest) -> Result<Task> {
        if let Some(title) = request.title {
            task.title = clean_title(&title)?;
        }
        if let Some(priority) = request.priority {
            task.priority = check_priority(priority)?;
        }
        if let Some(v) = request.description {
            task.description = v;
        }
        if let Some(v) = request.assignee_type {
            task.assignee_type = v;
        }
        if let Some(v) = request.assignee_id {
            task.assignee_id = v;
        }
        if let Some(v) = request.due_date {
            task.due_date = v;
        }
        if let Some(v) = request.tags {
            task.tags = v.map(clean_tags);
        }
        if let Some(v) = request.metadata {
            task.metadata = v.map(Json);
        }
        check_assignee(&task)?;
        let now = Utc::now();
        if let Some(status) = request.status {
            match (task.status == TaskStatus::Done, status == TaskStatus::Done) {
                (false, true) => task.completed_at = Some(now),
                (true, false) => task.completed_at = None,
                _ => {}
            }
            task.status = status;
        }
        task.updated_at = now;
        sqlx::query(
            "UPDATE tasks SET title = ?, description = ?, status = ?, priority = ?, assignee_type = ?, assignee_id = ?,
                              due_date = ?, tags = ?, metadata = ?, updated_at = ?, completed_at = ?
             WHERE id = ?",
        )
        .bind(&task.title)
        .bind(&task.description)
        .bind(task.status)
        .bind(task.priority)
        .bind(task.assignee_type)
        .bind(&task.assignee_id)
        .bind(task.due_date)
        .bind(&task.tags)
        .bind(&task.metadata)
        .bind(task.updated_at)
        .bind(task.completed_at)
        .bind(&task.id)
        .execute(&self.pool)
        .await?;
        Ok(task)
    }

    pub async fn delete(&self, id: &str) -> Result<bool> {
        Ok(sqlx::query("DELETE FROM tasks WHERE id = ?").bind(id).execute(&self.pool).await?.rows_affected() > 0)
    }

    /// Without `since`: newest change first. With `since` (polling): changes after the cursor
    /// `(since, since_id)`, oldest first, so a client resumes from its last task without gaps
    /// even when several tasks share an `updated_at`.
    pub async fn list(&self, f: &TaskFilters) -> Result<Vec<Task>> {
        let mut qb = QueryBuilder::<Sqlite>::new("SELECT * FROM tasks WHERE 1=1");
        if let Some(ids) = &f.project_ids {
            qb.push(" AND project_id IN (");
            let mut sep = qb.separated(", ");
            for id in ids {
                sep.push_bind(id.clone());
            }
            if ids.is_empty() {
                sep.push("NULL");
            }
            qb.push(")");
        }
        if let Some(t) = f.assignee_type {
            qb.push(" AND assignee_type = ").push_bind(t);
        }
        if let Some(id) = &f.assignee_id {
            qb.push(" AND assignee_id = ").push_bind(id.clone());
        }
        if let Some(s) = f.status {
            qb.push(" AND status = ").push_bind(s);
        }
        for tag in &f.tags {
            qb.push(" AND EXISTS (SELECT 1 FROM json_each(tasks.tags) WHERE json_each.value = ").push_bind(tag.clone()).push(")");
        }
        match (f.since, &f.since_id) {
            (Some(since), Some(since_id)) => {
                qb.push(" AND (updated_at > ").push_bind(since);
                qb.push(" OR (updated_at = ").push_bind(since).push(" AND id > ").push_bind(since_id.clone()).push("))");
            }
            (Some(since), None) => {
                qb.push(" AND updated_at > ").push_bind(since);
            }
            (None, _) => {}
        }
        qb.push(if f.since.is_some() { " ORDER BY updated_at ASC, id ASC" } else { " ORDER BY updated_at DESC, id DESC" });
        qb.push(" LIMIT ").push_bind(f.limit as i64).push(" OFFSET ").push_bind(f.offset as i64);
        Ok(qb.build_query_as().fetch_all(&self.pool).await?)
    }
}

fn clean_title(title: &str) -> Result<String> {
    let title = title.trim();
    if title.is_empty() {
        return Err(Error::Validation("title must not be empty".into()));
    }
    Ok(title.to_string())
}

fn check_priority(p: i32) -> Result<i32> {
    if (1..=4).contains(&p) { Ok(p) } else { Err(Error::Validation("priority must be between 1 and 4".into())) }
}

fn check_assignee(task: &Task) -> Result<()> {
    match (&task.assignee_type, &task.assignee_id) {
        (None, Some(_)) => Err(Error::Validation("assignee_type is required when assignee_id is set".into())),
        (_, Some(id)) if id.trim().is_empty() => Err(Error::Validation("assignee_id must not be empty".into())),
        _ => Ok(()),
    }
}

fn clean_tags(tags: Vec<String>) -> Json<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for tag in tags {
        let tag = tag.trim().trim_start_matches('#').to_string();
        if !tag.is_empty() && !out.contains(&tag) {
            out.push(tag);
        }
    }
    Json(out)
}

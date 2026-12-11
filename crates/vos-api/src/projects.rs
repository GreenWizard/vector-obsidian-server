//! Projects: one vault folder each, inside `vault.root`.

use std::path::{Component, Path, PathBuf};

use chrono::Utc;
use sqlx::SqlitePool;
use vos_core::{CreateProjectRequest, Error, Project, Result, new_id};

#[derive(Clone)]
pub struct Projects {
    pool: SqlitePool,
    vault_root: PathBuf,
}

impl Projects {
    pub fn new(pool: SqlitePool, vault_root: PathBuf) -> Self {
        Self { pool, vault_root }
    }

    /// Find a project by id or by name.
    pub async fn find(&self, id_or_name: &str) -> Result<Option<Project>> {
        Ok(sqlx::query_as("SELECT * FROM projects WHERE id = ?1 OR name = ?1 ORDER BY id = ?1 DESC LIMIT 1")
            .bind(id_or_name)
            .fetch_optional(&self.pool)
            .await?)
    }

    /// Like [`Projects::find`], but a missing project is an error.
    pub async fn get(&self, id_or_name: &str) -> Result<Project> {
        self.find(id_or_name).await?.ok_or_else(|| Error::NotFound(format!("project '{id_or_name}' not found")))
    }

    pub async fn list(&self) -> Result<Vec<Project>> {
        Ok(sqlx::query_as("SELECT * FROM projects ORDER BY name").fetch_all(&self.pool).await?)
    }

    /// Create a project; its folder is created if missing.
    pub async fn create(&self, request: CreateProjectRequest) -> Result<Project> {
        let name = request.name.trim().to_string();
        validate_name(&name)?;
        if self.find(&name).await?.is_some() {
            return Err(Error::Conflict(format!("project '{name}' already exists")));
        }
        let vault_path = self.prepare_folder(&name, request.vault_path.as_deref()).await?;
        let taken: Option<String> = sqlx::query_scalar("SELECT name FROM projects WHERE vault_path = ?")
            .bind(&vault_path)
            .fetch_optional(&self.pool)
            .await?;
        if let Some(other) = taken {
            return Err(Error::Conflict(format!("folder {vault_path} already belongs to project '{other}'")));
        }
        let now = Utc::now();
        let project = Project {
            id: new_id(),
            name,
            description: request.description.filter(|d| !d.trim().is_empty()),
            vault_path,
            created_at: now,
            updated_at: now,
        };
        sqlx::query("INSERT INTO projects (id, name, description, vault_path, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?)")
            .bind(&project.id)
            .bind(&project.name)
            .bind(&project.description)
            .bind(&project.vault_path)
            .bind(project.created_at)
            .bind(project.updated_at)
            .execute(&self.pool)
            .await?;
        Ok(project)
    }

    /// Delete a project's index, links and tasks (cascade). Vault files are left untouched.
    pub async fn delete(&self, id: &str) -> Result<bool> {
        Ok(sqlx::query("DELETE FROM projects WHERE id = ?").bind(id).execute(&self.pool).await?.rows_affected() > 0)
    }

    /// Validate the requested folder, create it, and return its canonical path.
    async fn prepare_folder(&self, name: &str, requested: Option<&str>) -> Result<String> {
        tokio::fs::create_dir_all(&self.vault_root).await?;
        let root = self.vault_root.canonicalize()?;
        let path = match requested.map(str::trim).filter(|p| !p.is_empty()) {
            Some(p) if Path::new(p).is_absolute() => PathBuf::from(p),
            Some(p) => root.join(crate::paths::clean_relative(p)?),
            None => root.join(name),
        };
        if path.components().any(|c| matches!(c, Component::ParentDir)) || !path.starts_with(&root) || path == root {
            return Err(Error::Validation(format!("vault_path must be a folder inside {}", root.display())));
        }
        tokio::fs::create_dir_all(&path).await?;
        let canonical = path.canonicalize()?;
        if !canonical.starts_with(&root) {
            return Err(Error::Validation("vault_path resolves outside the vault root".into()));
        }
        Ok(canonical.to_string_lossy().into_owned())
    }
}

fn validate_name(name: &str) -> Result<()> {
    let ok = name.len() <= 64
        && name.chars().next().is_some_and(char::is_alphanumeric)
        && name.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if ok {
        Ok(())
    } else {
        Err(Error::Validation(
            "project name must be 1-64 chars: letters, digits, '-', '_', '.' (starting with a letter or digit)".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_names() {
        assert!(validate_name("my-proj_1.x").is_ok());
        assert!(validate_name("проект").is_ok());
        for bad in ["", "-x", ".hidden", "a/b", "a b", &"x".repeat(65)] {
            assert!(validate_name(bad).is_err(), "{bad:?}");
        }
    }
}

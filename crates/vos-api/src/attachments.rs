//! Attachments: binary files under `{project}/attachments/`. Not indexed.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use vos_core::{AttachmentMeta, Error, Project, Result};

use crate::paths::{clean_relative, resolve_inside};

/// Resolve a path given relative to `attachments/` (a leading `attachments/` is accepted).
fn locate(project: &Project, path: &str) -> Result<(String, PathBuf)> {
    let rel = clean_relative(path)?;
    let rel = rel.strip_prefix("attachments/").map(str::to_string).unwrap_or(rel);
    if rel == "attachments" {
        return Err(Error::Validation("attachment path must name a file".into()));
    }
    let root = Path::new(&project.vault_path).join("attachments");
    let full = resolve_inside(&root, &rel)?;
    Ok((rel, full))
}

fn meta(project: &Project, rel: String, m: &std::fs::Metadata) -> AttachmentMeta {
    AttachmentMeta {
        project_id: project.id.clone(),
        mime_type: mime_guess::from_path(&rel).first().map(|m| m.essence_str().to_string()),
        path: rel,
        size: m.len(),
        modified_at: m.modified().map(DateTime::<Utc>::from).unwrap_or_else(|_| Utc::now()),
    }
}

/// Store an attachment. An existing file is replaced only with `overwrite` (else 409).
pub async fn upload(project: &Project, path: &str, content: &[u8], overwrite: bool) -> Result<AttachmentMeta> {
    let (rel, full) = locate(project, path)?;
    if let Some(parent) = full.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    if !overwrite && tokio::fs::try_exists(&full).await? {
        return Err(Error::Conflict(format!("attachment {rel} already exists; pass overwrite=true to replace it")));
    }
    let tmp = full.with_file_name(format!(".{}.vos-tmp", full.file_name().and_then(|n| n.to_str()).unwrap_or("upload")));
    tokio::fs::write(&tmp, content).await?;
    tokio::fs::rename(&tmp, &full).await?;
    let m = tokio::fs::metadata(&full).await?;
    Ok(meta(project, rel, &m))
}

pub async fn download(project: &Project, path: &str) -> Result<Option<(String, Vec<u8>)>> {
    let (rel, full) = locate(project, path)?;
    match tokio::fs::read(&full).await {
        Ok(bytes) => Ok(Some((rel, bytes))),
        Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::IsADirectory) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub async fn delete(project: &Project, path: &str) -> Result<bool> {
    let (_, full) = locate(project, path)?;
    match tokio::fs::remove_file(&full).await {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// All attachments of a project (optionally below a path prefix), sorted by path.
pub async fn list(project: &Project, prefix: Option<&str>) -> Result<Vec<AttachmentMeta>> {
    let root = Path::new(&project.vault_path).join("attachments");
    let mut out = Vec::new();
    if !tokio::fs::try_exists(&root).await? {
        return Ok(out);
    }
    let mut stack = vec![root.clone()];
    while let Some(dir) = stack.pop() {
        let mut entries = tokio::fs::read_dir(&dir).await?;
        while let Some(entry) = entries.next_entry().await? {
            let path = entry.path();
            let Ok(rel) = path.strip_prefix(&root) else { continue };
            let rel = rel.to_string_lossy().replace('\\', "/");
            if rel.split('/').any(|c| c.starts_with('.')) {
                continue;
            }
            let m = entry.metadata().await?;
            if m.is_dir() {
                stack.push(path);
            } else if m.is_file() && prefix.is_none_or(|p| rel.starts_with(p)) {
                out.push(meta(project, rel, &m));
            }
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

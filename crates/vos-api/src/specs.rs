//! Specs: Markdown files in a project's vault folder, written through the API.
//!
//! Writes enforce the strict frontmatter schema (SPEC q5: `title` and `tags` required; `date`,
//! `aliases`, `status`, `project` optional; nothing else) and store YAML frontmatter, so files
//! stay Obsidian-compatible. A `template: <name>` key (or `template: "{{template: <name>}}"`)
//! on create starts the note from `templates/<name>.md`.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use tokio::io::AsyncWriteExt;
use vos_core::{Error, Project, Result, SpecResponse};
use vos_ingest::markdown;

use crate::paths::{clean_relative, resolve_inside};

/// The strict frontmatter schema.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Frontmatter {
    title: String,
    #[serde(deserialize_with = "string_or_list")]
    tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    date: Option<String>,
    #[serde(default, deserialize_with = "opt_string_or_list", skip_serializing_if = "Option::is_none")]
    aliases: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    project: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum OneOrMany {
    One(String),
    Many(Vec<String>),
}

fn string_or_list<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Vec<String>, D::Error> {
    Ok(match OneOrMany::deserialize(d)? {
        OneOrMany::One(s) => s.split([',', ' ']).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect(),
        OneOrMany::Many(v) => v.into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
    })
}

fn opt_string_or_list<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Option<Vec<String>>, D::Error> {
    string_or_list(d).map(Some)
}

/// Validate frontmatter against the strict schema; returns it normalised (lists, `#` stripped from tags).
fn validate_frontmatter(fm: Option<Value>) -> Result<Value> {
    let fm = fm.ok_or_else(|| Error::Validation("frontmatter with 'title' and 'tags' is required".into()))?;
    let mut parsed: Frontmatter =
        serde_json::from_value(fm).map_err(|e| Error::Validation(format!("frontmatter does not match the schema: {e}")))?;
    parsed.title = parsed.title.trim().to_string();
    parsed.tags = parsed.tags.iter().map(|t| t.trim_start_matches('#').to_string()).filter(|t| !t.is_empty()).collect();
    if parsed.title.is_empty() {
        return Err(Error::Validation("frontmatter 'title' must not be empty".into()));
    }
    if parsed.tags.is_empty() {
        return Err(Error::Validation("frontmatter 'tags' needs at least one tag".into()));
    }
    Ok(serde_json::to_value(parsed)?)
}

/// Validate a spec path: clean, relative, a `.md` file outside `attachments/` and hidden folders.
pub fn spec_path(path: &str) -> Result<String> {
    let rel = clean_relative(path)?;
    if !markdown::is_indexable(Path::new(&rel)) {
        return Err(Error::Validation("spec path must be a .md file outside attachments/ and hidden folders".into()));
    }
    Ok(rel)
}

fn locate(project: &Project, path: &str) -> Result<(String, PathBuf)> {
    let rel = spec_path(path)?;
    let full = resolve_inside(Path::new(&project.vault_path), &rel)?;
    Ok((rel, full))
}

/// Create a spec; 409 if the file exists.
pub async fn create(project: &Project, path: &str, content: &str, frontmatter: Option<Value>) -> Result<SpecResponse> {
    let (rel, full) = locate(project, path)?;
    let (embedded, mut body) = markdown::parse_document(content)?;
    let mut fm = frontmatter.or(embedded);
    if let Some(name) = fm.as_mut().and_then(|v| v.as_object_mut()).and_then(|o| o.remove("template")) {
        let (template_fm, template_body) = load_template(project, &name, fm.as_ref()).await?;
        fm = Some(merge(template_fm, fm));
        body = if body.trim().is_empty() { template_body } else { format!("{}\n\n{body}", template_body.trim_end()) };
    }
    let fm = validate_frontmatter(fm)?;
    write(&full, &fm, &body, true).await?;
    read(project, &rel, &full).await?.ok_or_else(|| Error::Internal("spec vanished after write".into()))
}

/// Update a spec's body and/or frontmatter; 404 if it does not exist.
pub async fn update(project: &Project, path: &str, content: Option<&str>, frontmatter: Option<Value>) -> Result<SpecResponse> {
    let (rel, full) = locate(project, path)?;
    let existing = read(project, &rel, &full).await?.ok_or_else(|| Error::NotFound(format!("spec {rel} not found")))?;
    let (body, embedded) = match content {
        Some(content) => {
            let (fm, body) = markdown::parse_document(content)?;
            (body, fm)
        }
        None => (existing.content, None),
    };
    let fm = validate_frontmatter(frontmatter.or(embedded).or(existing.frontmatter))?;
    write(&full, &fm, &body, false).await?;
    read(project, &rel, &full).await?.ok_or_else(|| Error::Internal("spec vanished after write".into()))
}

/// Delete a spec file. Returns whether it existed.
pub async fn delete(project: &Project, path: &str) -> Result<(String, bool)> {
    let (rel, full) = locate(project, path)?;
    match tokio::fs::remove_file(&full).await {
        Ok(()) => Ok((rel, true)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((rel, false)),
        Err(e) => Err(e.into()),
    }
}

pub async fn get(project: &Project, path: &str) -> Result<Option<SpecResponse>> {
    let (rel, full) = locate(project, path)?;
    read(project, &rel, &full).await
}

/// All notes of a project (optionally below a path prefix).
pub async fn list(project: &Project, prefix: Option<&str>) -> Result<Vec<SpecResponse>> {
    let root = PathBuf::from(&project.vault_path);
    let walk_root = root.clone();
    let files = tokio::task::spawn_blocking(move || vos_ingest::pipeline::list_markdown_files(&walk_root))
        .await
        .map_err(|e| Error::Internal(format!("directory walk failed: {e}")))??;
    let mut out = Vec::new();
    for rel in files.iter().filter(|r| prefix.is_none_or(|p| r.starts_with(p))) {
        if let Some(spec) = read(project, rel, &root.join(rel)).await? {
            out.push(spec);
        }
    }
    Ok(out)
}

async fn read(project: &Project, rel: &str, full: &Path) -> Result<Option<SpecResponse>> {
    let raw = match tokio::fs::read_to_string(full).await {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let (frontmatter, body) = match markdown::parse_document(&raw) {
        Ok(parsed) => parsed,
        Err(_) => (None, markdown::split_frontmatter(&raw).1.to_string()),
    };
    let meta = tokio::fs::metadata(full).await?;
    Ok(Some(SpecResponse {
        project_id: project.id.clone(),
        path: rel.to_string(),
        content: body,
        frontmatter,
        size: meta.len(),
        modified_at: meta.modified().map(DateTime::<Utc>::from).unwrap_or_else(|_| Utc::now()),
    }))
}

/// Write the document. New files are created exclusively; updates go through a temporary file
/// and a rename, so the watcher never reads a half-written note.
async fn write(full: &Path, frontmatter: &Value, body: &str, create_new: bool) -> Result<()> {
    let document = markdown::render_document(Some(frontmatter), body)?;
    if let Some(parent) = full.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let tmp = full.with_extension("md.vos-tmp");
    let mut file = tokio::fs::File::create(&tmp).await?;
    file.write_all(document.as_bytes()).await?;
    file.sync_all().await?;
    drop(file);
    if create_new {
        // hard_link fails if the target exists, which makes creation exclusive
        let linked = tokio::fs::hard_link(&tmp, full).await;
        let _ = tokio::fs::remove_file(&tmp).await;
        return match linked {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                Err(Error::Conflict("spec already exists; use PUT to update".into()))
            }
            Err(e) => Err(e.into()),
        };
    }
    tokio::fs::rename(&tmp, full).await?;
    Ok(())
}

/// Load `templates/<name>.md` and fill in `{{title}}`, `{{date}}` and `{{time}}`.
async fn load_template(project: &Project, name: &Value, fm: Option<&Value>) -> Result<(Option<Value>, String)> {
    let name = name.as_str().ok_or_else(|| Error::Validation("'template' must be a template name".into()))?;
    let name = name.trim();
    let name = name.strip_prefix("{{").and_then(|n| n.strip_suffix("}}")).map(str::trim).unwrap_or(name);
    let name = name.strip_prefix("template:").map(str::trim).unwrap_or(name);
    let name = name.strip_suffix(".md").unwrap_or(name);
    let rel = clean_relative(&format!("templates/{name}.md"))?;
    let full = resolve_inside(Path::new(&project.vault_path), &rel)?;
    let raw = match tokio::fs::read_to_string(&full).await {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(Error::Validation(format!("template '{name}' not found ({rel})")));
        }
        Err(e) => return Err(e.into()),
    };
    let title = fm.and_then(|f| f.get("title")).and_then(Value::as_str).unwrap_or_default();
    let now = chrono::Local::now();
    let fill = |s: &str| {
        s.replace("{{title}}", title)
            .replace("{{date}}", &now.format("%Y-%m-%d").to_string())
            .replace("{{time}}", &now.format("%H:%M").to_string())
    };
    let (template_fm, body) = markdown::parse_document(&fill(&raw))?;
    Ok((template_fm, body))
}

/// Shallow merge: keys of `overrides` win over `base`.
fn merge(base: Option<Value>, overrides: Option<Value>) -> Value {
    let mut merged = base.and_then(|b| b.as_object().cloned()).unwrap_or_default();
    if let Some(Value::Object(o)) = overrides {
        merged.extend(o);
    }
    Value::Object(merged)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn strict_frontmatter() {
        let ok = validate_frontmatter(Some(json!({"title": " T ", "tags": "a, #b", "aliases": "x"}))).unwrap();
        assert_eq!(ok, json!({"title": "T", "tags": ["a", "b"], "aliases": ["x"]}));
        for bad in [
            json!({"tags": ["a"]}),
            json!({"title": "T"}),
            json!({"title": "T", "tags": []}),
            json!({"title": "", "tags": ["a"]}),
            json!({"title": "T", "tags": ["a"], "cssclass": "wide"}),
        ] {
            assert!(validate_frontmatter(Some(bad.clone())).is_err(), "{bad}");
        }
        assert!(validate_frontmatter(None).is_err());
    }
}

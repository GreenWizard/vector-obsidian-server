//! Safe resolution of client-supplied vault-relative paths.

use std::path::{Component, Path, PathBuf};
use vos_core::{Error, Result};

/// Validate a client-supplied relative path: no absolute paths, `..`, empty or hidden
/// components (`.obsidian/`, dotfiles). Returns the normalised `/`-separated form.
pub fn clean_relative(path: &str) -> Result<String> {
    let trimmed = path.trim().trim_start_matches("./");
    if trimmed.is_empty() {
        return Err(Error::Validation("path is required".into()));
    }
    if trimmed.contains('\0') || trimmed.contains('\\') {
        return Err(Error::Validation("path contains invalid characters".into()));
    }
    let p = Path::new(trimmed);
    let mut parts = Vec::new();
    for c in p.components() {
        match c {
            Component::Normal(name) => {
                let name = name.to_str().ok_or_else(|| Error::Validation("path must be UTF-8".into()))?;
                if name.starts_with('.') {
                    return Err(Error::Validation(format!("hidden path component '{name}' is not allowed")));
                }
                parts.push(name);
            }
            Component::CurDir => {}
            _ => return Err(Error::Validation("path must be relative and stay inside the project".into())),
        }
    }
    if parts.is_empty() {
        return Err(Error::Validation("path is required".into()));
    }
    Ok(parts.join("/"))
}

/// Join `rel` (already cleaned) onto `root` and make sure the result — after resolving
/// symlinks of existing ancestors — is still inside `root`. Neither needs to exist yet.
pub fn resolve_inside(root: &Path, rel: &str) -> Result<PathBuf> {
    let candidate = root.join(rel);
    if !real_path(&candidate).starts_with(real_path(root)) {
        return Err(Error::Forbidden("path escapes the project folder".into()));
    }
    Ok(candidate)
}

/// Canonical form of `path`'s nearest existing ancestor, with the missing remainder appended.
fn real_path(path: &Path) -> PathBuf {
    let mut existing = path;
    let mut missing = Vec::new();
    while !existing.exists() {
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) => {
                missing.push(name.to_os_string());
                existing = parent;
            }
            _ => break,
        }
    }
    let mut real = existing.canonicalize().unwrap_or_else(|_| existing.to_path_buf());
    real.extend(missing.iter().rev());
    real
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_paths() {
        assert_eq!(clean_relative("notes/a.md").unwrap(), "notes/a.md");
        assert_eq!(clean_relative("./notes//a.md").unwrap(), "notes/a.md");
        for bad in ["", "/etc/passwd", "../x.md", "notes/../../x.md", ".obsidian/app.json", "a/.git/x", "a\\b.md"] {
            assert!(clean_relative(bad).is_err(), "{bad:?} should be rejected");
        }
    }

    #[test]
    fn rejects_symlink_escape() {
        let vault = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(outside.path(), vault.path().join("link")).unwrap();
        #[cfg(unix)]
        assert!(resolve_inside(vault.path(), "link/x.md").is_err());
        assert!(resolve_inside(vault.path(), "notes/new.md").is_ok());
        // a root that does not exist yet (e.g. attachments/ before the first upload)
        assert!(resolve_inside(&vault.path().join("attachments"), "x.png").is_ok());
    }
}

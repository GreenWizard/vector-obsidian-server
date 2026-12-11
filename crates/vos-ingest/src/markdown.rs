//! Obsidian Markdown helpers: YAML frontmatter (Properties), inline `#tags`, indexable paths.

use regex::Regex;
use std::path::{Component, Path};
use std::sync::LazyLock;
use vos_core::{Error, Result};

static INLINE_TAG: LazyLock<Regex> = LazyLock::new(|| {
    // `#tag`, `#nested/tag`, `#тег` — must follow start/whitespace/punctuation and start with a letter or `_`
    // (so `#123` and `# Heading` are not tags).
    Regex::new(r"(?:^|[\s(\[,;])#([\p{L}_][\p{L}\p{N}_/\-]*)").expect("valid regex")
});

// A fenced block, closed or running to the end of the text.
static FENCED_CODE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?ms)^[ \t]*(```|~~~).*?(?:^[ \t]*(?:```|~~~)[ \t]*$|\z)").expect("valid regex"));

static INLINE_CODE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"`[^`\n]+`").expect("valid regex"));

// `[[target]]`, `[[target#Heading]]`, `[[target|alias]]`, `[[#Heading]]`, `![[embed.png]]`.
static WIKILINK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(!?)\[\[([^\[\]|#\n]*)(?:#([^\[\]|\n]+))?(?:\|([^\[\]\n]+))?\]\]").expect("valid regex")
});

/// Split a document into `(raw YAML frontmatter, body)`.
///
/// Frontmatter is recognised only when the very first line is `---` and a later line is
/// exactly `---` (or `...`), as Obsidian does.
pub fn split_frontmatter(content: &str) -> (Option<&str>, &str) {
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    let Some(rest) = content.strip_prefix("---") else {
        return (None, content);
    };
    let Some(rest) = rest.strip_prefix("\r\n").or_else(|| rest.strip_prefix('\n')) else {
        return (None, content);
    };
    let mut offset = 0;
    for line in rest.split_inclusive('\n') {
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed == "---" || trimmed == "..." {
            let yaml = &rest[..offset];
            let body = &rest[offset + line.len()..];
            return (Some(yaml), body.trim_start_matches(['\r', '\n']));
        }
        offset += line.len();
    }
    (None, content)
}

/// Parse YAML frontmatter into JSON. Empty frontmatter yields an empty object.
pub fn parse_yaml(yaml: &str) -> Result<serde_json::Value> {
    if yaml.trim().is_empty() {
        return Ok(serde_json::Value::Object(Default::default()));
    }
    let value: serde_json::Value =
        serde_yaml_ng::from_str(yaml).map_err(|e| Error::Validation(format!("invalid frontmatter YAML: {e}")))?;
    match value {
        serde_json::Value::Object(_) => Ok(value),
        serde_json::Value::Null => Ok(serde_json::Value::Object(Default::default())),
        _ => Err(Error::Validation("frontmatter must be a YAML mapping".into())),
    }
}

/// Parse a document into `(frontmatter as JSON, body)`.
pub fn parse_document(content: &str) -> Result<(Option<serde_json::Value>, String)> {
    let (yaml, body) = split_frontmatter(content);
    let fm = yaml.map(parse_yaml).transpose()?;
    Ok((fm, body.to_string()))
}

/// Render a document from frontmatter (written as YAML) and body.
pub fn render_document(frontmatter: Option<&serde_json::Value>, body: &str) -> Result<String> {
    let mut out = String::new();
    if let Some(fm) = frontmatter {
        let yaml = serde_yaml_ng::to_string(fm).map_err(|e| Error::Internal(format!("YAML encode failed: {e}")))?;
        out.push_str("---\n");
        out.push_str(&yaml);
        if !yaml.ends_with('\n') {
            out.push('\n');
        }
        out.push_str("---\n\n");
    }
    out.push_str(body);
    Ok(out)
}

/// Read a string-or-list frontmatter field (`tags: a` / `tags: [a, b]` / `tags:\n - a`).
pub fn string_list(fm: &serde_json::Value, key: &str) -> Vec<String> {
    match fm.get(key) {
        Some(serde_json::Value::String(s)) => s
            .split([',', ' '])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect(),
        Some(serde_json::Value::Array(items)) => items
            .iter()
            .filter_map(|v| match v {
                serde_json::Value::String(s) => Some(s.trim().to_string()),
                serde_json::Value::Number(n) => Some(n.to_string()),
                _ => None,
            })
            .filter(|s| !s.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

/// Normalised frontmatter tags (leading `#` removed).
pub fn frontmatter_tags(fm: &serde_json::Value) -> Vec<String> {
    string_list(fm, "tags")
        .into_iter()
        .map(|t| t.trim_start_matches('#').to_string())
        .filter(|t| !t.is_empty())
        .collect()
}

/// Text with fenced code blocks and inline code spans removed (tags and links there are not real).
pub fn strip_code(text: &str) -> String {
    let without_blocks = FENCED_CODE.replace_all(text, "");
    INLINE_CODE.replace_all(&without_blocks, "").into_owned()
}

/// Extract inline `#tags` from Markdown text, ignoring code.
pub fn inline_tags(text: &str) -> Vec<String> {
    let mut tags: Vec<String> = INLINE_TAG
        .captures_iter(&strip_code(text))
        .map(|c| c[1].trim_end_matches(['/', '-']).to_string())
        .filter(|t| !t.is_empty())
        .collect();
    dedup_preserving_order(&mut tags);
    tags
}

/// A wikilink or embed as written in a note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wikilink {
    /// `note`, `folder/note`, `image.png`; for `[[#Heading]]` the linking note itself.
    pub target: String,
    pub heading: Option<String>,
    pub alias: Option<String>,
    pub embed: bool,
}

/// Extract wikilinks and embeds from Markdown text, ignoring code. `self_path` is the
/// vault-relative path of the note, the target of same-note links like `[[#Heading]]`.
pub fn wikilinks(text: &str, self_path: &str) -> Vec<Wikilink> {
    let clean = |m: Option<regex::Match<'_>>| m.map(|m| m.as_str().trim().to_string()).filter(|s| !s.is_empty());
    WIKILINK
        .captures_iter(&strip_code(text))
        .filter_map(|c| {
            let heading = clean(c.get(3));
            let target = match clean(c.get(2)) {
                Some(t) => t,
                None if heading.is_some() => self_path.to_string(),
                None => return None,
            };
            Some(Wikilink { target, heading, alias: clean(c.get(4)), embed: &c[1] == "!" })
        })
        .collect()
}

/// Remove duplicates while keeping first occurrences in order.
pub fn dedup_preserving_order(items: &mut Vec<String>) {
    let mut seen = std::collections::HashSet::new();
    items.retain(|t| seen.insert(t.clone()));
}

/// Whether a vault-relative path should be indexed: a `.md` file outside hidden folders
/// (`.obsidian/`, `.trash/`, `.git/` …) and outside `attachments/`.
pub fn is_indexable(relative: &Path) -> bool {
    if relative.extension().and_then(|e| e.to_str()) != Some("md") {
        return false;
    }
    is_watchable_dir(relative.parent().unwrap_or(Path::new("")))
        && !relative
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with('.'))
}

/// Whether a vault-relative directory may contain indexable notes.
pub fn is_watchable_dir(relative: &Path) -> bool {
    let mut components = relative.components().peekable();
    if let Some(Component::Normal(first)) = components.peek() {
        if first.to_str() == Some("attachments") {
            return false;
        }
    }
    relative.components().all(|c| match c {
        Component::Normal(name) => !name.to_str().is_some_and(|n| n.starts_with('.')),
        Component::CurDir => true,
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_frontmatter() {
        let doc = "---\ntitle: Test\ntags: [a, b]\n---\n\nBody text";
        let (yaml, body) = split_frontmatter(doc);
        assert_eq!(yaml, Some("title: Test\ntags: [a, b]\n"));
        assert_eq!(body, "Body text");
    }

    #[test]
    fn no_frontmatter_when_not_first_line() {
        let doc = "Intro\n---\ntitle: x\n---\n";
        assert_eq!(split_frontmatter(doc).0, None);
        // a horizontal rule inside the body is not frontmatter
        let doc = "# Title\n\n---\n\ntext";
        assert_eq!(split_frontmatter(doc).0, None);
    }

    #[test]
    fn unterminated_frontmatter_is_body() {
        let doc = "---\ntitle: x\nno end";
        let (yaml, body) = split_frontmatter(doc);
        assert!(yaml.is_none());
        assert_eq!(body, doc);
    }

    #[test]
    fn parses_yaml_to_json_and_back() {
        let (fm, body) = parse_document("---\ntitle: Заметка\ntags:\n  - rust\n  - '#db'\naliases: [n1]\n---\nHello").unwrap();
        let fm = fm.unwrap();
        assert_eq!(fm["title"], "Заметка");
        assert_eq!(frontmatter_tags(&fm), vec!["rust", "db"]);
        assert_eq!(string_list(&fm, "aliases"), vec!["n1"]);
        assert_eq!(body, "Hello");

        let rendered = render_document(Some(&fm), "Hello").unwrap();
        let (fm2, body2) = parse_document(&rendered).unwrap();
        assert_eq!(fm2.unwrap(), fm);
        assert_eq!(body2, "Hello");
    }

    #[test]
    fn rejects_non_mapping_frontmatter() {
        assert!(parse_yaml("- a\n- b").is_err());
    }

    #[test]
    fn extracts_inline_tags() {
        let text = "# Heading\nSome #rust and #db/sqlite, (#тег) but not #123 or a#b.\n```\n#not-a-tag\n```\n#rust again";
        assert_eq!(inline_tags(text), vec!["rust", "db/sqlite", "тег"]);
        // inline code and an unclosed fence are code too
        assert!(inline_tags("use `#define` here\n```c\n#include <x>").is_empty());
    }

    #[test]
    fn extracts_wikilinks_and_embeds() {
        let text = "See [[notes/a]], [[b#Setup|the setup]], [[#Local]] and ![[img.png]].\n`[[not/a/link]]`\n```\n[[nor/this]]\n```";
        let links = wikilinks(text, "daily/today.md");
        let got: Vec<(&str, Option<&str>, Option<&str>, bool)> =
            links.iter().map(|l| (l.target.as_str(), l.heading.as_deref(), l.alias.as_deref(), l.embed)).collect();
        assert_eq!(
            got,
            vec![
                ("notes/a", None, None, false),
                ("b", Some("Setup"), Some("the setup"), false),
                ("daily/today.md", Some("Local"), None, false),
                ("img.png", None, None, true),
            ]
        );
        assert!(wikilinks("[[]] and [[|x]]", "a.md").is_empty());
    }

    #[test]
    fn indexable_paths() {
        assert!(is_indexable(Path::new("notes/a.md")));
        assert!(is_indexable(Path::new("daily/2026-01-01.md")));
        assert!(is_indexable(Path::new("templates/t.md")));
        assert!(!is_indexable(Path::new(".obsidian/workspace.md")));
        assert!(!is_indexable(Path::new("notes/.hidden.md")));
        assert!(!is_indexable(Path::new("canvas/board.canvas")));
        assert!(!is_indexable(Path::new("attachments/readme.md")));
        assert!(!is_indexable(Path::new("../escape.md")));
    }
}

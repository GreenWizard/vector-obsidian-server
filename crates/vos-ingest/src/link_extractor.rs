//! Wikilink extractor for Markdown.

use vos_core::{ExtractedLink, LinkExtractor, Result, Error};
use pulldown_cmark::{Event, Parser, Options};
use regex::Regex;

/// Wikilink extractor using regex on raw markdown.
pub struct WikilinkExtractor {
    wikilink_regex: Regex,
}

impl WikilinkExtractor {
    pub fn new() -> Result<Self> {
        // Matches [[target]] or [[target|alias]] or [[target#heading]] or [[target#heading|alias]]
        let regex = Regex::new(
            r#"\[\[([^\]|#]+)(?:#([^\]|]+))?(?:\|([^\]]+))?\]\]"#
        ).map_err(|e| Error::Ingestion(format!("Invalid regex: {e}")))?;

        Ok(Self { wikilink_regex: regex })
    }
}

impl Default for WikilinkExtractor {
    fn default() -> Self {
        Self::new().expect("Failed to create WikilinkExtractor")
    }
}

impl LinkExtractor for WikilinkExtractor {
    fn extract_links(&self, markdown: &str, _source_path: &str) -> Vec<ExtractedLink> {
        let mut links = Vec::new();

        for (chunk_idx, line) in markdown.lines().enumerate() {
            for captures in self.wikilink_regex.captures_iter(line) {
                let target_path = captures.get(1).map(|m| m.as_str().to_string()).unwrap_or_default();
                let target_heading = captures.get(2).map(|m| format!("## {}", m.as_str()));
                let link_text = captures.get(3).map(|m| m.as_str().to_string());

                links.push(ExtractedLink {
                    target_path,
                    target_heading,
                    link_text,
                    source_chunk_idx: chunk_idx as i32,
                });
            }
        }

        links
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_simple_wikilink() {
        let extractor = WikilinkExtractor::new().unwrap();
        let markdown = "See [[target]] for more.";
        let links = extractor.extract_links(markdown, "test.md");

        assert_eq!(links.len(), 1);
        assert_eq!(links[0].target_path, "target");
        assert_eq!(links[0].target_heading, None);
        assert_eq!(links[0].link_text, None);
    }

    #[test]
    fn test_extract_wikilink_with_heading() {
        let extractor = WikilinkExtractor::new().unwrap();
        let markdown = "See [[target#heading]] for more.";
        let links = extractor.extract_links(markdown, "test.md");

        assert_eq!(links.len(), 1);
        assert_eq!(links[0].target_path, "target");
        assert_eq!(links[0].target_heading, Some("## heading".to_string()));
    }

    #[test]
    fn test_extract_wikilink_with_alias() {
        let extractor = WikilinkExtractor::new().unwrap();
        let markdown = "See [[target|alias]] for more.";
        let links = extractor.extract_links(markdown, "test.md");

        assert_eq!(links.len(), 1);
        assert_eq!(links[0].target_path, "target");
        assert_eq!(links[0].link_text, Some("alias".to_string()));
    }

    #[test]
    fn test_extract_wikilink_with_heading_and_alias() {
        let extractor = WikilinkExtractor::new().unwrap();
        let markdown = "See [[target#heading|alias]] for more.";
        let links = extractor.extract_links(markdown, "test.md");

        assert_eq!(links.len(), 1);
        assert_eq!(links[0].target_path, "target");
        assert_eq!(links[0].target_heading, Some("## heading".to_string()));
        assert_eq!(links[0].link_text, Some("alias".to_string()));
    }

    #[test]
    fn test_extract_multiple_wikilinks() {
        let extractor = WikilinkExtractor::new().unwrap();
        let markdown = "See [[link1]] and [[link2]] and [[link3]].";
        let links = extractor.extract_links(markdown, "test.md");

        assert_eq!(links.len(), 3);
    }
}
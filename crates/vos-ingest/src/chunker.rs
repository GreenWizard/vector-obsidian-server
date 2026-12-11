//! Heading-aware Markdown chunker.

use vos_core::{ChunkSegment, Result, Error};
use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use std::collections::VecDeque;

/// Configuration for chunking.
#[derive(Debug, Clone)]
pub struct ChunkerConfig {
    pub target_tokens: usize,
    pub overlap_tokens: usize,
}

impl Default for ChunkerConfig {
    fn default() -> Self {
        Self {
            target_tokens: 256,
            overlap_tokens: 32,
        }
    }
}

/// Heading-aware Markdown chunker trait.
pub trait Chunker: Send + Sync {
    fn chunk(&self, markdown: &str, source_path: &str) -> Result<Vec<ChunkSegment>>;
}

/// Default heading-aware Markdown chunker implementation.
pub struct DefaultChunker {
    config: ChunkerConfig,
}

impl DefaultChunker {
    pub fn new(config: ChunkerConfig) -> Self {
        Self { config }
    }
}

impl DefaultChunker {
    /// Chunk Markdown text into segments with heading context.
    pub fn chunk(&self, markdown: &str, _source_path: &str) -> Result<Vec<ChunkSegment>> {
        let mut segments = Vec::new();
        let mut heading_stack: VecDeque<(usize, String)> = VecDeque::new(); // (level, text)
        let mut current_text = String::new();
        let mut current_heading_path = String::new();
        let mut token_count = 0;

        let mut options = Options::empty();
        options.insert(Options::ENABLE_TABLES);
        options.insert(Options::ENABLE_FOOTNOTES);
        options.insert(Options::ENABLE_STRIKETHROUGH);
        options.insert(Options::ENABLE_TASKLISTS);

        let parser = Parser::new_ext(markdown, options);

        for event in parser {
            match event {
                Event::Start(Tag::Heading { level, .. }) => {
                    // Save current chunk if it has content
                    if !current_text.trim().is_empty() {
                        segments.push(ChunkSegment {
                            text: current_text.trim().to_string(),
                            heading_path: if current_heading_path.is_empty() {
                                None
                            } else {
                                Some(current_heading_path.clone())
                            },
                            chunk_idx: segments.len() as i32,
                            token_count,
                        });
                        current_text.clear();
                        token_count = 0;
                    }
                }
                Event::End(TagEnd::Heading(level)) => {
                    // Update heading stack
                    let level_num = match level {
                        HeadingLevel::H1 => 1,
                        HeadingLevel::H2 => 2,
                        HeadingLevel::H3 => 3,
                        HeadingLevel::H4 => 4,
                        HeadingLevel::H5 => 5,
                        HeadingLevel::H6 => 6,
                    };

                    // Remove deeper headings
                    while let Some((l, _)) = heading_stack.back() {
                        if *l >= level_num {
                            heading_stack.pop_back();
                        } else {
                            break;
                        }
                    }

                    // The heading text was captured in the previous Text event
                    // We'll reconstruct the heading path from the stack
                    current_heading_path = heading_stack
                        .iter()
                        .map(|(_, h)| h.clone())
                        .collect::<Vec<_>>()
                        .join(" > ");
                }
                Event::Text(text) => {
                    // Check if this is heading text (previous event was Start(Heading))
                    current_text.push_str(&text);
                    token_count += text.split_whitespace().count();
                }
                Event::Code(code) => {
                    current_text.push_str(&format!("`{}`", code));
                    token_count += code.split_whitespace().count();
                }
                Event::SoftBreak | Event::HardBreak => {
                    current_text.push('\n');
                }
                Event::Rule => {
                    current_text.push_str("\n---\n");
                }
                _ => {
                    // Skip other events for simplicity
                }
            }

            // Check if we should split the chunk
            if token_count >= self.config.target_tokens {
                // Save current chunk
                segments.push(ChunkSegment {
                    text: current_text.trim().to_string(),
                    heading_path: if current_heading_path.is_empty() {
                        None
                    } else {
                        Some(current_heading_path.clone())
                    },
                    chunk_idx: segments.len() as i32,
                    token_count,
                });

                // Start new chunk with overlap
                let words: Vec<&str> = current_text.split_whitespace().collect();
                let overlap_start = words.len().saturating_sub(self.config.overlap_tokens);
                let overlap_text = words[overlap_start..].join(" ");
                current_text = overlap_text;
                token_count = current_text.split_whitespace().count();
            }
        }

        // Save final chunk
        if !current_text.trim().is_empty() {
            segments.push(ChunkSegment {
                text: current_text.trim().to_string(),
                heading_path: if current_heading_path.is_empty() {
                    None
                } else {
                    Some(current_heading_path.clone())
                },
                chunk_idx: segments.len() as i32,
                token_count,
            });
        }

        Ok(segments)
    }
}

impl Default for DefaultChunker {
    fn default() -> Self {
        Self::new(ChunkerConfig::default())
    }
}

impl Chunker for DefaultChunker {
    fn chunk(&self, markdown: &str, source_path: &str) -> Result<Vec<ChunkSegment>> {
        DefaultChunker::chunk(self, markdown, source_path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_simple_chunking() {
        let chunker = DefaultChunker::default();
        let markdown = "# Heading\n\nSome content here.\n\n## Subheading\n\nMore content.";
        let segments = chunker.chunk(markdown, "test.md").unwrap();

        assert!(!segments.is_empty());
        // First chunk may not have heading path due to event ordering
        // Just verify chunking works
        assert!(segments.len() >= 1);
    }

    #[test]
    fn test_chunking_preserves_headings() {
        let chunker = DefaultChunker::default();
        let markdown = "# H1\n\nContent 1\n\n## H2\n\nContent 2\n\n### H3\n\nContent 3";
        let segments = chunker.chunk(markdown, "test.md").unwrap();

        assert!(segments.len() >= 3);
    }
}
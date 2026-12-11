//! Heading-aware Markdown chunker.
//!
//! The document is split into sections at top-level headings; each section keeps its
//! `heading_path` (`# Architecture > ## Database`). A section's top-level blocks (paragraphs,
//! lists, tables, code blocks, quotes) are packed into chunks of up to `target` tokens, with up
//! to `overlap` tokens of the previous chunk's last block carried over. Blocks are copied from
//! the source verbatim, so chunk text is valid Markdown: a code block is never split in the
//! middle of a fence pair — an oversized one is cut at line boundaries and every piece is
//! re-fenced.
//!
//! Sizes are measured with the caller's token counter (the embedding model's tokenizer in
//! production), so chunks fit the model input.

use std::ops::Range;

use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};

/// One chunk of a document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkSegment {
    pub text: String,
    pub heading_path: Option<String>,
    pub chunk_idx: i32,
    /// Byte length of the overlap carried over from the previous chunk at the start of `text`;
    /// `text[overlap_len..]` is this chunk's own content.
    pub overlap_len: usize,
    pub tokens: usize,
}

impl ChunkSegment {
    /// Content that is new in this chunk (without the carried-over overlap).
    pub fn own_text(&self) -> &str {
        &self.text[self.overlap_len..]
    }
}

/// Heading-aware chunker.
#[derive(Debug, Clone)]
pub struct Chunker {
    target: usize,
    overlap: usize,
}

struct Unit {
    text: String,
    tokens: usize,
    /// Whether trailing lines may be repeated as overlap (prose, lists — not code or tables).
    carry: bool,
}

impl Chunker {
    pub fn new(target_tokens: usize, overlap_tokens: usize) -> Self {
        let target = target_tokens.max(16);
        Self { target, overlap: overlap_tokens.min(target / 4) }
    }

    /// Split `markdown` (body without frontmatter) into chunks; `count` returns the token count of a text.
    pub fn chunk(&self, markdown: &str, count: &dyn Fn(&str) -> usize) -> Vec<ChunkSegment> {
        let mut out = Vec::new();
        for section in sections(markdown) {
            let mut units = Vec::new();
            for block in section.blocks {
                self.split_block(markdown[block].trim_end(), count, &mut units);
            }
            self.pack(units, section.heading_path, count, &mut out);
        }
        out
    }

    /// Turn one block into units of at most `target` tokens.
    fn split_block(&self, text: &str, count: &dyn Fn(&str) -> usize, units: &mut Vec<Unit>) {
        if text.trim().is_empty() {
            return;
        }
        let fence = fence_parts(text);
        let carry = fence.is_none() && !text.starts_with('|') && !text.starts_with("    ") && !text.starts_with('\t');
        let tokens = count(text);
        if tokens <= self.target {
            units.push(Unit { text: text.to_string(), tokens, carry });
            return;
        }

        // Oversized: cut at line boundaries; code pieces get their own fences.
        let (open, body, close) = match &fence {
            Some((open, body, close)) => (Some(*open), body.as_slice(), Some(close.as_str())),
            None => (None, &text.lines().collect::<Vec<_>>()[..], None),
        };
        let wrap = open.map_or(0, count) + close.map_or(0, count);
        let budget = self.target.saturating_sub(wrap).max(8);
        let wrap_piece = |lines: &[&str]| -> String {
            let inner = lines.join("\n");
            match (open, close) {
                (Some(o), Some(c)) => format!("{o}\n{inner}\n{c}"),
                _ => inner,
            }
        };

        let mut piece: Vec<&str> = Vec::new();
        let mut piece_tokens = 0;
        let flush = |piece: &mut Vec<&str>, piece_tokens: &mut usize, units: &mut Vec<Unit>| {
            if !piece.is_empty() {
                let text = wrap_piece(piece);
                units.push(Unit { tokens: count(&text), text, carry });
                piece.clear();
                *piece_tokens = 0;
            }
        };
        for line in body {
            let line_tokens = count(line);
            if line_tokens > budget {
                // A single huge line (e.g. minified text): fall back to word windows.
                flush(&mut piece, &mut piece_tokens, units);
                let mut owned_lines: Vec<String> = Vec::new();
                let mut window: Vec<&str> = Vec::new();
                let mut window_tokens = 0;
                for word in line.split_whitespace() {
                    let t = count(word);
                    if window_tokens + t > budget && !window.is_empty() {
                        owned_lines.push(window.join(" "));
                        window.clear();
                        window_tokens = 0;
                    }
                    window.push(word);
                    window_tokens += t;
                }
                if !window.is_empty() {
                    owned_lines.push(window.join(" "));
                }
                for w in &owned_lines {
                    let text = wrap_piece(&[w.as_str()]);
                    units.push(Unit { tokens: count(&text), text, carry });
                }
                continue;
            }
            if piece_tokens + line_tokens > budget {
                flush(&mut piece, &mut piece_tokens, units);
            }
            piece.push(line);
            piece_tokens += line_tokens;
        }
        flush(&mut piece, &mut piece_tokens, units);
    }

    /// Pack units into chunks with overlap.
    fn pack(&self, units: Vec<Unit>, heading_path: Option<String>, count: &dyn Fn(&str) -> usize, out: &mut Vec<ChunkSegment>) {
        let mut text = String::new();
        let mut tokens = 0;
        let mut overlap_len = 0;
        let mut last: Option<Unit> = None;
        for unit in units {
            if let Some(prev) = last.as_ref().filter(|_| tokens + unit.tokens > self.target && text.len() > overlap_len) {
                let carry = self.overlap_text(prev, count);
                out.push(ChunkSegment {
                    text: std::mem::replace(&mut text, carry),
                    heading_path: heading_path.clone(),
                    chunk_idx: out.len() as i32,
                    overlap_len,
                    tokens,
                });
                overlap_len = text.len();
                tokens = if text.is_empty() { 0 } else { count(&text) };
            }
            if !text.is_empty() {
                text.push_str("\n\n");
            }
            text.push_str(&unit.text);
            tokens += unit.tokens;
            last = Some(unit);
        }
        if text.len() > overlap_len {
            out.push(ChunkSegment { text, heading_path, chunk_idx: out.len() as i32, overlap_len, tokens });
        }
    }

    /// Trailing whole lines of `unit` worth at most `overlap` tokens (trailing words if even
    /// its last line is longer). Empty for code and tables.
    fn overlap_text(&self, unit: &Unit, count: &dyn Fn(&str) -> usize) -> String {
        if self.overlap == 0 || !unit.carry {
            return String::new();
        }
        let lines: Vec<&str> = unit.text.lines().collect();
        let mut start = lines.len();
        let mut used = 0;
        while start > 0 {
            let t = count(lines[start - 1]);
            if used + t > self.overlap {
                break;
            }
            used += t;
            start -= 1;
        }
        if start < lines.len() {
            return lines[start..].join("\n");
        }
        let words: Vec<&str> = lines.last().map(|l| l.split_whitespace().collect()).unwrap_or_default();
        let mut from = words.len();
        let mut used = 0;
        while from > 0 {
            let t = count(words[from - 1]);
            if used + t > self.overlap {
                break;
            }
            used += t;
            from -= 1;
        }
        words[from..].join(" ")
    }
}

struct Section {
    heading_path: Option<String>,
    blocks: Vec<Range<usize>>,
}

/// Split Markdown into sections at top-level headings; each section lists its top-level block ranges.
fn sections(markdown: &str) -> Vec<Section> {
    let mut options = Options::empty();
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_FOOTNOTES);
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TASKLISTS);

    let mut sections = vec![Section { heading_path: None, blocks: Vec::new() }];
    let mut stack: Vec<(usize, String)> = Vec::new();
    let mut heading: Option<(usize, String)> = None;
    let mut depth = 0usize;
    for (event, range) in Parser::new_ext(markdown, options).into_offset_iter() {
        match event {
            Event::Start(Tag::Heading { level, .. }) if depth == 0 => {
                heading = Some((heading_level(level), String::new()));
                depth += 1;
            }
            Event::End(TagEnd::Heading(_)) if depth == 1 && heading.is_some() => {
                depth -= 1;
                let (level, text) = heading.take().unwrap_or_default();
                while stack.last().is_some_and(|(l, _)| *l >= level) {
                    stack.pop();
                }
                stack.push((level, text.trim().to_string()));
                let path = stack.iter().map(|(l, t)| format!("{} {t}", "#".repeat(*l))).collect::<Vec<_>>().join(" > ");
                sections.push(Section { heading_path: Some(path), blocks: Vec::new() });
            }
            Event::Text(t) | Event::Code(t) if heading.is_some() => {
                if let Some((_, h)) = heading.as_mut() {
                    h.push_str(&t);
                }
            }
            Event::Start(_) => {
                if depth == 0 {
                    sections.last_mut().expect("non-empty").blocks.push(range);
                }
                depth += 1;
            }
            Event::End(_) => depth = depth.saturating_sub(1),
            // top-level leaf events: thematic breaks, HTML, …
            _ if depth == 0 => sections.last_mut().expect("non-empty").blocks.push(range),
            _ => {}
        }
    }
    sections.retain(|s| !s.blocks.is_empty());
    sections
}

/// `(opening fence line, body lines, closing fence line)` of a fenced code block.
fn fence_parts(text: &str) -> Option<(&str, Vec<&str>, String)> {
    let mut lines: Vec<&str> = text.lines().collect();
    let open = *lines.first()?;
    let marker: String = open.trim_start().chars().take_while(|c| *c == '`' || *c == '~').collect();
    if marker.len() < 3 {
        return None;
    }
    lines.remove(0);
    let close = match lines.last() {
        Some(last) if last.trim().starts_with(&marker) => lines.pop().map(str::to_string).unwrap_or_default(),
        _ => marker,
    };
    Some((open, lines, close))
}

fn heading_level(level: HeadingLevel) -> usize {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(s: &str) -> usize {
        s.split_whitespace().count()
    }

    fn chunk(md: &str, target: usize, overlap: usize) -> Vec<ChunkSegment> {
        Chunker::new(target, overlap).chunk(md, &words)
    }

    #[test]
    fn builds_heading_paths() {
        let md = "Intro text\n\n# H1\n\nContent 1\n\n## H2\n\nContent 2\n\n### H3\n\nContent 3\n\n## Other\n\nContent 4";
        let segs = chunk(md, 256, 32);
        let got: Vec<(Option<&str>, &str)> = segs.iter().map(|s| (s.heading_path.as_deref(), s.text.as_str())).collect();
        assert_eq!(
            got,
            vec![
                (None, "Intro text"),
                (Some("# H1"), "Content 1"),
                (Some("# H1 > ## H2"), "Content 2"),
                (Some("# H1 > ## H2 > ### H3"), "Content 3"),
                (Some("# H1 > ## Other"), "Content 4"),
            ]
        );
        assert!(segs.iter().enumerate().all(|(i, s)| s.chunk_idx == i as i32));
    }

    #[test]
    fn keeps_blocks_verbatim() {
        let md = "## Links\n\nSee [[notes/target#Section|alias]] #tag\n\n- item one\n- item two\n\n```rust\n# not a heading\n\nfn main() {}\n```";
        let segs = chunk(md, 256, 32);
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].heading_path.as_deref(), Some("## Links"));
        assert_eq!(
            segs[0].text,
            "See [[notes/target#Section|alias]] #tag\n\n- item one\n- item two\n\n```rust\n# not a heading\n\nfn main() {}\n```"
        );
    }

    #[test]
    fn packs_with_overlap_of_whole_lines() {
        let para = |p: usize| (0..10).map(|l| format!("p{p}l{l}a p{p}l{l}b")).collect::<Vec<_>>().join("\n");
        let md = format!("# Long\n\n{}\n\n{}\n\n{}", para(1), para(2), para(3));
        let segs = chunk(&md, 45, 4);
        assert_eq!(segs.len(), 2, "{segs:#?}");
        assert!(segs.iter().all(|s| s.tokens <= 45 + 4));
        // the second chunk repeats the last two lines of paragraph 2, then continues with paragraph 3
        assert!(segs[1].text.starts_with("p2l8a p2l8b\np2l9a p2l9b\n\np3l0a"), "{}", segs[1].text);
        assert!(segs[1].own_text().trim_start().starts_with("p3l0a"));
        assert_eq!(segs[0].overlap_len, 0);
    }

    #[test]
    fn oversized_code_block_is_refenced() {
        let body = (0..30).map(|i| format!("let x{i} = {i};")).collect::<Vec<_>>().join("\n\n");
        let md = format!("```rust\n{body}\n```");
        let segs = chunk(&md, 40, 8);
        assert!(segs.len() > 1);
        for s in &segs {
            assert!(s.text.starts_with("```rust\n") && s.text.ends_with("\n```"), "{}", s.text);
            assert_eq!(s.overlap_len, 0, "code is never repeated as overlap");
        }
    }

    #[test]
    fn oversized_single_line_falls_back_to_words() {
        let md = (0..100).map(|i| format!("w{i}")).collect::<Vec<_>>().join(" ");
        let segs = chunk(&md, 40, 0);
        assert_eq!(segs.iter().map(|s| s.tokens).collect::<Vec<_>>(), vec![40, 40, 20]);
    }

    #[test]
    fn empty_document() {
        assert!(chunk("", 256, 32).is_empty());
        assert!(chunk("# Only heading\n", 256, 32).is_empty());
    }
}

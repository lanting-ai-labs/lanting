//! Structure aware chunking of document text.
//!
//! [`chunk_text`] is a pure function: it takes the extracted text of a document
//! and returns the slices the worker embeds. Splitting is *structure aware*,
//! not fixed width — the end of a chunk is chosen at the strongest boundary
//! that fits in the window:
//!
//! 1. the end of a fenced code block (` ``` ` / `~~~`),
//! 2. the start of a Markdown heading (`#` … `######`),
//! 3. a blank line (a paragraph break),
//! 4. the end of a line,
//! 5. a word boundary, and only as a last resort a hard cut at `max_chars`.
//!
//! Fenced code blocks are atomic: no boundary is ever placed inside one, so a
//! snippet is never torn in half (a block longer than `max_chars` still gets
//! cut, otherwise a single huge fence would swallow the whole document).
//!
//! Consecutive chunks overlap by `overlap_chars` characters so a sentence that
//! straddles a boundary is still whole in one of them. Offsets are counted in
//! **characters**, not bytes, so CJK text (where one character is three bytes
//! in UTF-8) reports the same offsets a user sees.

use serde::{Deserialize, Serialize};

/// Options of [`chunk_text`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChunkOptions {
    /// Target maximum length of one chunk, in characters.
    pub max_chars: usize,
    /// How many characters of the previous chunk are repeated at the start of
    /// the next one. Clamped to `max_chars - 1` so a chunk always makes
    /// progress.
    pub overlap_chars: usize,
}

impl ChunkOptions {
    /// Builds options from an explicit window.
    pub const fn new(max_chars: usize, overlap_chars: usize) -> Self {
        Self {
            max_chars,
            overlap_chars,
        }
    }
}

impl Default for ChunkOptions {
    /// 1000 characters with a 150 character overlap: roughly 250 tokens per
    /// chunk for English text, small enough for a 1536 dimension embedding
    /// model and large enough to keep the context of a paragraph.
    fn default() -> Self {
        Self {
            max_chars: 1000,
            overlap_chars: 150,
        }
    }
}

/// One chunk of a document.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chunk {
    /// Chunk text, without leading or trailing whitespace.
    pub content: String,
    /// Offset of the first character of `content` in the source text, counted
    /// in characters.
    pub char_offset: usize,
    /// Page number, when the text carries page breaks (`\u{000c}`).
    pub page: Option<u32>,
}

/// The strongest boundary that fits, as a `(priority, position)` pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Boundary {
    pos: usize,
    priority: u8,
}

/// End of a fenced code block: nothing is allowed to split a code block, and
/// ending a chunk exactly there keeps the fence intact.
const PRIORITY_CODE_BLOCK_END: u8 = 4;
/// Start of a Markdown heading.
const PRIORITY_HEADING: u8 = 3;
/// Blank line: a paragraph break.
const PRIORITY_PARAGRAPH: u8 = 2;
/// End of a line.
const PRIORITY_LINE: u8 = 1;

/// Splits `text` into overlapping, structure aware chunks.
///
/// An empty (or whitespace only) text yields no chunks.
pub fn chunk_text(text: &str, options: ChunkOptions) -> Vec<Chunk> {
    if text.trim().is_empty() {
        return Vec::new();
    }

    let max_chars = options.max_chars.max(1);
    let overlap = options.overlap_chars.min(max_chars - 1);
    let chars: Vec<char> = text.chars().collect();
    let len = chars.len();
    let boundaries = collect_boundaries(&chars);
    let has_pages = chars.contains(&PAGE_BREAK);

    let mut chunks = Vec::new();
    let mut pos = skip_whitespace(&chars, 0);

    while pos < len {
        let limit = (pos + max_chars).min(len);
        let end = if limit == len {
            len
        } else {
            choose_end(&chars, &boundaries, pos, limit)
        };
        let content_end = trim_end(&chars, pos, end);

        if content_end > pos {
            chunks.push(Chunk {
                content: chars[pos..content_end].iter().collect(),
                char_offset: pos,
                page: has_pages.then(|| page_of(&chars, pos)),
            });
        }

        if end >= len {
            break;
        }

        // The next chunk starts `overlap` characters before the end of the
        // content just emitted, and always moves forward.
        let mut next_start = if content_end > pos {
            content_end.saturating_sub(overlap)
        } else {
            end
        };

        // Snap the overlap window forward to the start of the next word, so a
        // chunk does not begin in the middle of a word. Only an overlap is
        // given up here (`next_start < content_end`); with no overlap left the
        // walk must not skip text.
        if next_start < content_end
            && next_start > 0
            && !chars[next_start].is_whitespace()
            && !chars[next_start - 1].is_whitespace()
            && let Some(offset) = chars[next_start..content_end]
                .iter()
                .position(|character| character.is_whitespace())
        {
            next_start += offset;
        }

        pos = skip_whitespace(&chars, next_start.max(pos + 1));
    }

    chunks
}

/// The character extractors use to separate pages.
const PAGE_BREAK: char = '\u{000c}';

/// The 1-based page `pos` falls on.
fn page_of(chars: &[char], pos: usize) -> u32 {
    let breaks = chars[..pos]
        .iter()
        .filter(|character| **character == PAGE_BREAK)
        .count();
    breaks as u32 + 1
}

/// Picks where the chunk that starts at `start` should end, given that it may
/// not run past `limit`.
///
/// The strongest boundary inside `(start, limit]` wins; ties go to the
/// right-most one so chunks are as full as possible. Without a structural
/// boundary the chunk ends at the last whitespace before `limit`, and failing
/// that it is cut at `limit` (a single word longer than the window, or CJK
/// text without spaces).
fn choose_end(chars: &[char], boundaries: &[Boundary], start: usize, limit: usize) -> usize {
    let first = boundaries.partition_point(|boundary| boundary.pos <= start);
    let mut best: Option<Boundary> = None;

    for boundary in &boundaries[first..] {
        if boundary.pos > limit {
            break;
        }
        let better = match best {
            None => true,
            Some(current) => (boundary.priority, boundary.pos) > (current.priority, current.pos),
        };
        if better {
            best = Some(*boundary);
        }
    }

    if let Some(boundary) = best {
        return boundary.pos;
    }

    // No structural boundary: prefer not to cut a word in half.
    let mut index = limit;
    while index > start + 1 {
        if chars[index].is_whitespace() {
            return index;
        }
        index -= 1;
    }

    limit
}

/// Collects every structural boundary of `chars`.
///
/// Lines are scanned once; a fenced code block suppresses every boundary
/// inside it, so the only way to end a chunk inside a code block is the
/// fallback in [`choose_end`] (which only triggers when the block itself is
/// longer than the window).
fn collect_boundaries(chars: &[char]) -> Vec<Boundary> {
    let len = chars.len();
    let mut boundaries = Vec::new();
    let mut index = 0;
    let mut in_code = false;

    while index < len {
        let mut line_end = index;
        while line_end < len && chars[line_end] != '\n' {
            line_end += 1;
        }
        let next = if line_end < len { line_end + 1 } else { len };
        let line = trim_slice(&chars[index..line_end]);

        if is_fence(line) {
            if in_code {
                in_code = false;
                boundaries.push(Boundary {
                    pos: next,
                    priority: PRIORITY_CODE_BLOCK_END,
                });
            } else {
                in_code = true;
                // A chunk may end right before the block starts.
                if index > 0 {
                    boundaries.push(Boundary {
                        pos: index,
                        priority: PRIORITY_PARAGRAPH,
                    });
                }
            }
        } else if in_code {
            // No boundary inside a code block.
        } else if line.is_empty() {
            if index > 0 {
                boundaries.push(Boundary {
                    pos: index,
                    priority: PRIORITY_PARAGRAPH,
                });
            }
            boundaries.push(Boundary {
                pos: next,
                priority: PRIORITY_PARAGRAPH,
            });
        } else if is_heading(line) {
            if index > 0 {
                boundaries.push(Boundary {
                    pos: index,
                    priority: PRIORITY_HEADING,
                });
            }
            boundaries.push(Boundary {
                pos: next,
                priority: PRIORITY_LINE,
            });
        } else {
            boundaries.push(Boundary {
                pos: next,
                priority: PRIORITY_LINE,
            });
        }

        index = next;
    }

    boundaries.sort_by_key(|boundary| boundary.pos);
    boundaries
}

/// Whether `line` (already trimmed) opens or closes a fenced code block.
fn is_fence(line: &[char]) -> bool {
    line.starts_with(&['`', '`', '`']) || line.starts_with(&['~', '~', '~'])
}

/// Whether `line` (already trimmed) is an ATX Markdown heading.
fn is_heading(line: &[char]) -> bool {
    let hashes = line
        .iter()
        .take_while(|character| **character == '#')
        .count();
    if hashes == 0 || hashes > 6 || hashes == line.len() {
        return false;
    }
    matches!(line[hashes], ' ' | '\t')
}

/// `slice` without leading and trailing whitespace.
fn trim_slice(slice: &[char]) -> &[char] {
    let start = slice
        .iter()
        .position(|character| !character.is_whitespace())
        .unwrap_or(slice.len());
    let end = slice
        .iter()
        .rposition(|character| !character.is_whitespace())
        .map(|index| index + 1)
        .unwrap_or(start);
    &slice[start..end.max(start)]
}

/// The first index at or after `from` that is not whitespace.
fn skip_whitespace(chars: &[char], from: usize) -> usize {
    let mut index = from.min(chars.len());
    while index < chars.len() && chars[index].is_whitespace() {
        index += 1;
    }
    index
}

/// `end` moved left over trailing whitespace, never below `start`.
fn trim_end(chars: &[char], start: usize, end: usize) -> usize {
    let mut end = end.min(chars.len());
    while end > start && chars[end - 1].is_whitespace() {
        end -= 1;
    }
    end
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reconstructs what `chunk` points at in `text`, which is what the offset
    /// contract promises.
    fn slice_of(text: &str, chunk: &Chunk) -> String {
        text.chars()
            .skip(chunk.char_offset)
            .take(chunk.content.chars().count())
            .collect()
    }

    #[test]
    fn empty_and_whitespace_only_text_produce_no_chunks() {
        assert!(chunk_text("", ChunkOptions::default()).is_empty());
        assert!(chunk_text("   \n\n\t  \n", ChunkOptions::default()).is_empty());
    }

    #[test]
    fn a_single_character_is_one_chunk() {
        let chunks = chunk_text("a", ChunkOptions::new(100, 10));
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].content, "a");
        assert_eq!(chunks[0].char_offset, 0);
        assert_eq!(chunks[0].page, None);
    }

    #[test]
    fn text_of_exactly_the_chunk_size_stays_in_one_chunk() {
        let text: String = "abcdefghij".chars().cycle().take(40).collect();
        let chunks = chunk_text(&text, ChunkOptions::new(40, 8));
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].content, text);
        assert_eq!(chunks[0].char_offset, 0);
    }

    #[test]
    fn long_text_is_split_into_bounded_chunks_that_cover_the_document() {
        let mut text = String::new();
        for section in 0..20 {
            text.push_str(&format!("## Section {section}\n\n"));
            for line in 0..4 {
                text.push_str(&format!(
                    "This is sentence {line} of section {section} and it carries some words.\n"
                ));
            }
            text.push('\n');
        }

        let options = ChunkOptions::new(200, 30);
        let chunks = chunk_text(&text, options);
        assert!(
            chunks.len() > 3,
            "expected several chunks, got {}",
            chunks.len()
        );

        let mut previous_offset = 0;
        let mut previous_end = 0;
        for chunk in &chunks {
            let length = chunk.content.chars().count();
            assert!(length <= options.max_chars, "chunk too long: {length}");
            assert!(chunk.char_offset >= previous_offset);
            assert_eq!(slice_of(&text, chunk), chunk.content);
            assert_eq!(chunk.content.trim(), chunk.content);
            previous_offset = chunk.char_offset;
            previous_end = chunk.char_offset + length;
        }

        // The tail of the document is in the last chunk.
        assert!(chunks.last().unwrap().content.contains("section 19"));
        assert_eq!(previous_end, text.trim_end().chars().count());
    }

    #[test]
    fn a_very_long_paragraph_is_split_on_word_boundaries() {
        let mut text = String::new();
        for word in 0..300 {
            text.push_str(&format!("word{word:04} "));
        }
        let text = text.trim_end().to_owned();

        let options = ChunkOptions::new(120, 20);
        let chunks = chunk_text(&text, options);
        assert!(chunks.len() > 5);

        for chunk in &chunks {
            assert!(chunk.content.chars().count() <= options.max_chars);
            // Every chunk is a run of whole words: no word is cut in half.
            for token in chunk.content.split_whitespace() {
                assert!(
                    token.starts_with("word") && token.len() == 8,
                    "word cut in half: {token:?}"
                );
            }
        }
    }

    #[test]
    fn markdown_headings_start_a_new_chunk() {
        let text =
            "# Alpha\n\nthe alpha body\n\n# Beta\n\nthe beta body\n\n# Gamma\n\nthe gamma body";
        let chunks = chunk_text(text, ChunkOptions::new(40, 0));

        assert_eq!(chunks.len(), 3, "chunks were: {chunks:?}");
        assert!(chunks[0].content.starts_with("# Alpha"));
        assert!(chunks[1].content.starts_with("# Beta"));
        assert!(chunks[2].content.starts_with("# Gamma"));
        assert_eq!(chunks[1].char_offset, text.find("# Beta").unwrap());
        assert_eq!(chunks[2].char_offset, text.find("# Gamma").unwrap());
    }

    #[test]
    fn a_fenced_code_block_is_never_split() {
        // The blank lines and the `# not a heading` inside the fence would all
        // be boundaries if the block were not treated as atomic.
        let code = "```rust\nfn main() {\n\n    let x = 1;\n\n    // # not a heading\n    println!(\"{x}\");\n}\n```";
        let text = format!("intro paragraph\n\n{code}\n\noutro paragraph");

        // The window fits the code block but would cut it if it were split on
        // its internal blank lines.
        let options = ChunkOptions::new(code.chars().count() + 10, 0);
        let chunks = chunk_text(&text, options);

        let with_fence: Vec<&Chunk> = chunks
            .iter()
            .filter(|chunk| chunk.content.contains("```"))
            .collect();
        assert_eq!(with_fence.len(), 1, "the code block must live in one chunk");
        let chunk = with_fence[0];
        assert!(chunk.content.contains("```rust"));
        assert!(chunk.content.contains("```"));
        assert_eq!(
            chunk.content.matches("```").count(),
            2,
            "both fences must be in the same chunk: {:?}",
            chunk.content
        );
        assert!(chunk.content.contains("# not a heading"));
        assert!(chunk.content.contains("println!"));
    }

    #[test]
    fn consecutive_chunks_overlap_by_the_configured_window() {
        let mut text = String::new();
        for word in 0..200 {
            text.push_str(&format!("word{word:04} "));
        }
        let text = text.trim_end().to_owned();

        let options = ChunkOptions::new(100, 25);
        let chunks = chunk_text(&text, options);
        assert!(chunks.len() >= 3);

        for pair in chunks.windows(2) {
            let previous = &pair[0];
            let next = &pair[1];
            let previous_end = previous.char_offset + previous.content.chars().count();

            assert!(
                next.char_offset < previous_end,
                "the next chunk must start inside the previous one"
            );
            let shared = previous_end - next.char_offset;
            assert!(
                shared <= options.overlap_chars,
                "overlap of {shared} exceeds the configured window"
            );
            let previous_tail: String = previous
                .content
                .chars()
                .skip(previous.content.chars().count() - shared)
                .collect();
            let next_head: String = next.content.chars().take(shared).collect();
            assert_eq!(
                previous_tail, next_head,
                "the overlapped text must be identical in both chunks"
            );
        }
    }

    #[test]
    fn a_zero_overlap_never_repeats_text() {
        let text = "first paragraph\n\nsecond paragraph\n\nthird paragraph";
        let chunks = chunk_text(text, ChunkOptions::new(20, 0));
        assert!(chunks.len() >= 2);
        for pair in chunks.windows(2) {
            let previous_end = pair[0].char_offset + pair[0].content.chars().count();
            assert!(pair[1].char_offset >= previous_end);
        }
    }

    #[test]
    fn cjk_text_is_split_on_character_offsets() {
        // 100 Chinese characters, no spaces: byte offsets would be 3× the
        // character offsets and cut the text at the wrong places.
        let text: String = "知识库检索测试".chars().cycle().take(100).collect();
        assert_eq!(text.chars().count(), 100);

        let options = ChunkOptions::new(30, 6);
        let chunks = chunk_text(&text, options);
        assert!(chunks.len() >= 4);

        for chunk in &chunks {
            assert!(chunk.content.chars().count() <= options.max_chars);
            assert_eq!(
                slice_of(&text, chunk),
                chunk.content,
                "char_offset must be counted in characters, not bytes"
            );
        }
        // The first chunk starts at the beginning and is full.
        assert_eq!(chunks[0].char_offset, 0);
        assert_eq!(chunks[0].content.chars().count(), 30);
        // Offsets are character offsets, so they stay below the character
        // count of the document (a byte offset would already be 3× larger).
        assert!(chunks.last().unwrap().char_offset < 100);
    }

    #[test]
    fn page_breaks_are_reported_as_page_numbers() {
        let text = "page one text\u{000c}page two text\u{000c}page three text";
        let chunks = chunk_text(text, ChunkOptions::new(20, 0));
        let pages: Vec<Option<u32>> = chunks.iter().map(|chunk| chunk.page).collect();
        assert_eq!(pages, vec![Some(1), Some(2), Some(3)]);
    }

    #[test]
    fn a_window_smaller_than_the_overlap_still_makes_progress() {
        // overlap >= max_chars is clamped, otherwise the walk would not move.
        let text = "abcdefghij".repeat(5);
        let chunks = chunk_text(&text, ChunkOptions::new(4, 100));
        assert!(!chunks.is_empty());
        assert!(chunks.len() <= text.chars().count());
        let mut previous_offset = 0;
        for (index, chunk) in chunks.iter().enumerate() {
            if index > 0 {
                assert!(
                    chunk.char_offset > previous_offset,
                    "every chunk must start after the previous one"
                );
            }
            previous_offset = chunk.char_offset;
        }
        // The last chunk reaches the end of the document.
        let last = chunks.last().unwrap();
        assert_eq!(
            last.char_offset + last.content.chars().count(),
            text.chars().count()
        );
    }
}

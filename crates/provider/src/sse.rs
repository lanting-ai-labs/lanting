//! Incremental Server-Sent Events parsing.
//!
//! The parser is deliberately transport agnostic: it is fed raw byte chunks
//! (from a socket, a file, a test fixture) and returns fully decoded frames.
//! Bytes are buffered until a line terminator arrives, so a multi-byte UTF-8
//! sequence split across two chunks is decoded exactly once, when complete.

/// A single dispatched SSE frame.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SseFrame {
    /// Value of the `event:` field, when present.
    pub event: Option<String>,
    /// Joined `data:` lines, separated by `\n` as mandated by the SSE spec.
    pub data: String,
    /// Value of the `id:` field, when present on this frame.
    pub id: Option<String>,
}

impl SseFrame {
    /// Returns `true` when this frame carries the OpenAI `[DONE]` sentinel.
    pub fn is_done(&self) -> bool {
        self.data.trim() == "[DONE]"
    }

    /// Returns the `data` payload as a JSON value.
    pub fn json(&self) -> Result<serde_json::Value, serde_json::Error> {
        serde_json::from_str(self.data.trim())
    }
}

/// Parses a whole buffer in one go, including a trailing unterminated frame.
pub fn parse_all(bytes: &[u8]) -> Vec<SseFrame> {
    let mut parser = SseParser::new();
    let mut frames = parser.push(bytes);
    frames.extend(parser.finish());
    frames
}

/// Incremental SSE parser.
///
/// Feed it chunks with [`SseParser::push`] and call [`SseParser::finish`] once
/// the upstream body ends. Line terminators may be `\n`, `\r\n` or a bare
/// `\r`, and a `\r\n` pair may be split across two chunks.
#[derive(Debug, Default)]
pub struct SseParser {
    /// Bytes of the line currently being assembled (never includes `\n`/`\r`).
    buf: Vec<u8>,
    /// Set when a chunk ended on `\r`; a leading `\n` of the next chunk belongs
    /// to the same CRLF terminator and must be dropped.
    skip_leading_lf: bool,
    /// Pending `event:` value for the frame being assembled.
    event: Option<String>,
    /// Pending `id:` value for the frame being assembled.
    id: Option<String>,
    /// Pending `data:` payload, joined with `\n`.
    data: String,
    /// Whether at least one `data:` line was seen for the pending frame.
    has_data: bool,
}

impl SseParser {
    /// Creates an empty parser.
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds a chunk of bytes and returns every frame completed by it.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<SseFrame> {
        let mut bytes = bytes;
        if self.skip_leading_lf && !bytes.is_empty() {
            self.skip_leading_lf = false;
            if bytes[0] == b'\n' {
                bytes = &bytes[1..];
            }
        }

        self.buf.extend_from_slice(bytes);

        let mut frames = Vec::new();
        let mut line_start = 0usize;
        let mut cursor = 0usize;
        while cursor < self.buf.len() {
            match self.buf[cursor] {
                b'\n' => {
                    let line = self.buf[line_start..cursor].to_vec();
                    cursor += 1;
                    line_start = cursor;
                    self.handle_line(&line, &mut frames);
                }
                b'\r' => {
                    let line = self.buf[line_start..cursor].to_vec();
                    cursor += 1;
                    if cursor < self.buf.len() {
                        if self.buf[cursor] == b'\n' {
                            cursor += 1;
                        }
                    } else {
                        // The matching `\n` may arrive in the next chunk.
                        self.skip_leading_lf = true;
                    }
                    line_start = cursor;
                    self.handle_line(&line, &mut frames);
                }
                _ => cursor += 1,
            }
        }

        if line_start > 0 {
            self.buf.drain(..line_start);
        }
        frames
    }

    /// Flushes any trailing unterminated line and dispatches the pending frame.
    ///
    /// Call this once the upstream body is exhausted so a final frame that is
    /// missing its blank-line terminator is not lost.
    pub fn finish(&mut self) -> Vec<SseFrame> {
        let mut frames = Vec::new();
        if !self.buf.is_empty() {
            let line = std::mem::take(&mut self.buf);
            self.handle_line(&line, &mut frames);
        }
        self.skip_leading_lf = false;
        self.dispatch(&mut frames);
        frames
    }

    fn handle_line(&mut self, raw: &[u8], frames: &mut Vec<SseFrame>) {
        // A line is decoded only after it is complete: UTF-8 continuation bytes
        // are all >= 0x80, so splitting on 0x0A/0x0D can never cut a character
        // in half. Invalid bytes degrade to U+FFFD instead of panicking.
        let decoded = String::from_utf8_lossy(raw);
        let line = decoded.as_ref();

        if line.is_empty() {
            self.dispatch(frames);
            return;
        }
        if line.starts_with(':') {
            // Comment / keep-alive line.
            return;
        }

        let (field, value) = match line.find(':') {
            Some(pos) => {
                let (field, rest) = line.split_at(pos);
                let value = &rest[1..];
                // Exactly one leading space after the colon is stripped.
                (field, value.strip_prefix(' ').unwrap_or(value))
            }
            None => (line, ""),
        };

        match field {
            "data" => {
                if self.has_data {
                    self.data.push('\n');
                }
                self.data.push_str(value);
                self.has_data = true;
            }
            "event" => self.event = Some(value.to_owned()),
            "id" if !value.contains('\0') => self.id = Some(value.to_owned()),
            // `retry` and unknown fields are ignored.
            _ => {}
        }
    }

    fn dispatch(&mut self, frames: &mut Vec<SseFrame>) {
        if self.has_data {
            frames.push(SseFrame {
                event: self.event.take(),
                data: std::mem::take(&mut self.data),
                id: self.id.take(),
            });
            self.has_data = false;
        } else {
            // Per the SSE spec a frame without any `data:` line is not
            // dispatched; its `event`/`id` must not leak into the next frame.
            self.event = None;
            self.id = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(data: &str) -> SseFrame {
        SseFrame {
            event: None,
            data: data.to_owned(),
            id: None,
        }
    }

    #[test]
    fn parses_a_single_frame() {
        let frames = parse_all(b"data: {\"a\":1}\n\n");
        assert_eq!(frames, vec![frame("{\"a\":1}")]);
    }

    #[test]
    fn parses_multiple_frames_in_one_chunk() {
        let frames = parse_all(b"data: one\n\ndata: two\n\n");
        assert_eq!(frames, vec![frame("one"), frame("two")]);
    }

    #[test]
    fn joins_multiline_data_with_newline() {
        let frames = parse_all(b"event: delta\ndata: line1\ndata: line2\nid: 7\n\n");
        assert_eq!(
            frames,
            vec![SseFrame {
                event: Some("delta".to_owned()),
                data: "line1\nline2".to_owned(),
                id: Some("7".to_owned()),
            }]
        );
    }

    #[test]
    fn handles_crlf_terminators() {
        let frames = parse_all(b"event: message\r\ndata: hello\r\n\r\ndata: next\r\n\r\n");
        assert_eq!(
            frames,
            vec![
                SseFrame {
                    event: Some("message".to_owned()),
                    data: "hello".to_owned(),
                    id: None,
                },
                frame("next"),
            ]
        );
    }

    #[test]
    fn crlf_split_across_chunks_does_not_emit_an_empty_frame() {
        let mut parser = SseParser::new();
        let mut frames = parser.push(b"data: one\r");
        frames.extend(parser.push(b"\n\r\ndata: two\r\n\r\n"));
        frames.extend(parser.finish());
        assert_eq!(frames, vec![frame("one"), frame("two")]);
    }

    #[test]
    fn handles_bare_cr_terminators() {
        let frames = parse_all(b"data: one\r\rdata: two\r\r");
        assert_eq!(frames, vec![frame("one"), frame("two")]);
    }

    #[test]
    fn reassembles_a_line_split_across_chunks() {
        let mut parser = SseParser::new();
        let mut frames = parser.push(b"da");
        assert!(frames.is_empty());
        frames.extend(parser.push(b"ta: hel"));
        assert!(frames.is_empty());
        frames.extend(parser.push(b"lo\n"));
        assert!(
            frames.is_empty(),
            "frame is only dispatched on the blank line"
        );
        frames.extend(parser.push(b"\n"));
        assert_eq!(frames, vec![frame("hello")]);
    }

    #[test]
    fn byte_by_byte_feed_matches_single_shot() {
        let input = b"event: chunk\ndata: a\ndata: b\n\ndata: [DONE]\n\n";
        let expected = parse_all(input);

        let mut parser = SseParser::new();
        let mut frames = Vec::new();
        for byte in input {
            frames.extend(parser.push(std::slice::from_ref(byte)));
        }
        frames.extend(parser.finish());
        assert_eq!(frames, expected);
        assert_eq!(frames.len(), 2);
    }

    #[test]
    fn ignores_comment_lines() {
        let frames = parse_all(b": keep-alive\n\ndata: payload\n: trailing comment\n\n");
        assert_eq!(frames, vec![frame("payload")]);
    }

    #[test]
    fn recognises_done_sentinel() {
        let frames = parse_all(b"data: [DONE]\n\n");
        assert_eq!(frames.len(), 1);
        assert!(frames[0].is_done());
        assert!(!frame("{\"x\":1}").is_done());
    }

    #[test]
    fn decodes_utf8_split_across_chunks() {
        // "你好" is 6 bytes; cut the first character in the middle.
        let full = "data: 你好\n\n".as_bytes().to_vec();
        let split = 8;
        assert!(
            full[split] >= 0x80,
            "the split must land inside a multi-byte character"
        );

        let mut parser = SseParser::new();
        let mut frames = parser.push(&full[..split]);
        assert!(frames.is_empty());
        frames.extend(parser.push(&full[split..]));
        frames.extend(parser.finish());
        assert_eq!(frames, vec![frame("你好")]);
    }

    #[test]
    fn strips_a_single_leading_space_only() {
        let frames = parse_all(b"data:no-space\n\ndata:  two-spaces\n\n");
        assert_eq!(frames, vec![frame("no-space"), frame(" two-spaces")]);
    }

    #[test]
    fn ignores_frames_without_data() {
        let frames = parse_all(b"event: ping\n\ndata: real\n\n");
        assert_eq!(frames, vec![frame("real")]);
    }

    #[test]
    fn finish_flushes_a_trailing_unterminated_frame() {
        let mut parser = SseParser::new();
        assert!(parser.push(b"data: tail").is_empty());
        assert_eq!(parser.finish(), vec![frame("tail")]);
        assert!(parser.finish().is_empty(), "finish is idempotent");
    }

    #[test]
    fn empty_data_line_still_dispatches_a_frame() {
        let frames = parse_all(b"data:\n\n");
        assert_eq!(frames, vec![frame("")]);
    }

    #[test]
    fn frame_json_parses_payload() {
        let frames = parse_all(b"data: {\"choices\":[]}\n\n");
        assert_eq!(
            frames[0].json().unwrap(),
            serde_json::json!({"choices": []})
        );
    }
}

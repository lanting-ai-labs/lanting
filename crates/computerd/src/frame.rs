//! The JSON text frame protocol of the terminal channel.
//!
//! See the crate documentation for the wire format. Every frame is one JSON
//! object with a `type` tag; `stdin` / `stdout` carry base64 encoded bytes so
//! arbitrary terminal output survives a text frame.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Smallest accepted terminal dimension (columns or rows).
pub const MIN_DIMENSION: u16 = 1;
/// Largest accepted terminal dimension (columns or rows).
pub const MAX_DIMENSION: u16 = 1000;

/// One frame of the terminal protocol.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Frame {
    /// Client -> daemon: bytes typed by the user.
    Stdin {
        /// Base64 encoded bytes.
        data: String,
    },
    /// Daemon -> client: bytes produced by the shell.
    Stdout {
        /// Base64 encoded bytes.
        data: String,
    },
    /// Client -> daemon: new terminal dimensions.
    Resize {
        /// Number of columns.
        cols: u16,
        /// Number of rows.
        rows: u16,
    },
    /// Daemon -> client: the shell exited.
    Exit {
        /// Exit status when the PTY reported one.
        code: Option<i32>,
    },
}

/// Why a frame could not be decoded or built.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum FrameError {
    /// The text was not a valid frame JSON.
    #[error("invalid frame json: {0}")]
    Json(String),
    /// A `resize` frame carried dimensions outside the accepted range.
    #[error(
        "invalid resize {cols}x{rows}: dimensions must be between {MIN_DIMENSION} and {MAX_DIMENSION}"
    )]
    Resize {
        /// Requested columns.
        cols: u16,
        /// Requested rows.
        rows: u16,
    },
    /// A `stdin` / `stdout` payload was not valid base64.
    #[error("invalid base64 payload: {0}")]
    Base64(String),
}

impl Frame {
    /// Encodes `bytes` as the `data` field of a `stdin` / `stdout` frame.
    pub fn encode_data(bytes: &[u8]) -> String {
        STANDARD.encode(bytes)
    }

    /// Decodes the `data` field of a `stdin` / `stdout` frame.
    pub fn decode_data(data: &str) -> Result<Vec<u8>, FrameError> {
        STANDARD
            .decode(data)
            .map_err(|err| FrameError::Base64(err.to_string()))
    }

    /// Builds a validated `resize` frame.
    pub fn resize(cols: u16, rows: u16) -> Result<Self, FrameError> {
        let frame = Self::Resize { cols, rows };
        frame.validate()?;
        Ok(frame)
    }

    /// Checks the frame invariants (currently the `resize` bounds and the
    /// base64 payload of `stdin` / `stdout`).
    pub fn validate(&self) -> Result<(), FrameError> {
        match self {
            Self::Resize { cols, rows } => {
                if (*cols < MIN_DIMENSION || *cols > MAX_DIMENSION)
                    || (*rows < MIN_DIMENSION || *rows > MAX_DIMENSION)
                {
                    return Err(FrameError::Resize {
                        cols: *cols,
                        rows: *rows,
                    });
                }
            }
            Self::Stdin { data } | Self::Stdout { data } => {
                Self::decode_data(data)?;
            }
            Self::Exit { .. } => {}
        }
        Ok(())
    }

    /// Serialises the frame to one JSON text message.
    pub fn encode(&self) -> String {
        serde_json::to_string(self).expect("a Frame always serialises to JSON")
    }

    /// Parses and validates one JSON text message.
    pub fn decode(text: &str) -> Result<Self, FrameError> {
        let frame: Self =
            serde_json::from_str(text).map_err(|err| FrameError::Json(err.to_string()))?;
        frame.validate()?;
        Ok(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_frame_roundtrips_through_json() {
        let frames = vec![
            Frame::Stdin {
                data: Frame::encode_data(b"ls -la\r"),
            },
            Frame::Stdout {
                data: Frame::encode_data(&[0x1b, b'[', b'3', b'2', b'm', 0xff, 0x00]),
            },
            Frame::Resize {
                cols: 120,
                rows: 40,
            },
            Frame::Exit { code: Some(0) },
            Frame::Exit { code: None },
        ];

        for frame in &frames {
            let encoded = frame.encode();
            let decoded = Frame::decode(&encoded).expect("roundtrip must decode");
            assert_eq!(&decoded, frame, "roundtrip failed for {encoded}");
        }

        assert_eq!(
            Frame::Resize { cols: 80, rows: 24 }.encode(),
            r#"{"type":"resize","cols":80,"rows":24}"#
        );
        assert_eq!(
            Frame::Exit { code: None }.encode(),
            r#"{"type":"exit","code":null}"#
        );
    }

    #[test]
    fn stdin_and_stdout_carry_raw_bytes_through_base64() {
        let raw = b"\x1b[1;31mhello\x00world\xff";
        let data = Frame::encode_data(raw);
        assert_eq!(Frame::decode_data(&data).unwrap(), raw);

        let frame = Frame::Stdout { data };
        let decoded = Frame::decode(&frame.encode()).unwrap();
        let Frame::Stdout { data } = decoded else {
            panic!("expected a stdout frame");
        };
        assert_eq!(Frame::decode_data(&data).unwrap(), raw);
    }

    #[test]
    fn resize_dimensions_are_validated() {
        assert!(Frame::resize(1, 1).is_ok());
        assert!(Frame::resize(MAX_DIMENSION, MAX_DIMENSION).is_ok());

        for (cols, rows) in [
            (0, 24),
            (80, 0),
            (0, 0),
            (MAX_DIMENSION + 1, 24),
            (80, MAX_DIMENSION + 1),
        ] {
            assert_eq!(
                Frame::resize(cols, rows),
                Err(FrameError::Resize { cols, rows }),
                "{cols}x{rows} must be refused"
            );
        }

        // Decoding a resize frame enforces the same bounds.
        let bad = r#"{"type":"resize","cols":0,"rows":24}"#;
        assert_eq!(
            Frame::decode(bad),
            Err(FrameError::Resize { cols: 0, rows: 24 })
        );
    }

    #[test]
    fn malformed_frames_are_rejected() {
        assert!(matches!(
            Frame::decode("not json"),
            Err(FrameError::Json(_))
        ));
        assert!(matches!(
            Frame::decode(r#"{"type":"unknown"}"#),
            Err(FrameError::Json(_))
        ));
        assert!(matches!(
            Frame::decode(r#"{"type":"stdin","data":"not base64!!"}"#),
            Err(FrameError::Base64(_))
        ));
    }
}

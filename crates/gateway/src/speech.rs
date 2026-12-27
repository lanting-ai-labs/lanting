//! Text-to-speech synthesis for voice mode.
//!
//! Speech recognition runs on the device (NSH's `speech` module); this module
//! covers the output half. Text is sent to OpenAI's `/audio/speech`, the
//! encoded clip is stored in `generated_media`, and the client plays it from
//! the returned token-scoped URL.

use serde::{Deserialize, Serialize};

/// Default text-to-speech model.
pub const DEFAULT_SPEECH_MODEL: &str = "gpt-4o-mini-tts";
/// Default voice.
pub const DEFAULT_SPEECH_VOICE: &str = "alloy";
/// Default container/codec.
pub const DEFAULT_SPEECH_FORMAT: &str = "mp3";
/// Default speech-to-text model.
pub const DEFAULT_TRANSCRIPTION_MODEL: &str = "gpt-4o-mini-transcribe";
/// Longest text accepted for one clip.
pub const MAX_SPEECH_CHARS: usize = 4096;
/// Audio formats accepted by the endpoint.
pub const SPEECH_FORMATS: &[&str] = &["mp3", "wav", "opus", "aac", "flac", "pcm"];

/// Validated synthesis request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpeechInput {
    /// Text to speak.
    pub input: String,
    /// Speech model identifier.
    pub model: String,
    /// Voice identifier.
    pub voice: String,
    /// Audio container/codec.
    pub format: String,
}

/// Stored clip returned to the client.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeechClip {
    /// Token-scoped media path (`/media/<token>`).
    pub url: String,
    /// MIME type of the clip.
    pub mime: String,
    /// Model that produced it.
    pub model: String,
    /// Voice that produced it.
    pub voice: String,
}

/// Audio uploaded for speech-to-text transcription.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioTranscriptionInput {
    /// Original file name.
    pub filename: String,
    /// MIME type of the audio.
    pub mime: String,
    /// Encoded audio bytes.
    pub bytes: Vec<u8>,
}

/// Why synthesis failed.
#[derive(Debug, thiserror::Error)]
pub enum SpeechError {
    /// No OpenAI credential is available for the space.
    #[error(
        "speech synthesis is not configured: add an OpenAI BYOK credential or set LANTING_OPENAI_API_KEY"
    )]
    NotConfigured,
    /// The provider call failed.
    #[error("speech synthesis failed: {0}")]
    Provider(String),
    /// BYOK decryption failed.
    #[error("speech credential error: {0}")]
    Credential(String),
    /// Persistence failed.
    #[error(transparent)]
    Store(#[from] lanting_store::StoreError),
}

/// Validates raw request fields and fills defaults.
pub fn normalize_speech_input(
    input: &str,
    model: Option<&str>,
    voice: Option<&str>,
    format: Option<&str>,
) -> Result<SpeechInput, String> {
    let input = input.trim();
    if input.is_empty() {
        return Err("input must not be empty".to_owned());
    }
    if input.chars().count() > MAX_SPEECH_CHARS {
        return Err(format!(
            "input must be at most {MAX_SPEECH_CHARS} characters"
        ));
    }
    let model = normalize_identifier(model, DEFAULT_SPEECH_MODEL, 64, "model")?;
    let voice = normalize_identifier(voice, DEFAULT_SPEECH_VOICE, 32, "voice")?;
    let format = format
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(DEFAULT_SPEECH_FORMAT)
        .to_ascii_lowercase();
    if !SPEECH_FORMATS.contains(&format.as_str()) {
        return Err(format!(
            "format must be one of {}",
            SPEECH_FORMATS.join(", ")
        ));
    }
    Ok(SpeechInput {
        input: input.to_owned(),
        model,
        voice,
        format,
    })
}

fn normalize_identifier(
    raw: Option<&str>,
    default: &str,
    max_len: usize,
    field: &str,
) -> Result<String, String> {
    let value = raw
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(default);
    if value.len() > max_len
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':'))
    {
        return Err(format!(
            "{field} must be at most {max_len} characters of letters, digits, '-', '_', '.' or ':'"
        ));
    }
    Ok(value.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speech_input_defaults_and_validates() {
        let input = normalize_speech_input("  hello  ", None, None, None).unwrap();
        assert_eq!(input.input, "hello");
        assert_eq!(input.model, DEFAULT_SPEECH_MODEL);
        assert_eq!(input.voice, DEFAULT_SPEECH_VOICE);
        assert_eq!(input.format, "mp3");

        let custom =
            normalize_speech_input("你好", Some("tts-1"), Some("nova"), Some("WAV")).unwrap();
        assert_eq!(custom.model, "tts-1");
        assert_eq!(custom.voice, "nova");
        assert_eq!(custom.format, "wav");

        assert!(normalize_speech_input("   ", None, None, None).is_err());
        assert!(normalize_speech_input("hi", None, Some("bad voice"), None).is_err());
        assert!(normalize_speech_input("hi", None, None, Some("ogg")).is_err());
        assert!(
            normalize_speech_input(&"a".repeat(MAX_SPEECH_CHARS + 1), None, None, None).is_err()
        );
    }
}

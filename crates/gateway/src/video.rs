//! Bounded video understanding preprocessing.
//!
//! Uploaded videos are not sent to model providers as opaque bytes. Instead,
//! `ffprobe` reads their metadata and `ffmpeg` extracts a small set of evenly
//! spaced JPEG frames plus a mono MP3 audio track. The gateway then feeds the
//! frames to vision models and transcribes the audio with the existing speech
//! pipeline.

use std::io::Write;
use std::path::Path;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use serde::Deserialize;
use tokio::process::Command;

/// Maximum raw video bytes accepted from a client or library file.
pub const MAX_VIDEO_BYTES: usize = 25 * 1024 * 1024;
/// Maximum supported video duration.
pub const MAX_VIDEO_DURATION_SECONDS: f64 = 600.0;
/// Maximum frames extracted from one video.
pub const MAX_VIDEO_FRAMES: usize = 4;

const MAX_FRAME_BYTES: usize = 2 * 1024 * 1024;
const MAX_AUDIO_BYTES: usize = 25 * 1024 * 1024;
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_STDERR_CHARS: usize = 600;

/// Audio extracted from a video, ready for speech-to-text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtractedAudio {
    /// Audio MIME type.
    pub mime: String,
    /// Encoded audio bytes.
    pub bytes: Vec<u8>,
}

/// Visible context extracted from one video attachment.
#[derive(Clone, Debug, PartialEq)]
pub struct ProcessedVideo {
    /// Video duration in seconds, when reported by the container.
    pub duration_seconds: Option<f64>,
    /// Display width of the first video stream.
    pub width: Option<u32>,
    /// Display height of the first video stream.
    pub height: Option<u32>,
    /// JPEG data URLs in chronological order.
    pub frames: Vec<String>,
    /// Extracted audio track, when present.
    pub audio: Option<ExtractedAudio>,
}

/// Why a video attachment could not be processed.
#[derive(Debug, thiserror::Error)]
pub enum VideoError {
    /// The uploaded file is empty, unsupported or outside the configured limits.
    #[error("invalid video: {0}")]
    InvalidInput(String),
    /// The configured media toolchain is not available.
    #[error("video processor unavailable: {0}")]
    Unavailable(String),
    /// A media tool failed or timed out.
    #[error("video processing failed: {0}")]
    Processing(String),
}

/// Extracts model-ready context from an uploaded video.
#[async_trait]
pub trait VideoProcessor: Send + Sync {
    /// Processes one video payload.
    async fn process(&self, mime: &str, bytes: &[u8]) -> Result<ProcessedVideo, VideoError>;
}

/// Environment-configured `ffmpeg`/`ffprobe` implementation.
#[derive(Clone, Debug)]
pub struct FfmpegVideoProcessor {
    ffmpeg: String,
    ffprobe: String,
}

impl Default for FfmpegVideoProcessor {
    fn default() -> Self {
        Self::from_env()
    }
}

impl FfmpegVideoProcessor {
    /// Builds the processor from `LANTING_FFMPEG_BIN` and
    /// `LANTING_FFPROBE_BIN`.
    pub fn from_env() -> Self {
        Self {
            ffmpeg: std::env::var("LANTING_FFMPEG_BIN")
                .ok()
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| "ffmpeg".to_owned()),
            ffprobe: std::env::var("LANTING_FFPROBE_BIN")
                .ok()
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| "ffprobe".to_owned()),
        }
    }

    /// Builds a processor with explicit binary names.
    pub fn new(ffmpeg: impl Into<String>, ffprobe: impl Into<String>) -> Self {
        Self {
            ffmpeg: ffmpeg.into(),
            ffprobe: ffprobe.into(),
        }
    }
}

#[async_trait]
impl VideoProcessor for FfmpegVideoProcessor {
    async fn process(&self, mime: &str, bytes: &[u8]) -> Result<ProcessedVideo, VideoError> {
        if bytes.is_empty() {
            return Err(VideoError::InvalidInput("video is empty".to_owned()));
        }
        if bytes.len() > MAX_VIDEO_BYTES {
            return Err(VideoError::InvalidInput(format!(
                "video exceeds {MAX_VIDEO_BYTES} bytes"
            )));
        }
        let mut temp = tempfile::Builder::new()
            .prefix("lanting-video-")
            .suffix(video_extension(mime))
            .tempfile()
            .map_err(|err| VideoError::Processing(format!("could not create temp file: {err}")))?;
        temp.write_all(bytes)
            .map_err(|err| VideoError::Processing(format!("could not write temp file: {err}")))?;
        temp.flush()
            .map_err(|err| VideoError::Processing(format!("could not flush temp file: {err}")))?;
        let path = temp.path().to_path_buf();

        let probe_output = run_command(
            &self.ffprobe,
            &[
                "-v".to_owned(),
                "error".to_owned(),
                "-print_format".to_owned(),
                "json".to_owned(),
                "-show_entries".to_owned(),
                "format=duration:stream=codec_type,width,height,duration".to_owned(),
                path.to_string_lossy().into_owned(),
            ],
        )
        .await?;
        let info = parse_probe_json(&probe_output)?;
        if info
            .duration_seconds
            .is_some_and(|duration| duration > MAX_VIDEO_DURATION_SECONDS)
        {
            return Err(VideoError::InvalidInput(format!(
                "video exceeds {MAX_VIDEO_DURATION_SECONDS:.0} seconds"
            )));
        }
        if !info.has_video {
            return Err(VideoError::InvalidInput(
                "file has no video stream".to_owned(),
            ));
        }

        let mut frames = Vec::new();
        for timestamp in sample_timestamps(info.duration_seconds) {
            let output = run_command(
                &self.ffmpeg,
                &[
                    "-hide_banner".to_owned(),
                    "-loglevel".to_owned(),
                    "error".to_owned(),
                    "-nostdin".to_owned(),
                    "-ss".to_owned(),
                    format!("{timestamp:.3}"),
                    "-i".to_owned(),
                    path.to_string_lossy().into_owned(),
                    "-frames:v".to_owned(),
                    "1".to_owned(),
                    "-vf".to_owned(),
                    "scale=w='min(768,iw)':h=-2".to_owned(),
                    "-q:v".to_owned(),
                    "5".to_owned(),
                    "-f".to_owned(),
                    "image2pipe".to_owned(),
                    "-vcodec".to_owned(),
                    "mjpeg".to_owned(),
                    "pipe:1".to_owned(),
                ],
            )
            .await;
            if let Ok(frame) = output
                && !frame.is_empty()
                && frame.len() <= MAX_FRAME_BYTES
            {
                frames.push(format!(
                    "data:image/jpeg;base64,{}",
                    base64::engine::general_purpose::STANDARD.encode(frame)
                ));
            }
        }
        if frames.is_empty() {
            return Err(VideoError::Processing(
                "ffmpeg could not extract any video frames".to_owned(),
            ));
        }

        let audio = if info.has_audio {
            extract_audio(&self.ffmpeg, &path).await
        } else {
            None
        };
        Ok(ProcessedVideo {
            duration_seconds: info.duration_seconds,
            width: info.width,
            height: info.height,
            frames,
            audio,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
struct ProbeInfo {
    duration_seconds: Option<f64>,
    width: Option<u32>,
    height: Option<u32>,
    has_video: bool,
    has_audio: bool,
}

#[derive(Debug, Deserialize)]
struct RawProbe {
    #[serde(default)]
    streams: Vec<RawStream>,
    #[serde(default)]
    format: RawFormat,
}

#[derive(Debug, Default, Deserialize)]
struct RawFormat {
    #[serde(default)]
    duration: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawStream {
    #[serde(default)]
    codec_type: String,
    #[serde(default)]
    width: Option<u32>,
    #[serde(default)]
    height: Option<u32>,
    #[serde(default)]
    duration: Option<String>,
}

fn parse_probe_json(bytes: &[u8]) -> Result<ProbeInfo, VideoError> {
    let raw: RawProbe = serde_json::from_slice(bytes)
        .map_err(|err| VideoError::Processing(format!("invalid ffprobe output: {err}")))?;
    let video = raw
        .streams
        .iter()
        .find(|stream| stream.codec_type == "video");
    let has_audio = raw
        .streams
        .iter()
        .any(|stream| stream.codec_type == "audio");
    let duration_seconds = raw
        .format
        .duration
        .as_deref()
        .and_then(|value| value.parse::<f64>().ok())
        .or_else(|| {
            video
                .and_then(|stream| stream.duration.as_deref())
                .and_then(|value| value.parse::<f64>().ok())
        })
        .filter(|duration| duration.is_finite() && *duration > 0.0);
    Ok(ProbeInfo {
        duration_seconds,
        width: video.and_then(|stream| stream.width),
        height: video.and_then(|stream| stream.height),
        has_video: video.is_some(),
        has_audio,
    })
}

fn sample_timestamps(duration_seconds: Option<f64>) -> Vec<f64> {
    let Some(duration) = duration_seconds.filter(|value| value.is_finite() && *value > 0.0) else {
        return vec![0.0];
    };
    let count = if duration < 2.0 {
        1
    } else if duration < 6.0 {
        3
    } else {
        MAX_VIDEO_FRAMES
    };
    (0..count)
        .map(|index| duration * (index as f64 + 0.5) / count as f64)
        .collect()
}

async fn extract_audio(ffmpeg: &str, path: &Path) -> Option<ExtractedAudio> {
    let output = run_command(
        ffmpeg,
        &[
            "-hide_banner".to_owned(),
            "-loglevel".to_owned(),
            "error".to_owned(),
            "-nostdin".to_owned(),
            "-i".to_owned(),
            path.to_string_lossy().into_owned(),
            "-map".to_owned(),
            "0:a:0".to_owned(),
            "-vn".to_owned(),
            "-ac".to_owned(),
            "1".to_owned(),
            "-ar".to_owned(),
            "16000".to_owned(),
            "-b:a".to_owned(),
            "32k".to_owned(),
            "-f".to_owned(),
            "mp3".to_owned(),
            "pipe:1".to_owned(),
        ],
    )
    .await
    .ok()?;
    if output.is_empty() || output.len() > MAX_AUDIO_BYTES {
        return None;
    }
    Some(ExtractedAudio {
        mime: "audio/mpeg".to_owned(),
        bytes: output,
    })
}

async fn run_command(program: &str, args: &[String]) -> Result<Vec<u8>, VideoError> {
    let mut command = Command::new(program);
    command.args(args).kill_on_drop(true);
    let output = tokio::time::timeout(COMMAND_TIMEOUT, command.output())
        .await
        .map_err(|_| VideoError::Processing(format!("{program} timed out")))?
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                VideoError::Unavailable(format!("{program} was not found"))
            } else {
                VideoError::Processing(format!("{program} failed to start: {err}"))
            }
        })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr: String = stderr.chars().take(MAX_STDERR_CHARS).collect();
        return Err(VideoError::Processing(format!(
            "{program} exited with {}: {}",
            output.status,
            stderr.trim()
        )));
    }
    Ok(output.stdout)
}

fn video_extension(mime: &str) -> &'static str {
    match mime {
        "video/quicktime" => ".mov",
        "video/webm" => ".webm",
        "video/x-matroska" => ".mkv",
        "video/x-msvideo" => ".avi",
        "video/mpeg" => ".mpeg",
        "video/ogg" => ".ogv",
        _ => ".mp4",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_json_extracts_dimensions_duration_and_audio() {
        let info = parse_probe_json(
            br#"{
                "streams": [
                    {"codec_type": "video", "width": 1920, "height": 1080, "duration": "12.5"},
                    {"codec_type": "audio"}
                ],
                "format": {"duration": "12.75"}
            }"#,
        )
        .expect("probe");
        assert_eq!(info.width, Some(1920));
        assert_eq!(info.height, Some(1080));
        assert_eq!(info.duration_seconds, Some(12.75));
        assert!(info.has_video);
        assert!(info.has_audio);
    }

    #[test]
    fn timestamps_are_bounded_and_ordered() {
        let timestamps = sample_timestamps(Some(20.0));
        assert_eq!(timestamps.len(), MAX_VIDEO_FRAMES);
        assert!(timestamps.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(timestamps.iter().all(|value| *value > 0.0 && *value < 20.0));
        assert_eq!(sample_timestamps(None), vec![0.0]);
    }

    #[tokio::test]
    async fn ffmpeg_processor_extracts_frames_and_audio_when_available() {
        if Command::new("ffmpeg")
            .arg("-version")
            .output()
            .await
            .is_err()
        {
            return;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let sample = dir.path().join("sample.mp4");
        let status = Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=320x180:rate=10:duration=1",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=1",
                "-shortest",
                "-c:v",
                "mpeg4",
                "-c:a",
                "aac",
                "-b:a",
                "64k",
            ])
            .arg(&sample)
            .status()
            .await
            .expect("generate sample video");
        if !status.success() {
            return;
        }
        let bytes = std::fs::read(&sample).expect("read sample");
        let processed = FfmpegVideoProcessor::default()
            .process("video/mp4", &bytes)
            .await
            .expect("process video");
        assert!(!processed.frames.is_empty());
        assert!(processed.frames[0].starts_with("data:image/jpeg;base64,"));
        assert!(processed.audio.is_some());
        assert_eq!(processed.width, Some(320));
        assert_eq!(processed.height, Some(180));
    }
}

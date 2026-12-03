//! Media inspection with `ffprobe`.
//!
//! This runs `ffprobe -print_format json -show_format -show_streams` through
//! the same process runner as ffmpeg, so probes get the same
//! guarantees: timeout, cancellation, no stdin, and the child is always
//! reaped. (The previous `ffprobe`-crate implementation had no timeout, so
//! probing a slow network URL could hang forever.)

use std::ffi::OsString;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::FfmpegError;
use crate::exec::{self, CancelOnDrop, ExecOptions};

/// The program name used for probing (resolved via `PATH`).
pub const FFPROBE: &str = "ffprobe";

/// Options for a probe.
#[derive(Debug, Clone, Default)]
pub struct ProbeOptions {
    /// Stop ffprobe if it runs longer than this. `None` (the default) means
    /// no limit.
    pub timeout: Option<Duration>,
}

/// A summary of a probed media file.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct MediaInfo {
    /// Container format name(s), e.g. `"mov,mp4,m4a,3gp,3g2,mj2"`.
    pub format_name: Option<String>,
    /// Duration in seconds, if known.
    pub duration_secs: Option<f64>,
    /// File size in bytes, if known.
    pub size_bytes: Option<u64>,
    /// Overall bitrate in bits per second, if known.
    pub bit_rate_bps: Option<u64>,
    /// Streams in index order.
    pub streams: Vec<StreamInfo>,
}

/// A summary of one stream in a probed file.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct StreamInfo {
    /// Stream index within the container.
    pub index: i64,
    /// `"video"`, `"audio"`, `"subtitle"`, `"data"` or `"attachment"`.
    pub codec_type: Option<String>,
    /// Codec name, e.g. `"h264"`, `"aac"`.
    pub codec_name: Option<String>,
    /// Width in pixels (video).
    pub width: Option<i64>,
    /// Height in pixels (video).
    pub height: Option<i64>,
    /// Pixel format, e.g. `"yuv420p"` (video).
    pub pix_fmt: Option<String>,
    /// Average frame rate as a fraction string, e.g. `"25/1"` (video).
    pub avg_frame_rate: Option<String>,
    /// Sample rate in Hz (audio).
    pub sample_rate: Option<u32>,
    /// Channel count (audio).
    pub channels: Option<i64>,
    /// Stream duration in seconds, if known.
    pub duration_secs: Option<f64>,
    /// Stream bitrate in bits per second, if known.
    pub bit_rate_bps: Option<u64>,
}

// ffprobe's JSON reports most numbers as strings ("duration": "2.000000");
// the raw structs mirror that exactly, and conversion happens below.
#[derive(Debug, Default, Deserialize)]
struct RawProbe {
    #[serde(default)]
    format: Option<RawFormat>,
    #[serde(default)]
    streams: Vec<RawStream>,
}

#[derive(Debug, Default, Deserialize)]
struct RawFormat {
    format_name: Option<String>,
    duration: Option<String>,
    size: Option<String>,
    bit_rate: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct RawStream {
    #[serde(default)]
    index: i64,
    codec_type: Option<String>,
    codec_name: Option<String>,
    width: Option<i64>,
    height: Option<i64>,
    pix_fmt: Option<String>,
    avg_frame_rate: Option<String>,
    sample_rate: Option<String>,
    channels: Option<i64>,
    duration: Option<String>,
    bit_rate: Option<String>,
}

fn num<T: std::str::FromStr>(s: Option<&String>) -> Option<T> {
    s.and_then(|v| v.trim().parse().ok())
}

impl MediaInfo {
    /// The subset of this probe that [`crate::effects::plan`] needs.
    pub fn stream_info(&self) -> crate::effects::StreamInfo {
        let video = self.streams.iter().find(|s| s.codec_type.as_deref() == Some("video"));
        let fps = video.and_then(|v| v.avg_frame_rate.as_deref()).and_then(parse_rate);
        crate::effects::StreamInfo {
            duration_secs: self.duration_secs,
            width: video.and_then(|v| v.width).and_then(|w| u32::try_from(w).ok()),
            height: video.and_then(|v| v.height).and_then(|h| u32::try_from(h).ok()),
            fps,
            has_video: video.is_some(),
            has_audio: self.streams.iter().any(|s| s.codec_type.as_deref() == Some("audio")),
        }
    }

    /// Codec name of the first audio stream, if any.
    pub fn audio_codec(&self) -> Option<&str> {
        self.streams
            .iter()
            .find(|s| s.codec_type.as_deref() == Some("audio"))
            .and_then(|s| s.codec_name.as_deref())
    }
}

/// Parse an ffprobe rate like `"24/1"` or `"30000/1001"`; `None` for `0/0`.
fn parse_rate(rate: &str) -> Option<f64> {
    let (n, d) = rate.split_once('/').unwrap_or((rate, "1"));
    let (n, d): (f64, f64) = (n.trim().parse().ok()?, d.trim().parse().ok()?);
    (d > 0.0 && n > 0.0).then(|| n / d).filter(|f| f.is_finite())
}

/// Convert ffprobe's `-print_format json` output into a [`MediaInfo`].
///
/// # Errors
///
/// [`FfmpegError::ProbeParse`] if the text isn't the expected JSON shape.
pub fn parse_ffprobe_json(json: &str) -> Result<MediaInfo, FfmpegError> {
    let raw: RawProbe = serde_json::from_str(json).map_err(|e| FfmpegError::ProbeParse(e.to_string()))?;
    let format = raw.format.unwrap_or_default();
    Ok(MediaInfo {
        format_name: format.format_name,
        duration_secs: num(format.duration.as_ref()).filter(|d: &f64| d.is_finite()),
        size_bytes: num(format.size.as_ref()),
        bit_rate_bps: num(format.bit_rate.as_ref()),
        streams: raw
            .streams
            .into_iter()
            .map(|s| StreamInfo {
                index: s.index,
                codec_type: s.codec_type,
                codec_name: s.codec_name,
                width: s.width,
                height: s.height,
                pix_fmt: s.pix_fmt,
                avg_frame_rate: s.avg_frame_rate,
                sample_rate: num(s.sample_rate.as_ref()),
                channels: s.channels,
                duration_secs: num(s.duration.as_ref()).filter(|d: &f64| d.is_finite()),
                bit_rate_bps: num(s.bit_rate.as_ref()),
            })
            .collect(),
    })
}

fn probe_args(path: &Path) -> Vec<OsString> {
    let mut args: Vec<OsString> = [
        "-hide_banner",
        "-v",
        "error",
        "-print_format",
        "json",
        "-show_format",
        "-show_streams",
        "-i",
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    // Passed as an OsString, so non-UTF-8 paths are preserved exactly.
    args.push(path.as_os_str().to_owned());
    args
}

/// Probe a media file (no timeout).
///
/// # Errors
///
/// See [`probe_with`].
pub async fn probe(path: impl AsRef<Path>) -> Result<MediaInfo, FfmpegError> {
    probe_with(path, ProbeOptions::default()).await
}

/// Probe a media file with `options`. If the returned future is dropped
/// early, ffprobe is killed.
///
/// # Errors
///
/// [`FfmpegError::Spawn`] if ffprobe isn't available,
/// [`FfmpegError::NonZeroExit`] if it reports an error (e.g. the file doesn't
/// exist or isn't media), [`FfmpegError::TimedOut`], or
/// [`FfmpegError::ProbeParse`].
pub async fn probe_with(path: impl AsRef<Path>, options: ProbeOptions) -> Result<MediaInfo, FfmpegError> {
    let path = path.as_ref().to_path_buf();
    let cancel = Arc::new(AtomicBool::new(false));
    let _kill_if_dropped = CancelOnDrop(cancel.clone());
    tokio::task::spawn_blocking(move || probe_blocking_inner(&path, &options, Some(cancel)))
        .await
        .map_err(|e| FfmpegError::Internal(format!("ffprobe task failed: {e}")))?
}

/// Blocking version of [`probe_with`].
///
/// # Errors
///
/// See [`probe_with`].
pub fn probe_blocking(path: impl AsRef<Path>, options: &ProbeOptions) -> Result<MediaInfo, FfmpegError> {
    probe_blocking_inner(path.as_ref(), options, None)
}

fn probe_blocking_inner(
    path: &Path,
    options: &ProbeOptions,
    cancel: Option<Arc<AtomicBool>>,
) -> Result<MediaInfo, FfmpegError> {
    let exec_options = ExecOptions {
        timeout: options.timeout,
        cancel,
        env: Vec::new(),
    };
    let mut json = String::new();
    let outcome = exec::run_process(FFPROBE, &probe_args(path), &exec_options, |line| {
        json.push_str(line);
        json.push('\n');
    })
    .map_err(|e| FfmpegError::from_exec(FFPROBE, e))?;

    if !outcome.status.success() {
        return Err(FfmpegError::NonZeroExit {
            program: FFPROBE,
            status: outcome.status.code().unwrap_or(-1),
            stderr_tail: outcome.stderr_tail,
        });
    }
    parse_ffprobe_json(&json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_ffprobe_output() {
        // Trimmed from real ffprobe 6.1 output for a 1s testsrc + sine file.
        let json = r#"{
            "streams": [
                {"index": 0, "codec_name": "h264", "codec_type": "video", "width": 320, "height": 240,
                 "pix_fmt": "yuv444p", "avg_frame_rate": "25/1", "duration": "1.000000", "bit_rate": "47336",
                 "disposition": {"default": 1}},
                {"index": 1, "codec_name": "aac", "codec_type": "audio", "sample_rate": "44100", "channels": 1}
            ],
            "format": {"format_name": "mov,mp4,m4a,3gp,3g2,mj2", "duration": "1.000000", "size": "18884", "bit_rate": "151072"}
        }"#;
        let info = parse_ffprobe_json(json).unwrap();
        assert_eq!(info.format_name.as_deref(), Some("mov,mp4,m4a,3gp,3g2,mj2"));
        assert_eq!(info.duration_secs, Some(1.0));
        assert_eq!(info.size_bytes, Some(18884));
        assert_eq!(info.streams.len(), 2);
        assert_eq!(info.streams[0].width, Some(320));
        assert_eq!(info.streams[0].bit_rate_bps, Some(47336));
        assert_eq!(info.streams[1].sample_rate, Some(44100));
    }

    #[test]
    fn tolerates_missing_format_and_na_values() {
        let info = parse_ffprobe_json(r#"{"streams": [{"index": 0, "duration": "N/A"}]}"#).unwrap();
        assert_eq!(info.format_name, None);
        assert_eq!(info.streams[0].duration_secs, None);
    }

    #[test]
    fn stream_info_and_rates() {
        let json = r#"{"streams":[{"index":0,"codec_type":"video","width":1344,"height":768,"avg_frame_rate":"24/1"},
                                  {"index":1,"codec_type":"audio","codec_name":"aac"}],
                      "format":{"duration":"119.676"}}"#;
        let info = parse_ffprobe_json(json).unwrap();
        let s = info.stream_info();
        assert_eq!((s.width, s.height, s.fps), (Some(1344), Some(768), Some(24.0)));
        assert!(s.has_video && s.has_audio);
        assert_eq!(info.audio_codec(), Some("aac"));
        assert_eq!(parse_rate("30000/1001").map(|f| (f * 1000.0).round()), Some(29970.0));
        assert_eq!(parse_rate("0/0"), None);
    }

    #[test]
    fn rejects_non_json() {
        assert!(matches!(
            parse_ffprobe_json("not json"),
            Err(FfmpegError::ProbeParse(_))
        ));
    }
}

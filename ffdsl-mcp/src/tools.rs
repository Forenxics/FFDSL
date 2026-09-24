//! Request/response types for the MCP tools, and turning a request into a
//! validated [`ffdsl::Pipeline`]. Kept apart from `server.rs` so it can be
//! tested without the MCP transport.
//!
//! v1 exposes a single-input/single-output request shape. Multi-input
//! pipelines are available through the `ffdsl` crate directly.

use ffdsl::{Input, Output, Pipeline};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::policy::{check_crf, check_distinct, check_token, InputSource, Policy};

/// Parameters shared by `ffmpeg_build_command` and `ffmpeg_run`.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct PipelineRequest {
    /// Absolute path of the input media file (or a URL, if the server allows
    /// URLs).
    pub input: String,
    /// Absolute path of the output file to create. Its extension picks the
    /// container (e.g. .mp4, .mkv, .mp3). Must be a media file extension.
    pub output: String,
    /// Video codec, e.g. "libx264", "libx265", "copy". Omit to let ffmpeg
    /// choose from the output extension.
    #[serde(default)]
    pub video_codec: Option<String>,
    /// Audio codec, e.g. "aac", "libopus", "copy".
    #[serde(default)]
    pub audio_codec: Option<String>,
    /// Constant rate factor (quality-based encoding; lower = better quality,
    /// larger file). x264/x265: 0-51, typically 18-28. AV1/VP9: up to 63.
    #[serde(default)]
    pub crf: Option<u8>,
    /// Target video bitrate, e.g. "4M".
    #[serde(default)]
    pub video_bitrate: Option<String>,
    /// Target audio bitrate, e.g. "192k".
    #[serde(default)]
    pub audio_bitrate: Option<String>,
    /// Output resolution, e.g. "1280x720".
    #[serde(default)]
    pub resolution: Option<String>,
    /// Output frame rate, e.g. "30" or "30000/1001".
    #[serde(default)]
    pub frame_rate: Option<String>,
    /// Encoder preset, e.g. "fast", "medium", "slow".
    #[serde(default)]
    pub preset: Option<String>,
    /// Pixel format, e.g. "yuv420p" (for maximum player compatibility).
    #[serde(default)]
    pub pixel_format: Option<String>,
    /// Start reading the input at this time, e.g. "00:00:10" or "10.5".
    #[serde(default)]
    pub seek: Option<String>,
    /// Limit the output duration, e.g. "30" (seconds) or "00:00:30".
    #[serde(default)]
    pub duration: Option<String>,
    /// Raw -filter_complex graph, for edits beyond transcode/trim/resize.
    /// Only accepted if the server enables it, and only with allowlisted
    /// filters. Use "[0:v]"/"[0:a]" for the input streams, and map the
    /// graph's output labels by also setting `map`.
    #[serde(default)]
    pub filter_complex: Option<String>,
    /// Streams or filter labels to include, e.g. ["[v]", "0:a"]. Usually
    /// only needed together with filter_complex.
    #[serde(default)]
    pub map: Vec<String>,
    /// Replace the output file if it already exists. Defaults to false, in
    /// which case an existing output makes the run fail without changing
    /// anything.
    #[serde(default)]
    pub overwrite: bool,
}

/// Parameters for `ffmpeg_probe`.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct ProbeRequest {
    /// Absolute path of the media file to inspect (or a URL, if the server
    /// allows URLs).
    pub path: String,
}

/// Result of `ffmpeg_build_command`.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct BuildCommandResult {
    /// The command, quoted for display.
    pub command: String,
    /// The exact argument vector ffmpeg_run would execute, program first.
    /// No shell is involved.
    pub argv: Vec<String>,
    /// Always false: nothing was executed.
    pub executed: bool,
    /// Things that would make ffmpeg_run fail or behave unexpectedly, e.g.
    /// an existing output file without overwrite.
    pub warnings: Vec<String>,
}

/// Validate `req` against `policy` and build the pipeline.
///
/// # Errors
///
/// A message suitable for the model, naming the offending field.
pub fn build_pipeline(req: &PipelineRequest, policy: &Policy) -> Result<Pipeline, String> {
    let source = policy.check_input(&req.input)?;
    let output_path = policy.check_output(&req.output)?;
    if let InputSource::Local(path) = &source {
        check_distinct(path, &output_path)?;
    }

    let tokens = [
        ("video_codec", &req.video_codec),
        ("audio_codec", &req.audio_codec),
        ("video_bitrate", &req.video_bitrate),
        ("audio_bitrate", &req.audio_bitrate),
        ("resolution", &req.resolution),
        ("frame_rate", &req.frame_rate),
        ("preset", &req.preset),
        ("pixel_format", &req.pixel_format),
        ("seek", &req.seek),
        ("duration", &req.duration),
    ];
    for (field, value) in tokens {
        if let Some(value) = value {
            check_token(field, value)?;
        }
    }
    if let Some(crf) = req.crf {
        check_crf(crf)?;
    }
    for selector in &req.map {
        let bare = selector.trim_start_matches('[').trim_end_matches(']');
        check_token("map", bare)?;
    }
    if let Some(graph) = &req.filter_complex {
        policy.check_filter_complex(graph)?;
    }

    let mut input = match source {
        // Local inputs may only use the file protocol, so a playlist-like
        // file can't make ffmpeg fetch URLs or use protocols like concat:.
        InputSource::Local(path) => Input::new(path).protocol_whitelist("file"),
        InputSource::Url(url) => Input::new(url),
    };
    if let Some(seek) = &req.seek {
        input = input.seek(seek.clone());
    }

    let mut output = Output::new(output_path).overwrite(req.overwrite);
    if let Some(graph) = &req.filter_complex {
        output = output.filter_complex(graph.clone());
    }
    for selector in &req.map {
        output = output.map(selector.clone());
    }
    if let Some(v) = &req.video_codec {
        output = output.video_codec(v.clone());
    }
    if let Some(v) = &req.audio_codec {
        output = output.audio_codec(v.clone());
    }
    if let Some(v) = req.crf {
        output = output.crf(v);
    }
    if let Some(v) = &req.video_bitrate {
        output = output.video_bitrate(v.clone());
    }
    if let Some(v) = &req.audio_bitrate {
        output = output.audio_bitrate(v.clone());
    }
    if let Some(v) = &req.resolution {
        output = output.resolution(v.clone());
    }
    if let Some(v) = &req.frame_rate {
        output = output.frame_rate(v.clone());
    }
    if let Some(v) = &req.preset {
        output = output.preset(v.clone());
    }
    if let Some(v) = &req.pixel_format {
        output = output.pixel_format(v.clone());
    }
    if let Some(v) = &req.duration {
        output = output.duration(v.clone());
    }

    Ok(Pipeline::new().input(input).output(output))
}

/// Describe `pipeline` for `ffmpeg_build_command` without running it.
pub fn describe(pipeline: &Pipeline) -> BuildCommandResult {
    let warnings = pipeline
        .blocked_outputs()
        .into_iter()
        .map(|p| {
            format!(
                "{} already exists and overwrite is false: ffmpeg_run would refuse to run. Set overwrite=true to replace it.",
                p.display()
            )
        })
        .collect();
    BuildCommandResult {
        command: pipeline.to_command_string(),
        argv: pipeline.argv(),
        executed: false,
        warnings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn request(input: &str, output: &str) -> PipelineRequest {
        serde_json::from_value(serde_json::json!({ "input": input, "output": output })).unwrap()
    }

    fn fixture(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ffdsl-tools-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("in.mp4"), b"x").unwrap();
        dir
    }

    #[test]
    fn builds_a_whitelisted_pipeline_with_exact_argv() {
        let dir = fixture("ok");
        let input = dir.join("in.mp4");
        let output = dir.join("out.mkv");
        let mut req = request(&input.to_string_lossy(), &output.to_string_lossy());
        req.video_codec = Some("libx264".into());
        req.crf = Some(23);

        let pipeline = build_pipeline(&req, &Policy::default()).unwrap();
        let args = pipeline.to_args();
        let whitelist = args.iter().position(|a| a == "-protocol_whitelist").unwrap();
        assert_eq!(args[whitelist + 1], "file");
        assert!(whitelist < args.iter().position(|a| a == "-i").unwrap());
        assert!(args.contains(&"-n".to_string()));

        let described = describe(&pipeline);
        assert!(!described.executed);
        assert_eq!(described.argv[0], "ffmpeg");
        assert!(described.warnings.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn warns_about_existing_output_without_overwrite() {
        let dir = fixture("warn");
        let input = dir.join("in.mp4");
        let output = dir.join("out.mp4");
        std::fs::write(&output, b"x").unwrap();
        let req = request(&input.to_string_lossy(), &output.to_string_lossy());
        let described = describe(&build_pipeline(&req, &Policy::default()).unwrap());
        assert_eq!(described.warnings.len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rejects_bad_fields_with_field_names() {
        let dir = fixture("bad");
        let input = dir.join("in.mp4").to_string_lossy().into_owned();
        let output = dir.join("out.mp4").to_string_lossy().into_owned();
        let policy = Policy::default();

        let mut req = request(&input, &output);
        req.video_codec = Some("libx264 -f".into());
        assert!(build_pipeline(&req, &policy).unwrap_err().contains("video_codec"));

        let mut req = request(&input, &output);
        req.crf = Some(99);
        assert!(build_pipeline(&req, &policy).unwrap_err().contains("crf"));

        let mut req = request(&input, &output);
        req.filter_complex = Some("[0:v]hflip[v]".into());
        assert!(build_pipeline(&req, &policy).unwrap_err().contains("FFDSL_ALLOW_FILTER_COMPLEX"));

        let req = request(&input, &input);
        assert!(build_pipeline(&req, &policy).unwrap_err().contains("same file"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

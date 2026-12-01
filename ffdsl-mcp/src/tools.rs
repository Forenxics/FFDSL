//! Request/response types for the MCP tools, and turning a request into a
//! validated [`ffdsl::Pipeline`]. Kept apart from `server.rs` so it can be
//! tested without the MCP transport.
//!
//! Requests are handled in two steps:
//! 1. [`validate`] checks every path against the [`Policy`] and returns
//!    the inputs that need probing.
//! 2. The server probes them, and [`build_pipeline`] (or one of the
//!    recipe builders) turns the request plus probe results into a
//!    pipeline.
//!
//! This keeps all path checks before any process runs, and keeps this
//! module free of async code.

use std::path::{Path, PathBuf};

use ffdsl::effects::{self, AudioTrack, Composition, Effects, ImageOverlay, Plan, StreamInfo};
use ffdsl::recipes;
use ffdsl::{Input, Output, Pipeline};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::hw::{self, HwFamily};
use crate::jobs::{JobMeta, JobStatus};
use crate::policy::{check_crf, check_distinct, check_token, InputSource, Policy};

/// Image extensions accepted for `overlay.path`.
const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "bmp", "gif", "tif", "tiff"];
/// Most clips `append` may list.
const MAX_APPEND: usize = 20;

/// Parameters shared by `ffmpeg_build_command` and `ffmpeg_run`.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct PipelineRequest {
    /// Absolute path of the main input media file (or a URL, if the server
    /// allows URLs).
    pub input: String,
    /// Absolute path of the output file to create. Its extension picks the
    /// container (e.g. .mp4, .mkv, .mp3). Must be a media file extension.
    pub output: String,
    /// Named effects: fit/frame, rotate, speed, reverse, colour, look,
    /// denoise, sharpen, vignette, grain, text, fades and audio effects.
    /// Prefer these over `filter_complex`.
    #[serde(default)]
    pub effects: Option<Effects>,
    /// Absolute paths of clips to play after the main input, in order.
    /// Every clip is scaled to the same frame (the `effects.fit` size or the
    /// main input's size).
    #[serde(default)]
    pub append: Vec<String>,
    /// An image (logo, watermark) placed over the video.
    #[serde(default)]
    pub overlay: Option<ImageOverlay>,
    /// A separate audio file to mix under, or replace, the original audio.
    #[serde(default)]
    pub audio_track: Option<AudioTrack>,
    /// Video codec, e.g. "libx264", "libx265", "copy". Omit to let ffmpeg
    /// choose from the output extension. Can't be "copy" with video effects.
    #[serde(default)]
    pub video_codec: Option<String>,
    /// Audio codec, e.g. "aac", "libopus", "copy". Can't be "copy" with audio
    /// effects.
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
    /// Output resolution without keeping the aspect ratio, e.g. "1280x720".
    /// For effects/compositions use `effects.fit` instead.
    #[serde(default)]
    pub resolution: Option<String>,
    /// Output frame rate, e.g. "30" or "30000/1001".
    #[serde(default)]
    pub frame_rate: Option<String>,
    /// Encoder preset, e.g. "fast", "medium", "slow".
    #[serde(default)]
    pub preset: Option<String>,
    /// Pixel format, e.g. "yuv420p". Defaults to yuv420p when effects are
    /// used, for maximum player compatibility.
    #[serde(default)]
    pub pixel_format: Option<String>,
    /// Start reading the main input at this time in seconds, e.g. "10.5" or
    /// "00:00:10".
    #[serde(default)]
    pub seek: Option<String>,
    /// Limit the output duration, e.g. "30" (seconds) or "00:00:30".
    #[serde(default)]
    pub duration: Option<String>,
    /// Raw -filter_complex graph (only if the server enables it, and only
    /// with allowlisted filters). Can't be combined with `effects`,
    /// `append`, `overlay` or `audio_track`. Map its output labels with
    /// `map`.
    #[serde(default)]
    pub filter_complex: Option<String>,
    /// Streams or filter labels to include, e.g. ["[v]", "0:a"]. Only used
    /// together with filter_complex.
    #[serde(default)]
    pub map: Vec<String>,
    /// Replace the output file if it already exists. Defaults to false, in
    /// which case an existing output makes the run fail without changing
    /// anything.
    #[serde(default)]
    pub overwrite: bool,
    /// Optional label, group and notes stored in this job's record (see
    /// ffmpeg_list_jobs / ffmpeg_get_job). Doesn't change what ffmpeg does.
    #[serde(default)]
    pub job: Option<JobMeta>,
}

/// Parameters for `ffmpeg_probe`.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct ProbeRequest {
    /// Absolute path of the media file to inspect (or a URL, if the server
    /// allows URLs).
    pub path: String,
}

/// Parameters for `ffmpeg_thumbnail`.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct ThumbnailRequest {
    /// Absolute path of the video.
    pub input: String,
    /// Absolute path of the image to create (.png, .jpg or .webp).
    pub output: String,
    /// Time of the frame in seconds. Default: 10% into the video.
    #[serde(default)]
    pub at_secs: Option<f64>,
    /// Image width in pixels (height keeps the aspect ratio). Default: the
    /// video's width.
    #[serde(default)]
    pub width: Option<u32>,
    /// Replace the output if it exists. Default false.
    #[serde(default)]
    pub overwrite: bool,
    /// Actually run ffmpeg and write the file. Default false: only the
    /// command is returned (a dry run), so show it to the user first.
    #[serde(default)]
    pub execute: bool,
    /// Optional label, group and notes stored in this job's record (see
    /// ffmpeg_list_jobs / ffmpeg_get_job). Doesn't change what ffmpeg does.
    #[serde(default)]
    pub job: Option<JobMeta>,
}

/// Parameters for `ffmpeg_contact_sheet`.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct ContactSheetRequest {
    /// Absolute path of the video.
    pub input: String,
    /// Absolute path of the image to create (.png, .jpg or .webp).
    pub output: String,
    /// Frames per row (1-10). Default 4.
    #[serde(default)]
    pub columns: Option<u32>,
    /// Rows (1-10). Default 4.
    #[serde(default)]
    pub rows: Option<u32>,
    /// Width of each frame in pixels (64-1920). Default 320.
    #[serde(default)]
    pub tile_width: Option<u32>,
    /// Replace the output if it exists. Default false.
    #[serde(default)]
    pub overwrite: bool,
    /// Actually run ffmpeg and write the file. Default false: only the
    /// command is returned (a dry run), so show it to the user first.
    #[serde(default)]
    pub execute: bool,
    /// Optional label, group and notes stored in this job's record (see
    /// ffmpeg_list_jobs / ffmpeg_get_job). Doesn't change what ffmpeg does.
    #[serde(default)]
    pub job: Option<JobMeta>,
}

/// Parameters for `ffmpeg_gif`.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct GifRequest {
    /// Absolute path of the video.
    pub input: String,
    /// Absolute path of the .gif to create.
    pub output: String,
    /// Start time in seconds. Default 0.
    #[serde(default)]
    pub start_secs: Option<f64>,
    /// Length in seconds (0.1-30). Default 5.
    #[serde(default)]
    pub length_secs: Option<f64>,
    /// Width in pixels (64-1280). Default 480.
    #[serde(default)]
    pub width: Option<u32>,
    /// Frames per second (1-30). Default 12.
    #[serde(default)]
    pub fps: Option<u32>,
    /// Replace the output if it exists. Default false.
    #[serde(default)]
    pub overwrite: bool,
    /// Actually run ffmpeg and write the file. Default false: only the
    /// command is returned (a dry run), so show it to the user first.
    #[serde(default)]
    pub execute: bool,
    /// Optional label, group and notes stored in this job's record (see
    /// ffmpeg_list_jobs / ffmpeg_get_job). Doesn't change what ffmpeg does.
    #[serde(default)]
    pub job: Option<JobMeta>,
}

/// Parameters for `ffmpeg_extract_audio`.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct ExtractAudioRequest {
    /// Absolute path of the video (or audio) file.
    pub input: String,
    /// Absolute path of the audio file to create: .mp3, .m4a, .aac, .wav,
    /// .flac, .opus or .ogg. An .m4a from an AAC source is copied without
    /// re-encoding.
    pub output: String,
    /// Bitrate for lossy formats, e.g. "192k". Default 192k.
    #[serde(default)]
    pub bitrate: Option<String>,
    /// Replace the output if it exists. Default false.
    #[serde(default)]
    pub overwrite: bool,
    /// Actually run ffmpeg and write the file. Default false: only the
    /// command is returned (a dry run), so show it to the user first.
    #[serde(default)]
    pub execute: bool,
    /// Optional label, group and notes stored in this job's record (see
    /// ffmpeg_list_jobs / ffmpeg_get_job). Doesn't change what ffmpeg does.
    #[serde(default)]
    pub job: Option<JobMeta>,
}

/// Parameters for `ffmpeg_list_jobs`.
#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
pub struct ListJobsRequest {
    /// Only jobs whose id, tool, label, group or file paths contain this
    /// text (case-insensitive).
    #[serde(default)]
    pub query: Option<String>,
    /// Only jobs in this group (exact match).
    #[serde(default)]
    pub group: Option<String>,
    /// Only `succeeded` or `failed` jobs.
    #[serde(default)]
    pub status: Option<JobStatus>,
    /// Most jobs to return, newest first (1-200). Default 20.
    #[serde(default)]
    pub limit: Option<usize>,
}

/// Report format for `ffmpeg_get_job`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReportFormat {
    /// The full records as JSON.
    #[default]
    Json,
    /// A readable Markdown account with the request to repeat each step.
    Markdown,
}

/// Parameters for `ffmpeg_get_job`.
#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
pub struct GetJobRequest {
    /// The job id (from a run result or ffmpeg_list_jobs). Give this or
    /// `output_path`.
    #[serde(default)]
    pub id: Option<String>,
    /// Absolute path of a file a job wrote: finds the newest job that wrote
    /// it ("how was this made?").
    #[serde(default)]
    pub output_path: Option<String>,
    /// Also return every earlier job this one's inputs came from, oldest
    /// first: the whole multi-step workflow. Default false.
    #[serde(default)]
    pub lineage: bool,
    /// `json` (default) or `markdown`.
    #[serde(default)]
    pub format: ReportFormat,
    /// With `markdown`: also save the report to this absolute path (.md),
    /// inside the allowed folders. Default: not saved.
    #[serde(default)]
    pub save_to: Option<String>,
}

/// Parameters for `ffmpeg_replay_job`.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct ReplayJobRequest {
    /// The job to repeat.
    pub id: String,
    /// JSON merge patch (RFC 7396) applied to the recorded request before
    /// it runs: give only what should differ, e.g. {"input": "D:\other.mp4",
    /// "output": "D:\other_out.mp4"} or {"effects": {"speed": 2}}. `null`
    /// removes a field. `overwrite` resets to false unless set here.
    #[serde(default)]
    pub changes: Option<serde_json::Value>,
    /// Run it. Default false: return the command it would run (a dry run),
    /// so show it to the user first.
    #[serde(default)]
    pub execute: bool,
    /// Label, group and notes for the new job's record. Default: the
    /// original's.
    #[serde(default)]
    pub job: Option<JobMeta>,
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
    /// Expected output duration in seconds, if known.
    pub output_duration_secs: Option<f64>,
    /// Things that would make ffmpeg_run fail or behave unexpectedly, and
    /// notes about the effects (e.g. an appended clip without audio).
    pub warnings: Vec<String>,
}

/// Inputs of a request after policy checks, in ffmpeg input order.
#[derive(Debug, Clone, PartialEq)]
pub struct Validated {
    /// The main input.
    pub main: InputSource,
    /// Appended clips.
    pub append: Vec<PathBuf>,
    /// Overlay image, if any.
    pub overlay: Option<PathBuf>,
    /// Audio track, if any.
    pub audio_track: Option<PathBuf>,
    /// The output path.
    pub output: PathBuf,
    /// GPU family a raw `filter_complex` uses; its device is set up in
    /// [`build_pipeline`].
    pub hw: Option<HwFamily>,
}

impl Validated {
    /// Every input path to probe, in order (main first). URL inputs are
    /// included as-is.
    pub fn probe_targets(&self) -> Vec<PathBuf> {
        let main = match &self.main {
            InputSource::Local(p) => p.clone(),
            InputSource::Url(u) => PathBuf::from(u),
        };
        std::iter::once(main)
            .chain(self.append.iter().cloned())
            .chain(self.overlay.iter().cloned())
            .chain(self.audio_track.iter().cloned())
            .collect()
    }
}

/// Probe results for [`Validated::probe_targets`], in the same order.
#[derive(Debug, Clone, Default)]
pub struct Probed {
    /// One per probe target.
    pub infos: Vec<StreamInfo>,
}

/// True if the request needs the effects planner (and thus probes).
pub fn needs_planning(req: &PipelineRequest) -> bool {
    req.effects.as_ref().is_some_and(|e| !e.is_empty())
        || !req.append.is_empty()
        || req.overlay.is_some()
        || req.audio_track.is_some()
}

fn local_input(policy: &Policy, field: &str, raw: &str) -> Result<PathBuf, String> {
    match policy.check_input(raw).map_err(|e| format!("{field}: {e}"))? {
        InputSource::Local(p) => Ok(p),
        InputSource::Url(_) => Err(format!("{field} must be a local file, not a URL")),
    }
}

fn wrap(input: &InputSource) -> Input {
    match input {
        // Local inputs may only use the file protocol, so a playlist-like
        // file can't make ffmpeg fetch URLs or use protocols like concat:.
        InputSource::Local(path) => Input::new(path).protocol_whitelist("file"),
        InputSource::Url(url) => Input::new(url),
    }
}

fn local(path: &Path) -> Input {
    Input::new(path).protocol_whitelist("file")
}

/// Step 1: check every path and simple field in `req`.
///
/// # Errors
///
/// A message naming the offending field.
pub fn validate(req: &PipelineRequest, policy: &Policy) -> Result<Validated, String> {
    let main = policy.check_input(&req.input)?;
    let output = policy.check_output(&req.output)?;
    if let Some(meta) = &req.job {
        meta.check()?;
    }

    if req.append.len() > MAX_APPEND {
        return Err(format!("append: at most {MAX_APPEND} clips"));
    }
    let append = req
        .append
        .iter()
        .enumerate()
        .map(|(i, p)| local_input(policy, &format!("append[{i}]"), p))
        .collect::<Result<Vec<_>, _>>()?;
    let overlay = match &req.overlay {
        Some(o) => {
            let p = local_input(policy, "overlay.path", &o.path)?;
            let ext = p
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            if !IMAGE_EXTENSIONS.contains(&ext.as_str()) {
                return Err(format!("overlay.path must be an image ({})", IMAGE_EXTENSIONS.join(", ")));
            }
            Some(p)
        }
        None => None,
    };
    let audio_track = match &req.audio_track {
        Some(t) => Some(local_input(policy, "audio_track.path", &t.path)?),
        None => None,
    };

    // The output may not overwrite any input.
    let mut inputs: Vec<&Path> = append.iter().map(PathBuf::as_path).collect();
    if let InputSource::Local(p) = &main {
        inputs.push(p);
    }
    inputs.extend(overlay.as_deref());
    inputs.extend(audio_track.as_deref());
    for i in inputs {
        check_distinct(i, &output)?;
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

    let planning = needs_planning(req);
    let mut hw = None;
    if let Some(graph) = &req.filter_complex {
        if planning {
            return Err(
                "filter_complex can't be combined with effects, append, overlay or audio_track; use one or the other"
                    .into(),
            );
        }
        hw = policy.check_filter_complex(graph)?;
    } else if !req.map.is_empty() {
        return Err("map is only used together with filter_complex".into());
    }
    if planning && req.resolution.is_some() {
        return Err("resolution can't be combined with effects or extra inputs; use effects.fit instead".into());
    }

    Ok(Validated {
        main,
        append,
        overlay,
        audio_track,
        output,
        hw,
    })
}

/// Parse an ffmpeg time like "10.5", "90" or "00:01:30.5" into seconds.
fn parse_time(s: &str) -> Option<f64> {
    let mut total = 0.0;
    for part in s.split(':') {
        total = total * 60.0 + part.parse::<f64>().ok()?;
    }
    Some(total).filter(|t| t.is_finite() && *t >= 0.0)
}

/// Step 2: build the pipeline (and the effects plan, if any).
///
/// # Errors
///
/// A message suitable for the model.
pub fn build_pipeline(req: &PipelineRequest, v: &Validated, probed: &Probed) -> Result<(Pipeline, Option<Plan>), String> {
    let mut input = wrap(&v.main);
    if let Some(seek) = &req.seek {
        input = input.seek(seek.clone());
    }
    let mut pipeline = Pipeline::new().input(input);
    let mut output = Output::new(&v.output).overwrite(req.overwrite);

    let plan = if needs_planning(req) {
        let infos = &probed.infos;
        if infos.len() != v.probe_targets().len() {
            return Err("internal error: probe results don't match inputs".into());
        }
        let mut it = infos.iter().cloned();
        let main = it.next().unwrap_or_default();
        let append: Vec<StreamInfo> = v.append.iter().map(|_| it.next().unwrap_or_default()).collect();
        let overlay = req.overlay.clone().map(|o| (o, it.next().unwrap_or_default()));
        let audio_track = req.audio_track.clone().map(|t| (t, it.next().unwrap_or_default()));
        let comp = Composition {
            main,
            main_start: req.seek.as_deref().and_then(parse_time).unwrap_or(0.0),
            append,
            overlay,
            audio_track,
            max_duration: req.duration.as_deref().and_then(parse_time),
        };
        let effects = req.effects.clone().unwrap_or_default();
        let plan = effects::plan(&effects, &comp).map_err(|e| format!("effects: {e}"))?;

        let video_filtered = plan.maps.iter().any(|m| m.starts_with("[v"));
        let audio_filtered = plan.maps.iter().any(|m| m.starts_with("[a"));
        if video_filtered && req.video_codec.as_deref() == Some("copy") {
            return Err("video_codec \"copy\" can't be used with video effects; omit it or pick a codec like libx264".into());
        }
        if audio_filtered && req.audio_codec.as_deref() == Some("copy") {
            return Err("audio_codec \"copy\" can't be used with audio effects; omit it or pick a codec like aac".into());
        }

        for p in &v.append {
            pipeline = pipeline.input(local(p));
        }
        if let Some(p) = &v.overlay {
            pipeline = pipeline.input(local(p));
        }
        if let Some(p) = &v.audio_track {
            pipeline = pipeline.input(local(p));
        }
        output = plan.apply(output);
        if video_filtered && req.pixel_format.is_none() {
            output = output.pixel_format("yuv420p");
        }
        Some(plan)
    } else {
        if let Some(graph) = &req.filter_complex {
            output = output.filter_complex(graph.clone());
        }
        // GPU filters: create the device that hwupload/hwdownload use.
        if let Some(family) = v.hw {
            for (flag, value) in hw::device_args(family) {
                pipeline = pipeline.global_arg(flag, value);
            }
        }
        for selector in &req.map {
            output = output.map(selector.clone());
        }
        None
    };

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

    Ok((pipeline.output(output), plan))
}

/// Describe `pipeline` for `ffmpeg_build_command` without running it.
pub fn describe(pipeline: &Pipeline, plan: Option<&Plan>) -> BuildCommandResult {
    let mut warnings: Vec<String> = pipeline
        .blocked_outputs()
        .into_iter()
        .map(|p| {
            format!(
                "{} already exists and overwrite is false: running would be refused. Set overwrite=true to replace it.",
                p.display()
            )
        })
        .collect();
    if let Some(plan) = plan {
        warnings.extend(plan.notes.iter().cloned());
    }
    BuildCommandResult {
        command: pipeline.to_command_string(),
        argv: pipeline.argv(),
        executed: false,
        output_duration_secs: plan.and_then(|p| p.output_duration),
        warnings,
    }
}

// ------------------------------------------------------------- recipes --

/// Validate a recipe's input and output paths.
///
/// # Errors
///
/// A message suitable for the model.
pub fn validate_recipe(policy: &Policy, input: &str, output: &str) -> Result<(InputSource, PathBuf), String> {
    let main = policy.check_input(input)?;
    let out = policy.check_output(output)?;
    if let InputSource::Local(p) = &main {
        check_distinct(p, &out)?;
    }
    Ok((main, out))
}

/// Build `ffmpeg_thumbnail`.
///
/// # Errors
///
/// A message suitable for the model.
pub fn thumbnail(req: &ThumbnailRequest, main: &InputSource, out: &Path, duration: Option<f64>) -> Result<Pipeline, String> {
    let at = match req.at_secs {
        Some(t) => t,
        None => duration.map_or(0.0, |d| d * 0.1),
    };
    if let Some(d) = duration {
        if at >= d {
            return Err(format!("at_secs ({at}) is past the end of the video ({d:.1} s)"));
        }
    }
    recipes::thumbnail(wrap(main), out, at, req.width)
        .map(|p| p.overwrite(req.overwrite))
        .map_err(|e| e.to_string())
}

/// Build `ffmpeg_contact_sheet`.
///
/// # Errors
///
/// A message suitable for the model.
pub fn contact_sheet(req: &ContactSheetRequest, main: &InputSource, out: &Path, duration: Option<f64>) -> Result<Pipeline, String> {
    let duration = duration.ok_or("the video's duration couldn't be determined")?;
    recipes::contact_sheet(
        wrap(main),
        out,
        duration,
        req.columns.unwrap_or(4),
        req.rows.unwrap_or(4),
        req.tile_width.unwrap_or(320),
    )
    .map(|p| p.overwrite(req.overwrite))
    .map_err(|e| e.to_string())
}

/// Build `ffmpeg_gif`.
///
/// # Errors
///
/// A message suitable for the model.
pub fn gif(req: &GifRequest, main: &InputSource, out: &Path) -> Result<Pipeline, String> {
    recipes::gif(
        wrap(main),
        out,
        req.start_secs.unwrap_or(0.0),
        req.length_secs.unwrap_or(5.0),
        req.width.unwrap_or(480),
        req.fps.unwrap_or(12),
    )
    .map(|p| p.overwrite(req.overwrite))
    .map_err(|e| e.to_string())
}

/// Build `ffmpeg_extract_audio`.
///
/// # Errors
///
/// A message suitable for the model.
pub fn extract_audio(req: &ExtractAudioRequest, main: &InputSource, out: &Path, source_is_aac: bool) -> Result<Pipeline, String> {
    if let Some(b) = &req.bitrate {
        check_token("bitrate", b)?;
    }
    recipes::extract_audio(wrap(main), out, source_is_aac, req.bitrate.as_deref())
        .map(|p| p.overwrite(req.overwrite))
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(input: &str, output: &str) -> PipelineRequest {
        serde_json::from_value(serde_json::json!({ "input": input, "output": output })).unwrap()
    }

    fn fixture(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ffdsl-tools-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("in.mp4"), b"x").unwrap();
        std::fs::write(dir.join("logo.png"), b"x").unwrap();
        dir
    }

    fn s(p: &Path) -> String {
        p.to_string_lossy().into_owned()
    }

    #[test]
    fn effects_json_parses_with_schema_names() {
        let req: PipelineRequest = serde_json::from_value(serde_json::json!({
            "input": "/a.mp4", "output": "/b.mp4",
            "effects": {
                "fit": { "width": 1920, "height": 1080, "mode": "blur" },
                "rotate": "upside_down",
                "fade_in": 1, "fade_out": 1,
                "text": [{ "text": "Hi", "position": "top_right" }],
                "audio": { "loudness_lufs": -14 }
            },
            "overlay": { "path": "/logo.png", "position": "bottom_left", "opacity": 0.5 },
            "audio_track": { "path": "/m.mp3", "mode": "replace" }
        }))
        .unwrap();
        assert!(needs_planning(&req));
        let e = req.effects.unwrap();
        assert_eq!(e.fit.unwrap().mode, effects::FitMode::Blur);
        // Unknown effect fields are rejected so typos surface.
        assert!(serde_json::from_value::<PipelineRequest>(serde_json::json!({
            "input": "/a", "output": "/b", "effects": { "sharpness": "light" }
        }))
        .is_err());
    }

    #[test]
    fn plain_request_needs_no_probe_and_is_whitelisted() {
        let dir = fixture("plain");
        let mut req = request(&s(&dir.join("in.mp4")), &s(&dir.join("out.mkv")));
        req.video_codec = Some("libx264".into());
        let v = validate(&req, &Policy::default()).unwrap();
        assert!(!needs_planning(&req));
        let (p, plan) = build_pipeline(&req, &v, &Probed::default()).unwrap();
        assert!(plan.is_none());
        let args = p.to_args();
        let wl = args.iter().position(|a| a == "-protocol_whitelist").unwrap();
        assert_eq!(args[wl + 1], "file");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn conflicting_fields_are_rejected() {
        let dir = fixture("conflict");
        let i = s(&dir.join("in.mp4"));
        let o = s(&dir.join("out.mp4"));
        let on = Policy {
            allow_filter_complex: true,
            ..Policy::default()
        };

        let mut req = request(&i, &o);
        req.effects = Some(Effects {
            vignette: true,
            ..Effects::default()
        });
        req.filter_complex = Some("[0:v]hflip[v]".into());
        assert!(validate(&req, &on).unwrap_err().contains("can't be combined"));

        let mut req = request(&i, &o);
        req.effects = Some(Effects {
            vignette: true,
            ..Effects::default()
        });
        req.resolution = Some("1280x720".into());
        assert!(validate(&req, &on).unwrap_err().contains("effects.fit"));

        let mut req = request(&i, &o);
        req.map = vec!["0:a".into()];
        assert!(validate(&req, &on).unwrap_err().contains("only used together"));

        let mut req = request(&i, &o);
        req.overlay = Some(ImageOverlay {
            path: i.clone(),
            position: None,
            width_fraction: None,
            opacity: None,
            margin: None,
        });
        assert!(validate(&req, &on).unwrap_err().contains("image"));

        let mut req = request(&i, &i);
        req.append = vec![i.clone()];
        assert!(validate(&req, &on).unwrap_err().contains("same file"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn copy_codec_with_effects_is_rejected() {
        let dir = fixture("copy");
        let mut req = request(&s(&dir.join("in.mp4")), &s(&dir.join("out.mp4")));
        req.effects = Some(Effects {
            vignette: true,
            ..Effects::default()
        });
        req.video_codec = Some("copy".into());
        let v = validate(&req, &Policy::default()).unwrap();
        let probed = Probed {
            infos: vec![StreamInfo {
                duration_secs: Some(10.0),
                width: Some(640),
                height: Some(360),
                fps: Some(25.0),
                has_video: true,
                has_audio: true,
            }],
        };
        assert!(build_pipeline(&req, &v, &probed).unwrap_err().contains("copy"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn times_parse() {
        assert_eq!(parse_time("10.5"), Some(10.5));
        assert_eq!(parse_time("01:30"), Some(90.0));
        assert_eq!(parse_time("00:01:30.5"), Some(90.5));
        assert_eq!(parse_time("x"), None);
    }

    /// Real GPU runs, through validate → build_pipeline → ffmpeg, for every
    /// GPU type that passes the test run here. Passes trivially without one.
    #[test]
    fn gpu_graphs_run_on_this_computer() {
        use crate::hw::HwSetting;
        let families = hw::available(&HwSetting::Auto);
        let dir = std::env::temp_dir().join(format!("ffdsl-tools-gpu-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let input = dir.join("in.mp4");
        if !families.is_empty() {
            let made = std::process::Command::new(ffdsl::FFMPEG)
                .args(["-hide_banner", "-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=s=640x360:d=1", "-c:v", "mpeg4"])
                .arg(&input)
                .status()
                .unwrap();
            assert!(made.success());
        }
        let policy = Policy {
            allow_filter_complex: true,
            ..Policy::default()
        };
        for family in families {
            let filter = match family {
                HwFamily::Vulkan => "scale_vulkan=w=320:h=180",
                HwFamily::OpenCl => "avgblur_opencl",
                HwFamily::Qsv => "scale_qsv=w=320:h=180",
                HwFamily::D3d12 => "scale_d3d12=w=320:h=180",
                HwFamily::Cuda => "scale_cuda=w=320:h=180",
                HwFamily::Vaapi => "scale_vaapi=w=320:h=180",
                _ => continue,
            };
            let out = dir.join(format!("out-{}.mp4", family.name()));
            let req: PipelineRequest = serde_json::from_value(serde_json::json!({
                "input": s(&input), "output": s(&out), "overwrite": true, "video_codec": "mpeg4",
                "filter_complex": format!("[0:v]format=nv12,hwupload,{filter},hwdownload,format=nv12[v]"),
                "map": ["[v]"],
            }))
            .unwrap();
            let v = validate(&req, &policy).unwrap();
            assert_eq!(v.hw, Some(family));
            let (pipeline, _) = build_pipeline(&req, &v, &Probed::default()).unwrap();
            let argv = pipeline.argv();
            let pos = |a: &str| argv.iter().position(|x| x == a).unwrap();
            assert!(pos("-init_hw_device") < pos("-i") && pos("-filter_hw_device") < pos("-i"));
            pipeline
                .run_blocking(&ffdsl::RunOptions::default(), |_| {})
                .unwrap_or_else(|e| panic!("{}: {e}", family.name()));
            assert!(std::fs::metadata(&out).unwrap().len() > 0, "{}", family.name());
            eprintln!("GPU graph ran on {}", family.name());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

}

//! The MCP server: registers the tools and wires them to `tools.rs`.
//!
//! Tools:
//! - `ffmpeg_probe`: inspect a file (read-only).
//! - `ffmpeg_build_command`: preview a pipeline, effects included (read-only).
//! - `ffmpeg_run`: execute it (destructive), with live progress.
//! - `ffmpeg_thumbnail`, `ffmpeg_contact_sheet`, `ffmpeg_gif`,
//!   `ffmpeg_extract_audio`: one-call recipes. Dry run unless
//!   `execute: true`.
//!
//! Every failure is returned as a tool result with `isError: true`, not as
//! a protocol error. The MCP spec reserves protocol errors for malformed
//! requests; tool failures, including invalid arguments, belong in the
//! result so the model can read them and correct itself (audit M3).
//!
//! **Progress:** when the client sends a `progressToken` with a run, the
//! server sends `notifications/progress` with `progress` = seconds of
//! output written and `total` = expected output length (when known), at
//! most once a second.

use std::sync::Arc;
use std::time::{Duration, Instant};

use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    CallToolResult, ContentBlock, ProgressNotificationParam, RequestMetaObject, ServerCapabilities, ServerConfig,
};
use rmcp::{tool, tool_handler, tool_router, ErrorData as McpError, Peer, RoleServer, ServerHandler};
use serde::Serialize;

use ffdsl::effects::StreamInfo;
use ffdsl::{MediaInfo, Pipeline, ProbeOptions, ProgressEvent, RunOptions};

use crate::policy::{InputSource, Policy};
use crate::tools::{
    self, build_pipeline, describe, needs_planning, validate, validate_recipe, ContactSheetRequest,
    ExtractAudioRequest, GifRequest, PipelineRequest, ProbeRequest, Probed, ThumbnailRequest,
};

/// Minimum gap between two progress notifications.
const PROGRESS_INTERVAL: Duration = Duration::from_secs(1);

/// Pretty JSON as a successful tool result.
fn json_result<T: Serialize>(value: &T) -> CallToolResult {
    match serde_json::to_string_pretty(value) {
        Ok(json) => CallToolResult::success(vec![ContentBlock::text(json)]),
        Err(e) => tool_error(format!("could not serialize result: {e}")),
    }
}

/// A failed tool call the model can read (`isError: true`).
fn tool_error(message: impl Into<String>) -> CallToolResult {
    let mut result = CallToolResult::success(vec![ContentBlock::text(message.into())]);
    result.is_error = Some(true);
    result
}

/// `Err(result)` short-circuits a handler with that tool result.
type Step<T> = Result<T, CallToolResult>;

fn source_path(src: &InputSource) -> std::path::PathBuf {
    match src {
        InputSource::Local(p) => p.clone(),
        InputSource::Url(u) => u.into(),
    }
}

/// Human-readable progress line, e.g. "12.0 s of 60.0 s (20%), 2.1x".
fn progress_message(ev: &ProgressEvent, total: Option<f64>) -> String {
    let t = ev.time_secs.unwrap_or(0.0);
    let mut msg = match total {
        Some(total) if total > 0.0 => format!("{t:.1} s of {total:.1} s ({:.0}%)", (t / total * 100.0).min(100.0)),
        _ => format!("{t:.1} s written"),
    };
    if let Some(speed) = ev.speed {
        msg.push_str(&format!(", {speed:.1}x"));
    }
    msg
}

#[derive(Clone)]
pub struct FfdslServer {
    // Read by the `#[tool_handler]`-generated `ServerHandler::call_tool`
    // dispatch, which dead-code analysis doesn't see through.
    #[allow(dead_code)]
    tool_router: ToolRouter<Self>,
    policy: Arc<Policy>,
}

impl FfdslServer {
    async fn probe(&self, path: std::path::PathBuf) -> Step<MediaInfo> {
        let options = ProbeOptions {
            timeout: self.policy.probe_timeout,
        };
        let shown = path.display().to_string();
        ffdsl::probe_with(path, options)
            .await
            .map_err(|e| tool_error(format!("could not probe {shown}: {e}")))
    }

    /// Validate and build a pipeline request, probing inputs if effects or
    /// extra inputs need it.
    async fn prepare(&self, req: &PipelineRequest) -> Step<(Pipeline, Option<ffdsl::effects::Plan>)> {
        let validated = validate(req, &self.policy).map_err(tool_error)?;
        let mut probed = Probed::default();
        if needs_planning(req) {
            for target in validated.probe_targets() {
                let info: StreamInfo = self.probe(target).await?.stream_info();
                probed.infos.push(info);
            }
        }
        build_pipeline(req, &validated, &probed).map_err(tool_error)
    }

    /// Run `pipeline`, forwarding progress to the client if it asked for it.
    async fn execute(
        &self,
        pipeline: Pipeline,
        total: Option<f64>,
        meta: &RequestMetaObject,
        client: Peer<RoleServer>,
    ) -> CallToolResult {
        let options = RunOptions {
            timeout: self.policy.run_timeout,
        };
        let (sender, forwarder) = match meta.get_progress_token() {
            Some(token) => {
                // The ffmpeg callback runs on a blocking thread; a channel
                // hands events to an async task that sends notifications.
                let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<ProgressEvent>();
                let handle = tokio::spawn(async move {
                    let mut last_sent: Option<Instant> = None;
                    let mut last_progress = -1.0_f64;
                    while let Some(ev) = rx.recv().await {
                        let Some(t) = ev.time_secs else { continue };
                        // Progress must increase, and a notification a
                        // second is plenty.
                        let due = ev.is_end || last_sent.is_none_or(|at| at.elapsed() >= PROGRESS_INTERVAL);
                        if t <= last_progress || !due {
                            continue;
                        }
                        let mut param =
                            ProgressNotificationParam::new(token.clone(), t).with_message(progress_message(&ev, total));
                        if let Some(total) = total {
                            param = param.with_total(total);
                        }
                        if client.notify_progress(param).await.is_err() {
                            break; // client gone; the run itself carries on
                        }
                        last_sent = Some(Instant::now());
                        last_progress = t;
                    }
                });
                (Some(tx), Some(handle))
            }
            None => (None, None),
        };

        // If the client cancels this request, the future is dropped and
        // ffdsl kills the ffmpeg process.
        let result = pipeline
            .run_with(options, move |ev| {
                if let Some(tx) = &sender {
                    let _ = tx.send(ev.clone());
                }
            })
            .await;
        // The callback (and so the sender) is gone once the run ends, which
        // lets the forwarder drain and stop.
        if let Some(handle) = forwarder {
            let _ = handle.await;
        }
        match result {
            Ok(report) => json_result(&report),
            Err(e) => tool_error(e.to_string()),
        }
    }

    /// Dry run or execute a recipe pipeline.
    async fn finish_recipe(
        &self,
        pipeline: Step<Pipeline>,
        execute: bool,
        total: Option<f64>,
        meta: &RequestMetaObject,
        client: Peer<RoleServer>,
    ) -> CallToolResult {
        let pipeline = match pipeline {
            Ok(p) => p,
            Err(result) => return result,
        };
        if execute {
            self.execute(pipeline, total, meta, client).await
        } else {
            let mut preview = describe(&pipeline, None);
            preview.output_duration_secs = total;
            json_result(&preview)
        }
    }
}

#[tool_router]
impl FfdslServer {
    pub fn new(policy: Policy) -> Self {
        Self {
            tool_router: Self::tool_router(),
            policy: Arc::new(policy),
        }
    }

    #[tool(
        description = "Inspect a media file with ffprobe: container, duration, size, bitrate, and per-stream codec, resolution, frame rate, pixel format, sample rate and channels. Use this before choosing encoding options. `path` must be absolute.",
        annotations(read_only_hint = true, destructive_hint = false, idempotent_hint = true, open_world_hint = false)
    )]
    async fn ffmpeg_probe(&self, Parameters(req): Parameters<ProbeRequest>) -> Result<CallToolResult, McpError> {
        let target = match self.policy.check_input(&req.path) {
            Ok(src) => source_path(&src),
            Err(message) => return Ok(tool_error(message)),
        };
        Ok(match self.probe(target).await {
            Ok(info) => json_result(&info),
            Err(result) => result,
        })
    }

    #[tool(
        description = "Build an ffmpeg command from a structured description and return it WITHOUT running it: the display string, the exact argv, the expected output duration, and warnings. Supports named `effects` (fit/frame, rotate, speed, reverse, colour, black_and_white/sepia look, denoise, sharpen, vignette, grain, text overlays, fade_in/fade_out, audio volume/loudness/denoise/bass/treble/mute), `append` (join clips), `overlay` (logo image) and `audio_track` (music mix or replace). Always call this first and show the command to the user; then call ffmpeg_run with the same arguments to execute.",
        annotations(read_only_hint = true, destructive_hint = false, idempotent_hint = true, open_world_hint = false)
    )]
    async fn ffmpeg_build_command(
        &self,
        Parameters(req): Parameters<PipelineRequest>,
    ) -> Result<CallToolResult, McpError> {
        Ok(match self.prepare(&req).await {
            Ok((pipeline, plan)) => json_result(&describe(&pipeline, plan.as_ref())),
            Err(result) => result,
        })
    }

    #[tool(
        description = "Build and EXECUTE an ffmpeg pipeline, writing the output file, and wait for it to finish (progress notifications are sent if the client asks for them). Takes the same arguments as ffmpeg_build_command; preview with that first. Fails without changing anything if the output exists and overwrite is false. Returns the exit code, final progress, elapsed time and exact argv.",
        annotations(read_only_hint = false, destructive_hint = true, idempotent_hint = false, open_world_hint = false)
    )]
    async fn ffmpeg_run(
        &self,
        Parameters(req): Parameters<PipelineRequest>,
        meta: RequestMetaObject,
        client: Peer<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        let (pipeline, plan) = match self.prepare(&req).await {
            Ok(built) => built,
            Err(result) => return Ok(result),
        };
        let total = plan.as_ref().and_then(|p| p.output_duration);
        Ok(self.execute(pipeline, total, &meta, client).await)
    }

    #[tool(
        description = "Save one frame of a video as an image (.png, .jpg or .webp). Default time: 10% into the video; default width: the video's. Dry run unless execute=true: first call without execute and show the command, then repeat with execute=true.",
        annotations(read_only_hint = false, destructive_hint = true, idempotent_hint = false, open_world_hint = false)
    )]
    async fn ffmpeg_thumbnail(
        &self,
        Parameters(req): Parameters<ThumbnailRequest>,
        meta: RequestMetaObject,
        client: Peer<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        let pipeline = async {
            let (main, out) = validate_recipe(&self.policy, &req.input, &req.output).map_err(tool_error)?;
            let duration = self.probe(source_path(&main)).await?.duration_secs;
            tools::thumbnail(&req, &main, &out, duration).map_err(tool_error)
        }
        .await;
        Ok(self.finish_recipe(pipeline, req.execute, None, &meta, client).await)
    }

    #[tool(
        description = "Make a contact sheet: a grid of frames sampled evenly across the whole video, saved as one image (.png, .jpg or .webp). Defaults: 4 columns x 4 rows, 320 px per frame. Dry run unless execute=true.",
        annotations(read_only_hint = false, destructive_hint = true, idempotent_hint = false, open_world_hint = false)
    )]
    async fn ffmpeg_contact_sheet(
        &self,
        Parameters(req): Parameters<ContactSheetRequest>,
        meta: RequestMetaObject,
        client: Peer<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        let mut total = None;
        let pipeline = async {
            let (main, out) = validate_recipe(&self.policy, &req.input, &req.output).map_err(tool_error)?;
            let duration = self.probe(source_path(&main)).await?.duration_secs;
            total = duration;
            tools::contact_sheet(&req, &main, &out, duration).map_err(tool_error)
        }
        .await;
        Ok(self.finish_recipe(pipeline, req.execute, total, &meta, client).await)
    }

    #[tool(
        description = "Turn part of a video into an animated, looping GIF with an optimised palette. Defaults: start 0 s, 5 s long, 480 px wide, 12 fps (length is capped at 30 s). Dry run unless execute=true.",
        annotations(read_only_hint = false, destructive_hint = true, idempotent_hint = false, open_world_hint = false)
    )]
    async fn ffmpeg_gif(
        &self,
        Parameters(req): Parameters<GifRequest>,
        meta: RequestMetaObject,
        client: Peer<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        let pipeline = validate_recipe(&self.policy, &req.input, &req.output)
            .and_then(|(main, out)| tools::gif(&req, &main, &out))
            .map_err(tool_error);
        let total = Some(req.length_secs.unwrap_or(5.0));
        Ok(self.finish_recipe(pipeline, req.execute, total, &meta, client).await)
    }

    #[tool(
        description = "Extract the audio track to its own file. The format follows the output extension: .mp3, .m4a/.aac, .wav, .flac, .opus or .ogg; an AAC source going to .m4a is copied without re-encoding. Dry run unless execute=true.",
        annotations(read_only_hint = false, destructive_hint = true, idempotent_hint = false, open_world_hint = false)
    )]
    async fn ffmpeg_extract_audio(
        &self,
        Parameters(req): Parameters<ExtractAudioRequest>,
        meta: RequestMetaObject,
        client: Peer<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        let mut total = None;
        let pipeline = async {
            let (main, out) = validate_recipe(&self.policy, &req.input, &req.output).map_err(tool_error)?;
            let info = self.probe(source_path(&main)).await?;
            if !info.stream_info().has_audio {
                return Err(tool_error("the input has no audio stream"));
            }
            total = info.duration_secs;
            tools::extract_audio(&req, &main, &out, info.audio_codec() == Some("aac")).map_err(tool_error)
        }
        .await;
        Ok(self.finish_recipe(pipeline, req.execute, total, &meta, client).await)
    }
}

#[tool_handler]
impl ServerHandler for FfdslServer {
    fn get_info(&self) -> ServerConfig {
        let mut config = ServerConfig::new(ServerCapabilities::builder().enable_tools().build());
        config.instructions = Some(format!(
            "Builds and runs ffmpeg pipelines on this computer. Workflow: ffmpeg_probe the input, \
             ffmpeg_build_command to preview (nothing runs), show the command to the user, then \
             ffmpeg_run to execute. Prefer the named `effects` (fit, fades, speed, colour, look, text, \
             audio loudness, ...) and `append`/`overlay`/`audio_track` over raw filter_complex. \
             The recipe tools (ffmpeg_thumbnail, ffmpeg_contact_sheet, ffmpeg_gif, ffmpeg_extract_audio) \
             are dry runs unless execute=true. Use absolute paths. Server policy: {}.",
            self.policy.describe()
        ));
        config
    }
}

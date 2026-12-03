//! The MCP server: registers the tools and wires them to `tools.rs`.
//!
//! Tools:
//! - `ffmpeg_probe`: inspect a file (read-only).
//! - `ffmpeg_build_command`: preview a pipeline, effects included (read-only).
//! - `ffmpeg_run`: execute it (destructive), with live progress.
//! - `ffmpeg_thumbnail`, `ffmpeg_contact_sheet`, `ffmpeg_gif`,
//!   `ffmpeg_extract_audio`: one-call recipes. Dry run unless
//!   `execute: true`.
//! - `ffmpeg_list_filters`: the local ffmpeg build's filters, each marked
//!   allowed or blocked for `filter_complex` (read-only).
//! - `ffmpeg_list_jobs`, `ffmpeg_get_job`: the job records (read-only,
//!   except that `ffmpeg_get_job` can save a Markdown report).
//! - `ffmpeg_replay_job`: repeat a recorded job, optionally changed (dry run
//!   unless `execute: true`).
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
//!
//! **Job records:** every executed job, successful or failed, is recorded
//! by [`crate::jobs`]; the run result carries the job id and record paths.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    CallToolResult, ContentBlock, ProgressNotificationParam, RequestMetaObject, ServerCapabilities, ServerConfig,
};
use rmcp::{tool, tool_handler, tool_router, ErrorData as McpError, Peer, RoleServer, ServerHandler};
use serde::Serialize;
use serde_json::Value;

use ffdsl::effects::StreamInfo;
use ffdsl::{FfmpegError, MediaInfo, Pipeline, ProbeOptions, ProgressEvent, RunOptions, RunReport};

use crate::components::{self, Available, Component, ComponentStatus};
use crate::filters::{self, ListFiltersRequest};
use crate::hw::{self, HwSetting};
use crate::jobs::{self, JobContext, JobMeta, JobRef, Journal, Outcome};
use crate::policy::{check_distinct, InputSource, Policy};
use crate::settings::{LivePolicy, SettingsChangeRequest, SettingsRequest};
use crate::tools::{
    self, build_pipeline, describe, needs_planning, pre_pass_pipelines, uses_components, validate, validate_recipe,
    CompareQualityRequest, ComponentsRequest, ContactSheetRequest, ExtractAudioRequest, GetJobRequest, GifRequest,
    ListJobsRequest, PipelineRequest, ProbeRequest, Probed, ReplayJobRequest, ReportFormat, ThumbnailRequest,
    TranscribeRequest, Validated, TRANSCRIPT_EXTENSIONS,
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

/// Delete work files (best effort).
fn remove_files(files: &[std::path::PathBuf]) {
    for f in files {
        let _ = std::fs::remove_file(f);
    }
}

/// `(role, path, is local)` for a job record.
fn input_entry(role: &str, src: &InputSource) -> (String, String, bool) {
    match src {
        InputSource::Local(p) => (role.to_string(), p.to_string_lossy().into_owned(), true),
        InputSource::Url(u) => (role.to_string(), u.clone(), false),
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

/// A run result plus where its record went.
#[derive(Serialize)]
struct RunResult {
    #[serde(flatten)]
    report: RunReport,
    #[serde(skip_serializing_if = "Option::is_none")]
    job: Option<JobRef>,
}

/// A checked, built pipeline request.
struct Prepared {
    pipeline: Pipeline,
    plan: Option<ffdsl::effects::Plan>,
    validated: Validated,
    /// Runs needed first (stabilise analysis).
    pre: Vec<Pipeline>,
    /// Work files to delete afterwards.
    cleanup: Vec<std::path::PathBuf>,
}

/// Why a component can't be used, from its status row.
fn component_error(rows: &[ComponentStatus], c: Component) -> CallToolResult {
    let detail = rows.iter().find(|r| r.name == c.name()).map_or_else(String::new, |r| {
        let mut why = Vec::new();
        if !r.enabled {
            why.push(format!("it is off ({}=1 turns it on)", r.setting));
        }
        if !r.in_ffmpeg {
            why.push("this ffmpeg build doesn't include it".to_string());
        }
        if !r.installed {
            why.push(format!(
                "{}{}",
                r.detail,
                r.install.map(|i| format!(" (install with: {i})")).unwrap_or_default()
            ));
        }
        why.join("; ")
    });
    tool_error(format!(
        "the optional {} component isn't usable: {detail}. See ffmpeg_components.",
        c.name()
    ))
}

/// Details of the job being run, before the pipeline exists.
struct JobInfo {
    tool: &'static str,
    request: Value,
    meta: JobMeta,
    replay_of: Option<String>,
    inputs: Vec<(String, String, bool)>,
    warnings: Vec<String>,
}

impl JobInfo {
    fn new<T: Serialize + serde::de::DeserializeOwned>(
        tool: &'static str,
        req: &T,
        meta: Option<&JobMeta>,
        replay_of: Option<String>,
    ) -> Self {
        Self {
            tool,
            request: jobs::compact_request(req),
            meta: meta.cloned().unwrap_or_default(),
            replay_of,
            inputs: Vec::new(),
            warnings: Vec::new(),
        }
    }

    fn context(self, pipeline: &Pipeline, expected_duration: Option<f64>) -> JobContext {
        JobContext {
            tool: self.tool,
            request: self.request,
            meta: self.meta,
            replay_of: self.replay_of,
            inputs: self.inputs,
            outputs: pipeline.outputs().iter().map(|o| o.path().to_path_buf()).collect(),
            warnings: self.warnings,
            expected_duration,
            command: pipeline.to_command_string(),
            argv: pipeline.argv(),
        }
    }
}

#[derive(Clone)]
pub struct FfdslServer {
    // Read by the `#[tool_handler]`-generated `ServerHandler::call_tool`
    // dispatch, which dead-code analysis doesn't see through.
    #[allow(dead_code)]
    tool_router: ToolRouter<Self>,
    /// The settings in force; reloaded when the settings file changes.
    policy: Arc<LivePolicy>,
    journal: Arc<Journal>,
}

impl FfdslServer {
    /// The settings in force now (the settings file is re-read when it
    /// changes, so changes apply without a restart).
    fn policy(&self) -> Arc<Policy> {
        self.policy.get()
    }

    fn probe_options(&self) -> ProbeOptions {
        ProbeOptions {
            timeout: self.policy().probe_timeout,
        }
    }

    async fn probe(&self, path: std::path::PathBuf) -> Step<MediaInfo> {
        let shown = path.display().to_string();
        ffdsl::probe_with(path, self.probe_options())
            .await
            .map_err(|e| tool_error(format!("could not probe {shown}: {e}")))
    }

    /// Validate and build a pipeline request, probing inputs if effects or
    /// extra inputs need it.
    async fn prepare(&self, req: &PipelineRequest) -> Step<Prepared> {
        let validated = validate(req, &self.policy()).map_err(tool_error)?;
        let mut probed = Probed::default();
        if needs_planning(req) {
            for target in validated.probe_targets() {
                let info: StreamInfo = self.probe(target).await?.stream_info();
                probed.infos.push(info);
            }
        }
        let mut cleanup = Vec::new();
        if uses_components(req) {
            probed.available = self.components_status().await.1;
            if req.effects.as_ref().is_some_and(|e| e.stabilise.is_some()) {
                let file = self
                    .policy()
                    .components
                    .tmp_dir()
                    .join(format!("stabilise-{}.trf", uuid::Uuid::now_v7().simple()));
                cleanup.push(file.clone());
                probed.stabilise_file = Some(file);
            }
        }
        let (pipeline, plan) = build_pipeline(req, &validated, &probed).map_err(tool_error)?;
        let pre = pre_pass_pipelines(req, &validated, plan.as_ref());
        Ok(Prepared {
            pipeline,
            plan,
            validated,
            pre,
            cleanup,
        })
    }

    /// Every optional component's state, and what requests may use. Runs
    /// ffmpeg (once per process) and, for enabled scripts, a runtime test.
    async fn components_status(&self) -> (Vec<ComponentStatus>, Available) {
        let settings = self.policy().components.clone();
        let hw_setting = self.policy().hw.clone();
        tokio::task::spawn_blocking(move || components::status(&settings, &hw_setting))
            .await
            .unwrap_or_default()
    }

    /// Run `pipeline`, forwarding progress to the client if it asked for it,
    /// and record the job.
    async fn execute(
        &self,
        pipeline: Pipeline,
        total: Option<f64>,
        meta: &RequestMetaObject,
        client: Peer<RoleServer>,
        job: JobContext,
    ) -> CallToolResult {
        let options = RunOptions {
            timeout: self.policy().run_timeout,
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
        // ffdsl kills the ffmpeg process (and no record is written).
        let started = SystemTime::now();
        let clock = Instant::now();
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

        let outcome = match &result {
            // Refused before ffmpeg started: nothing happened to record.
            Err(e @ FfmpegError::OutputExists { .. }) => return tool_error(e.to_string()),
            Ok(report) => Outcome {
                started,
                finished: SystemTime::now(),
                elapsed_secs: report.elapsed_secs,
                exit_code: report.exit_code,
                last_progress: report.last_progress.clone(),
                error: None,
            },
            Err(e) => Outcome {
                started,
                finished: SystemTime::now(),
                elapsed_secs: clock.elapsed().as_secs_f64(),
                exit_code: match e {
                    FfmpegError::NonZeroExit { status, .. } => Some(*status),
                    _ => None,
                },
                last_progress: None,
                error: Some(e.to_string()),
            },
        };
        let record = self.record(job, outcome).await;

        match result {
            Ok(report) => json_result(&RunResult { report, job: record }),
            Err(e) => {
                let mut message = e.to_string();
                if let Some(r) = record.as_ref().and_then(|r| r.record.as_ref()) {
                    message.push_str(&format!("\n\nThe failed job was recorded: {r}"));
                }
                tool_error(message)
            }
        }
    }

    /// Write the job record on a blocking thread (it hashes and probes).
    async fn record(&self, job: JobContext, outcome: Outcome) -> Option<JobRef> {
        if !self.journal.enabled() {
            return None;
        }
        let journal = self.journal.clone();
        let policy = self.policy().describe();
        let probe = self.probe_options();
        let recorded = tokio::task::spawn_blocking(move || journal.record(job, outcome, policy, &probe)).await;
        Some(recorded.unwrap_or_else(|e| JobRef {
            error: Some(format!("recording task failed: {e}")),
            ..JobRef::default()
        }))
    }

    /// Dry run or execute a recipe pipeline.
    async fn finish_recipe(
        &self,
        pipeline: Step<Pipeline>,
        execute: bool,
        total: Option<f64>,
        meta: &RequestMetaObject,
        client: Peer<RoleServer>,
        job: JobInfo,
    ) -> CallToolResult {
        let pipeline = match pipeline {
            Ok(p) => p,
            Err(result) => return result,
        };
        if execute {
            let ctx = job.context(&pipeline, total);
            self.execute(pipeline, total, meta, client, ctx).await
        } else {
            let mut preview = describe(&pipeline, None);
            preview.output_duration_secs = total;
            json_result(&preview)
        }
    }

    // ------------------------------------------ tool bodies (replayable) --

    async fn build_command(&self, req: PipelineRequest) -> CallToolResult {
        match self.prepare(&req).await {
            Ok(p) => {
                let mut preview = describe(&p.pipeline, p.plan.as_ref());
                preview.pre_commands = p.pre.iter().map(Pipeline::to_command_string).collect();
                json_result(&preview)
            }
            Err(result) => result,
        }
    }

    async fn run_pipeline(
        &self,
        req: PipelineRequest,
        replay_of: Option<String>,
        meta: &RequestMetaObject,
        client: Peer<RoleServer>,
    ) -> CallToolResult {
        let Prepared {
            pipeline,
            plan,
            validated,
            pre,
            cleanup,
        } = match self.prepare(&req).await {
            Ok(p) => p,
            Err(result) => return result,
        };
        let total = plan.as_ref().and_then(|p| p.output_duration);
        let mut job = JobInfo::new("ffmpeg_run", &req, req.job.as_ref(), replay_of);
        job.inputs.push(input_entry("main", &validated.main));
        for (i, p) in validated.append.iter().enumerate() {
            job.inputs
                .push((format!("append[{i}]"), p.to_string_lossy().into_owned(), true));
        }
        if let Some(p) = &validated.overlay {
            job.inputs
                .push(("overlay".into(), p.to_string_lossy().into_owned(), true));
        }
        if let Some(p) = &validated.audio_track {
            job.inputs
                .push(("audio_track".into(), p.to_string_lossy().into_owned(), true));
        }
        job.warnings = plan.as_ref().map(|p| p.notes.clone()).unwrap_or_default();
        // Pre-passes (stabilise analysis) first; they write only work files.
        for p in &pre {
            let options = RunOptions {
                timeout: self.policy().run_timeout,
            };
            if let Err(e) = p.run_with(options, |_| {}).await {
                remove_files(&cleanup);
                return tool_error(format!("the analysis pass before the main run failed: {e}"));
            }
        }
        let ctx = job.context(&pipeline, total);
        let result = self.execute(pipeline, total, meta, client, ctx).await;
        remove_files(&cleanup);
        result
    }

    fn check_meta(meta: Option<&JobMeta>) -> Step<()> {
        meta.map_or(Ok(()), JobMeta::check).map_err(tool_error)
    }

    async fn thumbnail(
        &self,
        req: ThumbnailRequest,
        replay_of: Option<String>,
        meta: &RequestMetaObject,
        client: Peer<RoleServer>,
    ) -> CallToolResult {
        let mut job = JobInfo::new("ffmpeg_thumbnail", &req, req.job.as_ref(), replay_of);
        let pipeline = async {
            Self::check_meta(req.job.as_ref())?;
            let (main, out) = validate_recipe(&self.policy(), &req.input, &req.output).map_err(tool_error)?;
            job.inputs.push(input_entry("main", &main));
            let duration = self.probe(source_path(&main)).await?.duration_secs;
            tools::thumbnail(&req, &main, &out, duration).map_err(tool_error)
        }
        .await;
        self.finish_recipe(pipeline, req.execute, None, meta, client, job).await
    }

    async fn contact_sheet(
        &self,
        req: ContactSheetRequest,
        replay_of: Option<String>,
        meta: &RequestMetaObject,
        client: Peer<RoleServer>,
    ) -> CallToolResult {
        let mut job = JobInfo::new("ffmpeg_contact_sheet", &req, req.job.as_ref(), replay_of);
        let mut total = None;
        let pipeline = async {
            Self::check_meta(req.job.as_ref())?;
            let (main, out) = validate_recipe(&self.policy(), &req.input, &req.output).map_err(tool_error)?;
            job.inputs.push(input_entry("main", &main));
            let duration = self.probe(source_path(&main)).await?.duration_secs;
            total = duration;
            tools::contact_sheet(&req, &main, &out, duration).map_err(tool_error)
        }
        .await;
        self.finish_recipe(pipeline, req.execute, total, meta, client, job)
            .await
    }

    async fn gif(
        &self,
        req: GifRequest,
        replay_of: Option<String>,
        meta: &RequestMetaObject,
        client: Peer<RoleServer>,
    ) -> CallToolResult {
        let mut job = JobInfo::new("ffmpeg_gif", &req, req.job.as_ref(), replay_of);
        let pipeline = Self::check_meta(req.job.as_ref()).and_then(|()| {
            validate_recipe(&self.policy(), &req.input, &req.output)
                .and_then(|(main, out)| {
                    job.inputs.push(input_entry("main", &main));
                    tools::gif(&req, &main, &out)
                })
                .map_err(tool_error)
        });
        let total = Some(req.length_secs.unwrap_or(5.0));
        self.finish_recipe(pipeline, req.execute, total, meta, client, job)
            .await
    }

    async fn extract_audio(
        &self,
        req: ExtractAudioRequest,
        replay_of: Option<String>,
        meta: &RequestMetaObject,
        client: Peer<RoleServer>,
    ) -> CallToolResult {
        let mut job = JobInfo::new("ffmpeg_extract_audio", &req, req.job.as_ref(), replay_of);
        let mut total = None;
        let pipeline = async {
            Self::check_meta(req.job.as_ref())?;
            let (main, out) = validate_recipe(&self.policy(), &req.input, &req.output).map_err(tool_error)?;
            job.inputs.push(input_entry("main", &main));
            let info = self.probe(source_path(&main)).await?;
            if !info.stream_info().has_audio {
                return Err(tool_error("the input has no audio stream"));
            }
            total = info.duration_secs;
            tools::extract_audio(&req, &main, &out, info.audio_codec() == Some("aac")).map_err(tool_error)
        }
        .await;
        self.finish_recipe(pipeline, req.execute, total, meta, client, job)
            .await
    }
}

impl FfdslServer {
    async fn transcribe(
        &self,
        req: TranscribeRequest,
        replay_of: Option<String>,
        meta: &RequestMetaObject,
        client: Peer<RoleServer>,
    ) -> CallToolResult {
        let mut job = JobInfo::new("ffmpeg_transcribe", &req, req.job.as_ref(), replay_of);
        let mut total = None;
        let mut out_path = None;
        let pipeline = async {
            Self::check_meta(req.job.as_ref())?;
            let (rows, avail) = self.components_status().await;
            if !avail.has(Component::Whisper) {
                return Err(component_error(&rows, Component::Whisper));
            }
            let main = self.policy().check_input(&req.input).map_err(tool_error)?;
            let out = self
                .policy()
                .check_output_ext(&req.output, Some(TRANSCRIPT_EXTENSIONS))
                .map_err(tool_error)?;
            if let InputSource::Local(p) = &main {
                check_distinct(p, &out).map_err(tool_error)?;
            }
            let policy = self.policy();
            let settings = &policy.components;
            let name = req.model.clone().unwrap_or_else(|| settings.whisper_model.clone());
            let model = components::whisper_model(&name).ok_or_else(|| {
                tool_error(format!(
                    "unknown whisper model {name:?}; installed: {}",
                    avail.whisper_models.join(", ")
                ))
            })?;
            if !avail.whisper_models.contains(&name) {
                return Err(tool_error(format!(
                    "whisper model {name} isn't installed (installed: {}). Install it with: ffdsl-mcp install whisper {name}",
                    if avail.whisper_models.is_empty() { "none".to_string() } else { avail.whisper_models.join(", ") }
                )));
            }
            let model_path = components::whisper_path(settings, model).ok_or_else(|| tool_error("no components folder"))?;
            let vad = components::vad_path(settings);
            job.inputs.push(input_entry("main", &main));
            let info = self.probe(source_path(&main)).await?;
            if !info.stream_info().has_audio {
                return Err(tool_error("the input has no audio stream to transcribe"));
            }
            total = info.duration_secs;
            out_path = Some(out.clone());
            tools::transcribe(&req, &main, &out, &model_path, vad.as_deref()).map_err(tool_error)
        }
        .await;
        let pipeline = match pipeline {
            Ok(p) => p,
            Err(result) => return result,
        };
        if req.execute {
            let mut ctx = job.context(&pipeline, total);
            ctx.outputs = out_path.into_iter().collect();
            self.execute(pipeline, total, meta, client, ctx).await
        } else {
            let mut preview = describe(&pipeline, None);
            preview.output_duration_secs = total;
            json_result(&preview)
        }
    }

    async fn compare_quality(&self, req: CompareQualityRequest) -> CallToolResult {
        let (rows, avail) = self.components_status().await;
        if !avail.has(Component::Vmaf) {
            return component_error(&rows, Component::Vmaf);
        }
        let prepared = async {
            let reference = self.policy().check_input(&req.reference).map_err(tool_error)?;
            let distorted = self.policy().check_input(&req.distorted).map_err(tool_error)?;
            let ri = self.probe(source_path(&reference)).await?.stream_info();
            let di = self.probe(source_path(&distorted)).await?.stream_info();
            if !ri.has_video || !di.has_video {
                return Err(tool_error("both files need a video stream"));
            }
            let size = ri
                .width
                .zip(ri.height)
                .ok_or_else(|| tool_error("the reference's resolution couldn't be determined"))?;
            let log = self
                .policy()
                .components
                .tmp_dir()
                .join(format!("vmaf-{}.json", uuid::Uuid::now_v7().simple()));
            let p = tools::compare_quality(&req, &reference, &distorted, size, &log).map_err(tool_error)?;
            Ok((p, log, ri.duration_secs.zip(di.duration_secs)))
        }
        .await;
        let (pipeline, log, durations) = match prepared {
            Ok(x) => x,
            Err(result) => return result,
        };
        let command = pipeline.to_command_string();
        let options = RunOptions {
            timeout: self.policy().run_timeout,
        };
        let run = pipeline.run_with(options, |_| {}).await;
        let text = std::fs::read_to_string(&log);
        let _ = std::fs::remove_file(&log);
        if let Err(e) = run {
            return tool_error(format!("the comparison failed: {e}"));
        }
        let text = match text {
            Ok(t) => t,
            Err(e) => return tool_error(format!("libvmaf wrote no log: {e}")),
        };
        match tools::parse_vmaf_log(&text) {
            Ok(mut scores) => {
                if let Some((r, d)) = durations {
                    if (r - d).abs() > 0.5 {
                        scores.note.push_str(&format!(
                            " The files differ in length ({r:.1} s vs {d:.1} s); only the overlap was scored."
                        ));
                    }
                }
                json_result(&serde_json::json!({ "scores": scores, "command": command }))
            }
            Err(e) => tool_error(e),
        }
    }
}

/// Deserialize a replayed request for `tool`.
fn replayed<T: serde::de::DeserializeOwned>(tool: &str, request: Value) -> Step<T> {
    serde_json::from_value(request)
        .map_err(|e| tool_error(format!("the changed request is not a valid {tool} request: {e}")))
}

#[tool_router]
impl FfdslServer {
    pub fn new(policy: Policy, journal: Journal) -> Self {
        Self {
            tool_router: Self::tool_router(),
            policy: Arc::new(LivePolicy::new(policy)),
            journal: Arc::new(journal),
        }
    }

    #[tool(
        description = "Inspect a media file with ffprobe: container, duration, size, bitrate, and per-stream codec, resolution, frame rate, pixel format, sample rate and channels. Use this before choosing encoding options. `path` must be absolute.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn ffmpeg_probe(&self, Parameters(req): Parameters<ProbeRequest>) -> Result<CallToolResult, McpError> {
        let target = match self.policy().check_input(&req.path) {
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
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn ffmpeg_build_command(
        &self,
        Parameters(req): Parameters<PipelineRequest>,
    ) -> Result<CallToolResult, McpError> {
        Ok(self.build_command(req).await)
    }

    #[tool(
        description = "Build and EXECUTE an ffmpeg pipeline, writing the output file, and wait for it to finish (progress notifications are sent if the client asks for them). Takes the same arguments as ffmpeg_build_command; preview with that first. Fails without changing anything if the output exists and overwrite is false. Returns the exit code, final progress, elapsed time, exact argv, and `job`: the id and paths of the job record (a detailed, replayable account of the run). Give `job: {label, group, notes}` to describe the step in the record.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn ffmpeg_run(
        &self,
        Parameters(req): Parameters<PipelineRequest>,
        meta: RequestMetaObject,
        client: Peer<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        Ok(self.run_pipeline(req, None, &meta, client).await)
    }

    #[tool(
        description = "List the ffmpeg filters on this computer and whether this server allows each one in a raw filter_complex (blocked ones come with the reason). Without arguments it returns the allowed filters; pass `query` (e.g. \"blur\", \"echo\", \"transition\") to search the whole ffmpeg build, or `status: \"blocked\"` to see what is refused. GPU filters (e.g. scale_vulkan, scale_qsv) are allowed for the GPU types that pass a test run on this computer; `hardware` lists them. Use it before writing a filter_complex, or when the user asks what effects are available.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn ffmpeg_list_filters(
        &self,
        Parameters(req): Parameters<ListFiltersRequest>,
    ) -> Result<CallToolResult, McpError> {
        let setting = self.policy().hw.clone();
        let output = tokio::task::spawn_blocking(move || {
            let text = filters::ffmpeg_filters_output()?;
            // GPU types are tested once per process (a few seconds the first time).
            let view = filters::HwView {
                off: setting == HwSetting::Off,
                statuses: if setting == HwSetting::Off {
                    Vec::new()
                } else {
                    hw::detect(&setting).to_vec()
                },
            };
            Ok::<_, String>((text, view))
        })
        .await
        .map_err(|e| format!("ffmpeg -filters task failed: {e}"))
        .and_then(|r| r);
        Ok(match output {
            Ok((text, view)) => json_result(&filters::select(
                filters::parse_filters(&text, &view),
                &req,
                self.policy().allow_filter_complex,
                &view,
            )),
            Err(message) => tool_error(message),
        })
    }

    #[tool(
        description = "Save one frame of a video as an image (.png, .jpg or .webp). Default time: 10% into the video; default width: the video's. Dry run unless execute=true: first call without execute and show the command, then repeat with execute=true.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn ffmpeg_thumbnail(
        &self,
        Parameters(req): Parameters<ThumbnailRequest>,
        meta: RequestMetaObject,
        client: Peer<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        Ok(self.thumbnail(req, None, &meta, client).await)
    }

    #[tool(
        description = "Make a contact sheet: a grid of frames sampled evenly across the whole video, saved as one image (.png, .jpg or .webp). Defaults: 4 columns x 4 rows, 320 px per frame. Dry run unless execute=true.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn ffmpeg_contact_sheet(
        &self,
        Parameters(req): Parameters<ContactSheetRequest>,
        meta: RequestMetaObject,
        client: Peer<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        Ok(self.contact_sheet(req, None, &meta, client).await)
    }

    #[tool(
        description = "Turn part of a video into an animated, looping GIF with an optimised palette. Defaults: start 0 s, 5 s long, 480 px wide, 12 fps (length is capped at 30 s). Dry run unless execute=true.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn ffmpeg_gif(
        &self,
        Parameters(req): Parameters<GifRequest>,
        meta: RequestMetaObject,
        client: Peer<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        Ok(self.gif(req, None, &meta, client).await)
    }

    #[tool(
        description = "Extract the audio track to its own file. The format follows the output extension: .mp3, .m4a/.aac, .wav, .flac, .opus or .ogg; an AAC source going to .m4a is copied without re-encoding. Dry run unless execute=true.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn ffmpeg_extract_audio(
        &self,
        Parameters(req): Parameters<ExtractAudioRequest>,
        meta: RequestMetaObject,
        client: Peer<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        Ok(self.extract_audio(req, None, &meta, client).await)
    }

    #[tool(
        description = "Show the optional components (stabilise, rubberband, libplacebo, vmaf, lensfun, whisper, frei0r, ladspa, avisynth, vapoursynth): what each adds, whether it is enabled, compiled into ffmpeg and installed, the setting that turns it on and the command that installs it. Installed frei0r/LADSPA plugins and whisper models are listed under `items`. Use it before an effect that needs a component, or when the user asks what extras are available.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn ffmpeg_components(
        &self,
        Parameters(_req): Parameters<ComponentsRequest>,
    ) -> Result<CallToolResult, McpError> {
        let (rows, _) = self.components_status().await;
        let dir = self.policy().components.dir.as_ref().map(|d| d.display().to_string());
        Ok(json_result(&serde_json::json!({
            "components_dir": dir,
            "components": rows,
            "how_to_enable": "Install with `ffdsl-mcp install <name>` in a terminal, then turn it on: the user with `ffdsl-mcp config set <name> on`, or you with ffmpeg_settings_change (the user confirms). No restart needed.",
        })))
    }

    #[tool(
        description = "Transcribe speech to subtitles or text with whisper (optional component): writes .srt (subtitles with timings), .txt or .json. `language` is a two-letter code or \"auto\"; `translate: true` gives English. Dry run unless execute=true. Burn the .srt in afterwards, or keep it as a sidecar file.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn ffmpeg_transcribe(
        &self,
        Parameters(req): Parameters<TranscribeRequest>,
        meta: RequestMetaObject,
        client: Peer<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        Ok(self.transcribe(req, None, &meta, client).await)
    }

    #[tool(
        description = "Score how close a processed video is to the original (optional vmaf component): VMAF (0-100, perceptual), PSNR and SSIM. The distorted video is scaled to the reference's size. Use it to compare encodes, e.g. after choosing a crf. Writes nothing.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn ffmpeg_compare_quality(
        &self,
        Parameters(req): Parameters<CompareQualityRequest>,
    ) -> Result<CallToolResult, McpError> {
        Ok(self.compare_quality(req).await)
    }

    #[tool(
        description = "Show ffdsl's settings: every setting with its value, where it comes from (the app's environment, the settings file, or the default), whether it is harmless, protected or terminal-only, and whether an authenticator app is set up. Use it before ffmpeg_settings_change, or when the user asks what is switched on.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn ffmpeg_settings(&self, Parameters(_req): Parameters<SettingsRequest>) -> Result<CallToolResult, McpError> {
        let path = crate::settings::settings_path();
        let file = path
            .as_deref()
            .map(crate::settings::SettingsFile::load)
            .transpose()
            .unwrap_or_default()
            .unwrap_or_default();
        Ok(json_result(&serde_json::json!({
            "settings_file": path.map(|p| p.display().to_string()),
            "settings": crate::settings::effective(&file),
            "authenticator_enrolled": crate::totp::enrolled(),
            "how_to_change": "Ask with ffmpeg_settings_change; the user approves in a window on their desktop. Harmless settings need a Yes; protected ones that widen access (URL inputs, raw filter_complex, scripts, more folders) need a code from the user's authenticator app. Settings from the app's environment and terminal-only settings can't be changed here.",
        })))
    }

    #[tool(
        description = "Ask to change ffdsl's settings, e.g. turn on an optional component: {\"changes\": {\"whisper\": \"on\"}, \"reason\": \"to make subtitles you asked for\"}. The user is asked to approve in a window on their desktop that shows the server's own description of the change: harmless changes need a Yes; changes that widen what you can do (URL inputs, raw filter_complex, AviSynth/VapourSynth scripts, more folders) need a code from the user's authenticator app and expire after 60 minutes unless `permanent`. Only ask for changes the user wants. Wait for the result; the window waits up to 55 s. Applies at once, no restart.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn ffmpeg_settings_change(
        &self,
        Parameters(req): Parameters<SettingsChangeRequest>,
    ) -> Result<CallToolResult, McpError> {
        let result = tokio::task::spawn_blocking(move || crate::settings::ai_change(&req))
            .await
            .map_err(|e| format!("settings task failed: {e}"))
            .and_then(|r| r);
        Ok(match result {
            Ok(v) => json_result(&v),
            Err(e) => tool_error(e),
        })
    }

    #[tool(
        description = "List recorded jobs, newest first: id, tool, status, time, label, group, input and output files. Every executed ffmpeg_run / recipe is recorded, successful or not. Filter with `query` (id, tool, label, group or path text), `group` or `status`. Use ffmpeg_get_job for the full account of one job.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn ffmpeg_list_jobs(&self, Parameters(req): Parameters<ListJobsRequest>) -> Result<CallToolResult, McpError> {
        let limit = req.limit.unwrap_or(20).clamp(1, 200);
        Ok(match self.journal.summaries() {
            Ok(all) => {
                let total = all.len();
                let jobs = jobs::filter_summaries(all, req.query.as_deref(), req.group.as_deref(), req.status, limit);
                json_result(&serde_json::json!({ "total_recorded": total, "returned": jobs.len(), "jobs": jobs }))
            }
            Err(e) => tool_error(e),
        })
    }

    #[tool(
        description = "The detailed account of a recorded job: the exact request (replayable), argv, ffmpeg and server versions, timings, warnings, every input and output with size, SHA-256 and probe summary, and which earlier job each input came from. Look it up by `id` or by `output_path` (\"how was this file made?\"). `lineage: true` adds every earlier job in the chain (the whole multi-step workflow). `format: \"markdown\"` returns a readable report; with `save_to` (an absolute .md path) it is also saved.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn ffmpeg_get_job(&self, Parameters(req): Parameters<GetJobRequest>) -> Result<CallToolResult, McpError> {
        let journal = self.journal.clone();
        let policy = self.policy().clone();
        let result = tokio::task::spawn_blocking(move || -> Result<CallToolResult, String> {
            let record = match (&req.id, &req.output_path) {
                (Some(id), None) => journal.load(id)?,
                (None, Some(path)) => journal.find_by_output(path)?,
                _ => return Err("give exactly one of `id` or `output_path`".into()),
            };
            let records = if req.lineage {
                journal.lineage(record)
            } else {
                vec![record]
            };
            match req.format {
                ReportFormat::Json => {
                    if req.save_to.is_some() {
                        return Err("save_to needs format \"markdown\"".into());
                    }
                    Ok(if records.len() == 1 {
                        json_result(&records[0])
                    } else {
                        json_result(&serde_json::json!({ "steps": records }))
                    })
                }
                ReportFormat::Markdown => {
                    let md = jobs::render_markdown(&records);
                    let mut result = CallToolResult::success(vec![ContentBlock::text(md.clone())]);
                    if let Some(raw) = &req.save_to {
                        let path = policy.check_report_output(raw)?;
                        std::fs::write(&path, md).map_err(|e| format!("could not write {}: {e}", path.display()))?;
                        result
                            .content
                            .push(ContentBlock::text(format!("Saved to {}", path.display())));
                    }
                    Ok(result)
                }
            }
        })
        .await;
        Ok(match result {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => tool_error(e),
            Err(e) => tool_error(format!("job lookup failed: {e}")),
        })
    }

    #[tool(
        description = "Repeat a recorded job, as-is or changed. `changes` is a JSON merge patch (RFC 7396) over the recorded request: give only what differs, e.g. a new `input` and `output` to apply the same effects to another file, or {\"effects\": {\"speed\": 2}}; `null` removes a field. `overwrite` resets to false unless `changes` sets it. Dry run unless execute=true: first call without execute and show the command, then repeat with execute=true. The new job's record links back via `replay_of`.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn ffmpeg_replay_job(
        &self,
        Parameters(req): Parameters<ReplayJobRequest>,
        meta: RequestMetaObject,
        client: Peer<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        let journal = self.journal.clone();
        let id = req.id.clone();
        let record = match tokio::task::spawn_blocking(move || journal.load(&id)).await {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => return Ok(tool_error(e)),
            Err(e) => return Ok(tool_error(format!("job lookup failed: {e}"))),
        };

        let mut request = record.request.clone();
        if let Value::Object(map) = &mut request {
            map.insert("overwrite".into(), Value::Bool(false));
            map.remove("execute");
            map.remove("job");
        }
        if let Some(changes) = &req.changes {
            if !changes.is_object() {
                return Ok(tool_error(
                    "changes must be a JSON object (a merge patch over the recorded request)",
                ));
            }
            jobs::merge_patch(&mut request, changes);
        }
        let job_meta = req.job.clone().unwrap_or_else(|| record.job.clone());
        if !job_meta.is_empty() {
            request["job"] = serde_json::to_value(&job_meta).unwrap_or(Value::Null);
        }
        let shown = {
            let mut r = request.clone();
            if let Value::Object(map) = &mut r {
                map.remove("job");
            }
            jobs::compact(&mut r, false);
            serde_json::to_string_pretty(&r).unwrap_or_default()
        };

        let replay_of = Some(record.id.clone());
        let execute = req.execute;
        let tool = record.tool.as_str();
        let mut result = match tool {
            "ffmpeg_run" => match replayed::<PipelineRequest>(tool, request) {
                Ok(r) if execute => self.run_pipeline(r, replay_of, &meta, client).await,
                Ok(r) => self.build_command(r).await,
                Err(e) => e,
            },
            "ffmpeg_thumbnail" => match replayed::<ThumbnailRequest>(tool, request) {
                Ok(r) => {
                    self.thumbnail(ThumbnailRequest { execute, ..r }, replay_of, &meta, client)
                        .await
                }
                Err(e) => e,
            },
            "ffmpeg_contact_sheet" => match replayed::<ContactSheetRequest>(tool, request) {
                Ok(r) => {
                    self.contact_sheet(ContactSheetRequest { execute, ..r }, replay_of, &meta, client)
                        .await
                }
                Err(e) => e,
            },
            "ffmpeg_gif" => match replayed::<GifRequest>(tool, request) {
                Ok(r) => self.gif(GifRequest { execute, ..r }, replay_of, &meta, client).await,
                Err(e) => e,
            },
            "ffmpeg_extract_audio" => match replayed::<ExtractAudioRequest>(tool, request) {
                Ok(r) => {
                    self.extract_audio(ExtractAudioRequest { execute, ..r }, replay_of, &meta, client)
                        .await
                }
                Err(e) => e,
            },
            "ffmpeg_transcribe" => match replayed::<TranscribeRequest>(tool, request) {
                Ok(r) => {
                    self.transcribe(TranscribeRequest { execute, ..r }, replay_of, &meta, client)
                        .await
                }
                Err(e) => e,
            },
            other => tool_error(format!(
                "job {} was made by {other}, which can't be replayed",
                record.id
            )),
        };
        let note = format!(
            "{} job {} ({}) with this request:\n{shown}",
            if execute { "Replayed" } else { "Dry run of replaying" },
            record.id,
            record.tool
        );
        result.content.insert(0, ContentBlock::text(note));
        Ok(result)
    }
}

#[tool_handler]
impl ServerHandler for FfdslServer {
    fn get_info(&self) -> ServerConfig {
        let mut config = ServerConfig::new(ServerCapabilities::builder().enable_tools().build());
        // Identify as ffdsl-mcp (the SDK's default is its own name).
        config.server_info.name = "ffdsl-mcp".into();
        config.server_info.version = env!("CARGO_PKG_VERSION").into();
        config.instructions = Some(format!(
            "Builds and runs ffmpeg pipelines on this computer. Workflow: ffmpeg_probe the input, \
             ffmpeg_build_command to preview (nothing runs), show the command to the user, then \
             ffmpeg_run to execute. Prefer the named `effects` (fit, fades, speed, colour, look, text, \
             audio loudness, ...) and `append`/`overlay`/`audio_track` over raw filter_complex. \
             The recipe tools (ffmpeg_thumbnail, ffmpeg_contact_sheet, ffmpeg_gif, ffmpeg_extract_audio) \
             are dry runs unless execute=true. ffmpeg_list_filters shows which ffmpeg filters exist \
             and which filter_complex may use. ffmpeg_components lists optional extras (stabilise, lens correction, \
             HDR to SDR, pitch shift, frei0r/LADSPA plugins, whisper transcription via ffmpeg_transcribe, quality \
             scores via ffmpeg_compare_quality, AviSynth/VapourSynth script inputs) and whether each is usable; \
             ffmpeg_settings shows what is switched on; ffmpeg_settings_change asks the user (in a window on \
             their desktop) to switch something on or off. filter_complex may also use GPU filters for the GPU types that work here \
             (wrap them in hwupload ... hwdownload; the server sets up the device). Every executed job is recorded with its exact request, \
             argv, versions and file hashes: pass `job: {{label, group}}` to name steps of one piece of \
             work; ffmpeg_list_jobs / ffmpeg_get_job (lineage, markdown) report what was done; \
             ffmpeg_replay_job repeats a job, optionally changed. Use absolute paths. Server policy: {}; {}.",
            self.policy().describe(),
            self.journal.settings.describe()
        ));
        config
    }
}

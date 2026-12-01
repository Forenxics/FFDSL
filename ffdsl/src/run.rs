//! Running a [`Pipeline`]: a thin layer over the crate's dependency-free
//! process runner, adding the existing-output check, progress events, and
//! async/cancellation plumbing.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::FfmpegError;
use crate::exec::{self, CancelOnDrop, ExecOptions};
use crate::pipeline::{Pipeline, FFMPEG};
use crate::progress::ProgressEvent;
use crate::progress_parse::ProgressParser;

/// Options for running a pipeline.
#[derive(Debug, Clone, Default)]
pub struct RunOptions {
    /// Stop ffmpeg if it runs longer than this. `None` (the default) means
    /// no limit.
    pub timeout: Option<Duration>,
}

impl RunOptions {
    /// Options with the given timeout.
    pub fn with_timeout(timeout: Duration) -> Self {
        Self {
            timeout: Some(timeout),
        }
    }
}

/// The outcome of a successful `ffmpeg` run.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct RunReport {
    /// The process exit code (always `0` for a report; failures are errors).
    pub exit_code: Option<i32>,
    /// The final progress update, if ffmpeg produced one.
    pub last_progress: Option<ProgressEvent>,
    /// The output paths this pipeline was configured to produce.
    pub output_paths: Vec<String>,
    /// The command that ran, quoted for display.
    pub command: String,
    /// The exact argument vector that ran, program name first.
    pub argv: Vec<String>,
    /// Wall-clock run time in seconds.
    pub elapsed_secs: f64,
}

impl Pipeline {
    /// Run to completion with default options (no timeout).
    ///
    /// # Errors
    ///
    /// See [`FfmpegError`]. In particular [`FfmpegError::OutputExists`] is
    /// returned **before** ffmpeg starts if an output file exists and
    /// overwriting it wasn't allowed.
    pub async fn run(&self) -> Result<RunReport, FfmpegError> {
        self.run_with(RunOptions::default(), |_| {}).await
    }

    /// Run to completion, calling `on_progress` for each progress update.
    ///
    /// # Errors
    ///
    /// See [`Pipeline::run`].
    pub async fn run_with_progress<F>(&self, on_progress: F) -> Result<RunReport, FfmpegError>
    where
        F: FnMut(&ProgressEvent) + Send + 'static,
    {
        self.run_with(RunOptions::default(), on_progress).await
    }

    /// Run to completion with `options`, calling `on_progress` for each
    /// progress update. The callback runs on a blocking worker thread, so
    /// keep it cheap (e.g. send into a channel).
    ///
    /// **Cancellation:** if the returned future is dropped before it
    /// completes (for example because an MCP client cancelled the request),
    /// the ffmpeg process is killed rather than left running.
    ///
    /// # Errors
    ///
    /// See [`Pipeline::run`].
    pub async fn run_with<F>(&self, options: RunOptions, on_progress: F) -> Result<RunReport, FfmpegError>
    where
        F: FnMut(&ProgressEvent) + Send + 'static,
    {
        let pipeline = self.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let _kill_if_dropped = CancelOnDrop(cancel.clone());
        tokio::task::spawn_blocking(move || pipeline.run_blocking_inner(&options, Some(cancel), on_progress))
            .await
            .map_err(|e| FfmpegError::Internal(format!("ffmpeg task failed: {e}")))?
    }

    /// Blocking version of [`Pipeline::run_with`], for callers without an
    /// async runtime.
    ///
    /// # Errors
    ///
    /// See [`Pipeline::run`].
    pub fn run_blocking<F>(&self, options: &RunOptions, on_progress: F) -> Result<RunReport, FfmpegError>
    where
        F: FnMut(&ProgressEvent),
    {
        self.run_blocking_inner(options, None, on_progress)
    }

    fn run_blocking_inner<F>(
        &self,
        options: &RunOptions,
        cancel: Option<Arc<AtomicBool>>,
        mut on_progress: F,
    ) -> Result<RunReport, FfmpegError>
    where
        F: FnMut(&ProgressEvent),
    {
        let blocked = self.blocked_outputs();
        if !blocked.is_empty() {
            return Err(FfmpegError::OutputExists { paths: blocked });
        }

        let exec_options = ExecOptions {
            timeout: options.timeout,
            cancel,
            env: self.env_vars().to_vec(),
        };
        let mut parser = ProgressParser::new();
        let mut last_progress: Option<ProgressEvent> = None;

        let outcome = exec::run_process(FFMPEG, &self.exec_args(), &exec_options, |line| {
            if let Some(parsed) = parser.feed(line) {
                let event = ProgressEvent::from(parsed);
                on_progress(&event);
                last_progress = Some(event);
            }
        })
        .map_err(|e| FfmpegError::from_exec(FFMPEG, e))?;

        if !outcome.status.success() {
            return Err(FfmpegError::NonZeroExit {
                program: FFMPEG,
                status: outcome.status.code().unwrap_or(-1),
                stderr_tail: outcome.stderr_tail,
            });
        }

        Ok(RunReport {
            exit_code: outcome.status.code(),
            last_progress,
            output_paths: self
                .outputs()
                .iter()
                .map(|o| o.path().to_string_lossy().into_owned())
                .collect(),
            command: self.to_command_string(),
            argv: self.argv(),
            elapsed_secs: outcome.elapsed.as_secs_f64(),
        })
    }
}

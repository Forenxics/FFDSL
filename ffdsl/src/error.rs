//! Error type for running and probing.

use std::path::PathBuf;

use crate::exec::ExecError;

/// Errors from running a [`Pipeline`](crate::Pipeline) or probing a file.
///
/// Every variant is actually produced by the crate. (The audit found two
/// variants that never were; they have been removed.)
#[derive(Debug, thiserror::Error)]
pub enum FfmpegError {
    /// The program could not be started, most often because it isn't on
    /// `PATH`.
    #[error("could not start `{program}` (is it installed and on PATH?): {source}")]
    Spawn {
        /// `"ffmpeg"` or `"ffprobe"`.
        program: &'static str,
        /// The underlying OS error.
        #[source]
        source: std::io::Error,
    },

    /// The program exited with a failure status.
    #[error("`{program}` exited with status {status}:\n{stderr_tail}")]
    NonZeroExit {
        /// `"ffmpeg"` or `"ffprobe"`.
        program: &'static str,
        /// The exit code (`-1` if the process was ended by a signal).
        status: i32,
        /// The last part of stderr, as whole lines.
        stderr_tail: String,
    },

    /// Output files already exist and overwriting them wasn't allowed. This is
    /// checked before ffmpeg starts.
    #[error("refusing to overwrite existing output file(s) {paths:?}; allow overwriting to replace them")]
    OutputExists {
        /// The existing files.
        paths: Vec<PathBuf>,
    },

    /// The run exceeded its timeout and the process was killed.
    #[error("`{program}` timed out after {secs}s and was stopped:\n{stderr_tail}")]
    TimedOut {
        /// `"ffmpeg"` or `"ffprobe"`.
        program: &'static str,
        /// The timeout, in seconds.
        secs: u64,
        /// stderr captured before the process was stopped.
        stderr_tail: String,
    },

    /// The run was cancelled (e.g. the caller's future was dropped) and the
    /// process was killed.
    #[error("`{program}` was cancelled")]
    Cancelled {
        /// `"ffmpeg"` or `"ffprobe"`.
        program: &'static str,
    },

    /// `ffprobe` succeeded but its JSON output could not be understood.
    #[error("could not parse ffprobe output: {0}")]
    ProbeParse(String),

    /// An I/O error while supervising the process, or a failed background
    /// task. Not expected in normal operation.
    #[error("internal error: {0}")]
    Internal(String),
}

impl FfmpegError {
    /// Convert a runner error, attributing it to `program`.
    pub(crate) fn from_exec(program: &'static str, err: ExecError) -> Self {
        match err {
            ExecError::Spawn(source) => Self::Spawn { program, source },
            ExecError::Io(e) => Self::Internal(format!("I/O error while running {program}: {e}")),
            ExecError::TimedOut { after, stderr_tail } => Self::TimedOut {
                program,
                secs: after.as_secs(),
                stderr_tail,
            },
            ExecError::Cancelled => Self::Cancelled { program },
        }
    }
}

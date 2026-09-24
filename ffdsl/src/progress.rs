//! The public progress type reported while a pipeline runs.

use serde::{Deserialize, Serialize};

use crate::progress_parse::ParsedProgress;

/// One progress update from a running ffmpeg process, parsed from its
/// machine-readable `-progress` output (see [`crate::progress_parse`]).
///
/// Fields are `None` when ffmpeg reports `N/A`, e.g. before the first frame
/// is encoded or for values that don't apply to an audio-only output.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ProgressEvent {
    /// Output frames written so far.
    pub frame: Option<u64>,
    /// Current encoding frames per second.
    pub fps: Option<f64>,
    /// Current output bitrate in kbit/s.
    pub bitrate_kbps: Option<f64>,
    /// Bytes written so far.
    pub total_size_bytes: Option<u64>,
    /// Output time reached so far, in seconds.
    pub time_secs: Option<f64>,
    /// Encoding speed relative to real time (e.g. `2.0` = twice real time).
    pub speed: Option<f64>,
    /// True for the final update of a run.
    pub is_end: bool,
}

impl From<ParsedProgress> for ProgressEvent {
    fn from(p: ParsedProgress) -> Self {
        Self {
            frame: p.frame,
            fps: p.fps,
            bitrate_kbps: p.bitrate_kbps,
            total_size_bytes: p.total_size_bytes,
            time_secs: p.out_time_secs,
            speed: p.speed,
            is_end: p.is_end,
        }
    }
}

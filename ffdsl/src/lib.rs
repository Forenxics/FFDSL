//! `ffdsl`: a typed Rust DSL for building and running
//! [ffmpeg](https://ffmpeg.org) command pipelines.
//!
//! The crate doesn't reimplement ffmpeg. It provides a typed builder over
//! the command-line grammar (inputs, outputs, filter graphs) that lowers to
//! an exact argument vector, and a runner that executes the `ffmpeg` /
//! `ffprobe` binaries on `PATH` with:
//! - a timeout and cancellation (a dropped future kills the process);
//! - no stdin, so ffmpeg can never block on a prompt;
//! - protection against overwriting existing files, checked before ffmpeg
//!   starts;
//! - machine-readable progress events.
//!
//! Nothing ever goes through a shell. For options the DSL doesn't model,
//! every builder has a `.raw_arg(...)` escape hatch.
//!
//! On top of the builder:
//! - [`effects`]: named, validated effect presets (fit, fades, speed,
//!   colour, text, loudness, …) and multi-input compositions (appended
//!   clips, image overlays, audio tracks) compiled into filter graphs.
//! - [`recipes`]: one-call pipelines for thumbnails, contact sheets, GIFs
//!   and audio extraction.
//!
//! # Example
//!
//! ```
//! use ffdsl::{Input, Output, Pipeline};
//!
//! let pipeline = Pipeline::new()
//!     .input(Input::new("in.mp4"))
//!     .output(Output::new("out.mp4").video_codec("libx264").crf(23).audio_codec("aac"));
//!
//! // The pipeline's own arguments. `-n` means "never overwrite";
//! // `.overwrite(true)` switches it to `-y`.
//! assert_eq!(
//!     pipeline.to_args(),
//!     ["-n", "-i", "in.mp4", "-c:v", "libx264", "-crf", "23", "-c:a", "aac", "out.mp4"]
//! );
//! // `argv()` is exactly what runs: program name, fixed runtime flags
//! // (`-nostdin`, `-progress pipe:1`, ...), then the arguments above.
//! assert_eq!(pipeline.argv()[0], "ffmpeg");
//! ```

pub mod effects;
mod error;
mod exec;
pub mod filter_graph;
mod input;
mod output;
mod pipeline;
pub mod probe;
mod progress;
pub mod progress_parse;
pub mod quote;
pub mod recipes;
mod run;
mod tail;

pub use error::FfmpegError;
pub use filter_graph::{FilterGraph, FilterGraphError, FilterNode};
pub use input::Input;
pub use output::Output;
pub use pipeline::{is_local_path, Pipeline, FFMPEG, RUNTIME_FLAGS};
pub use probe::{probe, probe_blocking, probe_with, MediaInfo, ProbeOptions, StreamInfo, FFPROBE};
pub use progress::ProgressEvent;
pub use run::{RunOptions, RunReport};

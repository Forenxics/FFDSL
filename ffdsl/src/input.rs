//! Typed builder for ffmpeg `-i` inputs and their pre-input options.

use std::path::{Path, PathBuf};

/// An ffmpeg input source and its associated options.
///
/// Options that must appear *before* `-i` on the command line (like
/// `-ss` for seeking into the input, or `-stream_loop`) are tracked
/// separately from the input path so [`Input::to_args`] can order them
/// correctly.
#[derive(Debug, Clone)]
pub struct Input {
    path: PathBuf,
    pre_args: Vec<(String, String)>,
    raw_args: Vec<String>,
}

impl Input {
    /// Start a new input from a file path or URL.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            pre_args: Vec::new(),
            raw_args: Vec::new(),
        }
    }

    /// Seek to this timestamp before decoding (`-ss`, placed before `-i`
    /// for fast input seeking). Accepts any ffmpeg-recognized time syntax,
    /// e.g. `"00:00:30"` or `"30"`.
    #[must_use]
    pub fn seek(mut self, timestamp: impl Into<String>) -> Self {
        self.pre_args.push(("-ss".into(), timestamp.into()));
        self
    }

    /// Loop this input the given number of times (`-stream_loop`). `-1`
    /// loops indefinitely.
    #[must_use]
    pub fn stream_loop(mut self, count: i32) -> Self {
        self.pre_args.push(("-stream_loop".into(), count.to_string()));
        self
    }

    /// Force ffmpeg to interpret this input using the given demuxer
    /// (`-f`), e.g. `"rawvideo"` or `"concat"`.
    #[must_use]
    pub fn format(mut self, demuxer: impl Into<String>) -> Self {
        self.pre_args.push(("-f".into(), demuxer.into()));
        self
    }

    /// Set the input frame rate hint (`-r`), useful for raw or
    /// ambiguous-rate sources.
    #[must_use]
    pub fn frame_rate(mut self, fps: impl Into<String>) -> Self {
        self.pre_args.push(("-r".into(), fps.into()));
        self
    }

    /// Restrict which protocols ffmpeg may use while reading this input
    /// (`-protocol_whitelist`). For example, `"file"` keeps a local input
    /// local: a playlist file can't make ffmpeg fetch URLs or read other
    /// files through protocols like `concat:`.
    #[must_use]
    pub fn protocol_whitelist(mut self, protocols: impl Into<String>) -> Self {
        self.pre_args.push(("-protocol_whitelist".into(), protocols.into()));
        self
    }

    /// Escape hatch: pass an arbitrary flag and value before `-i`, for
    /// anything this builder doesn't model yet.
    #[must_use]
    pub fn raw_arg(mut self, flag: impl Into<String>, value: impl Into<String>) -> Self {
        self.raw_args.push(flag.into());
        self.raw_args.push(value.into());
        self
    }

    /// The input path or URL as given.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Lower to the argument sequence for this input, including the
    /// trailing `-i <path>`.
    pub fn to_args(&self) -> Vec<String> {
        let mut args = Vec::new();
        for (flag, value) in &self.pre_args {
            args.push(flag.clone());
            args.push(value.clone());
        }
        args.extend(self.raw_args.clone());
        args.push("-i".to_string());
        args.push(self.path.to_string_lossy().into_owned());
        args
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_input_lowers_to_dash_i() {
        let input = Input::new("in.mp4");
        assert_eq!(input.to_args(), vec!["-i", "in.mp4"]);
    }

    #[test]
    fn seek_is_placed_before_dash_i() {
        let input = Input::new("in.mp4").seek("00:00:10");
        assert_eq!(input.to_args(), vec!["-ss", "00:00:10", "-i", "in.mp4"]);
    }

    #[test]
    fn protocol_whitelist_is_placed_before_dash_i() {
        let input = Input::new("in.mp4").protocol_whitelist("file");
        assert_eq!(input.to_args(), vec!["-protocol_whitelist", "file", "-i", "in.mp4"]);
    }

    #[test]
    fn raw_arg_escape_hatch_is_preserved() {
        let input = Input::new("in.mp4").raw_arg("-vsync", "0");
        assert_eq!(input.to_args(), vec!["-vsync", "0", "-i", "in.mp4"]);
    }
}

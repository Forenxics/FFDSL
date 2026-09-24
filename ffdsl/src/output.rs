//! Typed builder for ffmpeg output files and their encoding options.

use std::path::{Path, PathBuf};

/// An ffmpeg output target and its associated encoding options.
#[derive(Debug, Clone)]
pub struct Output {
    path: PathBuf,
    args: Vec<(String, String)>,
    maps: Vec<String>,
    raw_args: Vec<String>,
    filter_complex: Option<String>,
    overwrite: bool,
}

impl Output {
    /// Start a new output targeting a file path.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            args: Vec::new(),
            maps: Vec::new(),
            raw_args: Vec::new(),
            filter_complex: None,
            overwrite: false,
        }
    }

    /// Set the video codec (`-c:v`), e.g. `"libx264"`, `"libx265"`, `"copy"`.
    #[must_use]
    pub fn video_codec(mut self, codec: impl Into<String>) -> Self {
        self.args.push(("-c:v".into(), codec.into()));
        self
    }

    /// Set the audio codec (`-c:a`), e.g. `"aac"`, `"copy"`.
    #[must_use]
    pub fn audio_codec(mut self, codec: impl Into<String>) -> Self {
        self.args.push(("-c:a".into(), codec.into()));
        self
    }

    /// Set the constant rate factor (`-crf`) for quality-based encoding.
    #[must_use]
    pub fn crf(mut self, value: u8) -> Self {
        self.args.push(("-crf".into(), value.to_string()));
        self
    }

    /// Set the target video bitrate (`-b:v`), e.g. `"4M"`.
    #[must_use]
    pub fn video_bitrate(mut self, bitrate: impl Into<String>) -> Self {
        self.args.push(("-b:v".into(), bitrate.into()));
        self
    }

    /// Set the target audio bitrate (`-b:a`), e.g. `"192k"`.
    #[must_use]
    pub fn audio_bitrate(mut self, bitrate: impl Into<String>) -> Self {
        self.args.push(("-b:a".into(), bitrate.into()));
        self
    }

    /// Set the output resolution (`-s`), e.g. `"1280x720"`.
    #[must_use]
    pub fn resolution(mut self, resolution: impl Into<String>) -> Self {
        self.args.push(("-s".into(), resolution.into()));
        self
    }

    /// Set the output frame rate (`-r`).
    #[must_use]
    pub fn frame_rate(mut self, fps: impl Into<String>) -> Self {
        self.args.push(("-r".into(), fps.into()));
        self
    }

    /// Limit total output duration (`-t`).
    #[must_use]
    pub fn duration(mut self, duration: impl Into<String>) -> Self {
        self.args.push(("-t".into(), duration.into()));
        self
    }

    /// Set the encoder preset (`-preset`), e.g. `"fast"`, `"slow"`.
    #[must_use]
    pub fn preset(mut self, preset: impl Into<String>) -> Self {
        self.args.push(("-preset".into(), preset.into()));
        self
    }

    /// Set the pixel format (`-pix_fmt`), e.g. `"yuv420p"`.
    #[must_use]
    pub fn pixel_format(mut self, fmt: impl Into<String>) -> Self {
        self.args.push(("-pix_fmt".into(), fmt.into()));
        self
    }

    /// Add a `-map` selector, e.g. `"0:v:0"` or `"[scaled]"` for a
    /// filter-graph output label.
    #[must_use]
    pub fn map(mut self, selector: impl Into<String>) -> Self {
        self.maps.push(selector.into());
        self
    }

    /// Attach a filter graph string (typically from
    /// [`FilterGraph::to_filter_complex`](crate::FilterGraph::to_filter_complex))
    /// as this output's `-filter_complex`.
    #[must_use]
    pub fn filter_complex(mut self, graph: impl Into<String>) -> Self {
        self.filter_complex = Some(graph.into());
        self
    }

    /// Validate `graph` and attach it as this output's `-filter_complex`.
    /// Prefer this over [`Output::filter_complex`], which takes a raw,
    /// unvalidated string.
    ///
    /// # Errors
    ///
    /// Any [`FilterGraphError`](crate::filter_graph::FilterGraphError) from
    /// validating the graph.
    pub fn filter_graph(
        self,
        graph: &crate::filter_graph::FilterGraph,
    ) -> Result<Self, crate::filter_graph::FilterGraphError> {
        Ok(self.filter_complex(graph.to_filter_complex()?))
    }

    /// Allow overwriting an existing file at this path. Outputs that don't
    /// opt in are protected: running fails before ffmpeg starts if the file
    /// exists (see [`Pipeline::blocked_outputs`](crate::Pipeline::blocked_outputs)).
    #[must_use]
    pub fn overwrite(mut self, overwrite: bool) -> Self {
        self.overwrite = overwrite;
        self
    }

    /// Escape hatch: pass an arbitrary flag and value for this output, for
    /// anything this builder doesn't model yet.
    #[must_use]
    pub fn raw_arg(mut self, flag: impl Into<String>, value: impl Into<String>) -> Self {
        self.raw_args.push(flag.into());
        self.raw_args.push(value.into());
        self
    }

    /// The output path as given.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether this output requested `-y` overwrite behavior.
    pub fn overwrite_requested(&self) -> bool {
        self.overwrite
    }

    /// Lower to the argument sequence for this output, including the
    /// trailing output path. Does not include `-y`/`-n`, which the
    /// [`Pipeline`](crate::Pipeline) applies once globally.
    pub fn to_args(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(graph) = &self.filter_complex {
            out.push("-filter_complex".to_string());
            out.push(graph.clone());
        }
        for m in &self.maps {
            out.push("-map".to_string());
            out.push(m.clone());
        }
        for (flag, value) in &self.args {
            out.push(flag.clone());
            out.push(value.clone());
        }
        out.extend(self.raw_args.clone());
        out.push(self.path.to_string_lossy().into_owned());
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_output_lowers_correctly() {
        let output = Output::new("out.mp4").video_codec("libx264").crf(23);
        assert_eq!(output.to_args(), vec!["-c:v", "libx264", "-crf", "23", "out.mp4"]);
    }

    #[test]
    fn maps_precede_codec_args() {
        let output = Output::new("out.mp4").map("[scaled]").video_codec("libx264");
        assert_eq!(
            output.to_args(),
            vec!["-map", "[scaled]", "-c:v", "libx264", "out.mp4"]
        );
    }

    #[test]
    fn filter_graph_is_validated_before_attaching() {
        use crate::filter_graph::{FilterGraph, FilterNode};
        let good = FilterGraph::new().node(FilterNode::new("hflip").input("0:v").output("f"));
        let out = Output::new("o.mp4").filter_graph(&good).unwrap().map("[f]");
        assert_eq!(out.to_args(), ["-filter_complex", "[0:v]hflip[f]", "-map", "[f]", "o.mp4"]);

        let bad = FilterGraph::new().node(FilterNode::new("hflip").input("missing"));
        assert!(Output::new("o.mp4").filter_graph(&bad).is_err());
    }

    #[test]
    fn filter_complex_precedes_maps() {
        let output = Output::new("out.mp4")
            .filter_complex("[0:v]scale=1280:-1[s]")
            .map("[s]");
        assert_eq!(
            output.to_args(),
            vec!["-filter_complex", "[0:v]scale=1280:-1[s]", "-map", "[s]", "out.mp4"]
        );
    }
}

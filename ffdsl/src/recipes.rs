//! Ready-made pipelines for common one-shot jobs: a thumbnail, a contact
//! sheet, an animated GIF, and extracting the audio track.
//!
//! Each function validates its parameters and returns a normal
//! [`Pipeline`], so it runs, previews, and is protected against
//! overwriting exactly like any other pipeline. Inputs are passed as
//! [`Input`] so callers can add options such as
//! [`Input::protocol_whitelist`] first.
//!
//! Dependency-free, so it can be tested on its own.

use std::path::Path;

use crate::filter_graph::{FilterGraph, FilterNode};
use crate::{Input, Output, Pipeline};

/// Why a recipe's parameters were rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecipeError(pub String);

impl std::fmt::Display for RecipeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for RecipeError {}

fn err<T>(msg: impl Into<String>) -> Result<T, RecipeError> {
    Err(RecipeError(msg.into()))
}

fn ext(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn secs(v: f64) -> String {
    format!("{v:.3}")
}

fn graph(nodes: Vec<FilterNode>) -> Result<String, RecipeError> {
    nodes
        .into_iter()
        .fold(FilterGraph::new(), FilterGraph::node)
        .to_filter_complex()
        .map_err(|e| RecipeError(format!("internal graph error: {e}")))
}

/// A single still frame.
///
/// - `at`: time in seconds.
/// - `width`: optional width in pixels; the height keeps the aspect ratio.
/// - Output must be `.png`, `.jpg`/`.jpeg` or `.webp`.
///
/// # Errors
///
/// [`RecipeError`] for a bad extension, time or width.
pub fn thumbnail(
    input: Input,
    output: impl Into<std::path::PathBuf>,
    at: f64,
    width: Option<u32>,
) -> Result<Pipeline, RecipeError> {
    let output = output.into();
    let e = ext(&output);
    if !matches!(e.as_str(), "png" | "jpg" | "jpeg" | "webp") {
        return err("thumbnail output must be .png, .jpg or .webp");
    }
    if !(at.is_finite() && at >= 0.0) {
        return err("thumbnail time must be 0 or more seconds");
    }
    let mut out = Output::new(output).raw_arg("-frames:v", "1");
    if let Some(w) = width {
        if !(16..=7680).contains(&w) {
            return err("thumbnail width must be 16-7680");
        }
        let g = graph(vec![FilterNode::new("scale")
            .input("0:v")
            .arg("w", w.to_string())
            .arg("h", "-2")
            .output("t")])?;
        out = out.filter_complex(g).map("[t]");
    } else {
        out = out.map("0:v");
    }
    if matches!(e.as_str(), "jpg" | "jpeg") {
        out = out.raw_arg("-q:v", "2");
    }
    Ok(Pipeline::new().input(input.seek(secs(at))).output(out))
}

/// A grid of frames sampled evenly across the whole video.
///
/// - `duration`: the input's duration in seconds (from a probe).
/// - `columns` × `rows`: grid size, 1-10 each.
/// - `tile_width`: width of each frame in pixels (64-1920).
/// - Output must be `.png`, `.jpg`/`.jpeg` or `.webp`.
///
/// # Errors
///
/// [`RecipeError`] for bad dimensions, duration or extension.
pub fn contact_sheet(
    input: Input,
    output: impl Into<std::path::PathBuf>,
    duration: f64,
    columns: u32,
    rows: u32,
    tile_width: u32,
) -> Result<Pipeline, RecipeError> {
    let output = output.into();
    let e = ext(&output);
    if !matches!(e.as_str(), "png" | "jpg" | "jpeg" | "webp") {
        return err("contact sheet output must be .png, .jpg or .webp");
    }
    if !(1..=10).contains(&columns) || !(1..=10).contains(&rows) {
        return err("contact sheet columns and rows must each be 1-10");
    }
    if !(64..=1920).contains(&tile_width) {
        return err("contact sheet tile_width must be 64-1920");
    }
    if !(duration.is_finite() && duration > 0.0) {
        return err("contact sheet needs the video's duration");
    }
    let count = columns * rows;
    // One frame per slot, taken from the middle of each slot.
    let fps = f64::from(count) / duration;
    let g = graph(vec![
        FilterNode::new("fps")
            .input("0:v")
            .arg("fps", format!("{fps:.6}"))
            .output("f"),
        FilterNode::new("scale")
            .input("f")
            .arg("w", tile_width.to_string())
            .arg("h", "-2")
            .output("s"),
        FilterNode::new("tile")
            .input("s")
            .arg("layout", format!("{columns}x{rows}"))
            .arg("padding", "4")
            .arg("margin", "4")
            .output("t"),
    ])?;
    let mut out = Output::new(output)
        .filter_complex(g)
        .map("[t]")
        .raw_arg("-frames:v", "1");
    if matches!(e.as_str(), "jpg" | "jpeg") {
        out = out.raw_arg("-q:v", "2");
    }
    Ok(Pipeline::new()
        .input(input.seek(secs(duration / f64::from(count) / 2.0)))
        .output(out))
}

/// An animated GIF of part of a video, with an optimised palette.
///
/// - `start`, `length`: section in seconds (length 0.1-30).
/// - `width`: 64-1280 pixels (height keeps the aspect ratio).
/// - `fps`: 1-30 frames per second.
/// - Output must be `.gif`. Loops forever.
///
/// # Errors
///
/// [`RecipeError`] for bad parameters.
pub fn gif(
    input: Input,
    output: impl Into<std::path::PathBuf>,
    start: f64,
    length: f64,
    width: u32,
    fps: u32,
) -> Result<Pipeline, RecipeError> {
    let output = output.into();
    if ext(&output) != "gif" {
        return err("GIF output must end in .gif");
    }
    if !(start.is_finite() && start >= 0.0) {
        return err("gif start must be 0 or more seconds");
    }
    if !(length.is_finite() && (0.1..=30.0).contains(&length)) {
        return err("gif length must be 0.1-30 seconds (GIFs get very large)");
    }
    if !(64..=1280).contains(&width) {
        return err("gif width must be 64-1280");
    }
    if !(1..=30).contains(&fps) {
        return err("gif fps must be 1-30");
    }
    let g = graph(vec![
        FilterNode::new("fps")
            .input("0:v")
            .arg("fps", fps.to_string())
            .output("f"),
        FilterNode::new("scale")
            .input("f")
            .arg("w", width.to_string())
            .arg("h", "-1")
            .arg("flags", "lanczos")
            .output("s"),
        FilterNode::new("split").input("s").output("a").output("b"),
        FilterNode::new("palettegen")
            .input("a")
            .arg("stats_mode", "diff")
            .output("p"),
        FilterNode::new("paletteuse")
            .input("b")
            .input("p")
            .arg("dither", "sierra2_4a")
            .output("g"),
    ])?;
    let out = Output::new(output)
        .filter_complex(g)
        .map("[g]")
        .duration(secs(length))
        .raw_arg("-loop", "0");
    Ok(Pipeline::new().input(input.seek(secs(start))).output(out))
}

/// Extract the audio track to its own file.
///
/// The codec is chosen from the output extension:
/// `.mp3` (MP3), `.m4a`/`.aac` (AAC), `.wav` (PCM), `.flac` (FLAC),
/// `.opus` (Opus) or `.ogg` (Vorbis). If `copy_if_aac` is true and the
/// output is `.m4a`, the existing AAC stream is copied without
/// re-encoding. `bitrate` (e.g. `"192k"`) applies to lossy formats.
///
/// # Errors
///
/// [`RecipeError`] for an unsupported extension.
pub fn extract_audio(
    input: Input,
    output: impl Into<std::path::PathBuf>,
    copy_if_aac: bool,
    bitrate: Option<&str>,
) -> Result<Pipeline, RecipeError> {
    let output = output.into();
    let e = ext(&output);
    let (codec, lossy) = match e.as_str() {
        "mp3" => ("libmp3lame", true),
        "m4a" | "aac" if copy_if_aac => ("copy", false),
        "m4a" | "aac" => ("aac", true),
        "wav" => ("pcm_s16le", false),
        "flac" => ("flac", false),
        "opus" => ("libopus", true),
        "ogg" => ("libvorbis", true),
        _ => return err("audio output must be .mp3, .m4a, .aac, .wav, .flac, .opus or .ogg"),
    };
    let mut out = Output::new(output).map("0:a").audio_codec(codec);
    if lossy {
        out = out.audio_bitrate(bitrate.unwrap_or("192k"));
    }
    Ok(Pipeline::new().input(input).output(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions_are_enforced() {
        assert!(thumbnail(Input::new("a.mp4"), "t.mp4", 1.0, None).is_err());
        assert!(contact_sheet(Input::new("a.mp4"), "s.gif", 10.0, 4, 4, 320).is_err());
        assert!(gif(Input::new("a.mp4"), "g.png", 0.0, 3.0, 480, 12).is_err());
        assert!(extract_audio(Input::new("a.mp4"), "a.mkv", false, None).is_err());
    }

    #[test]
    fn ranges_are_enforced() {
        assert!(gif(Input::new("a.mp4"), "g.gif", 0.0, 31.0, 480, 12).is_err());
        assert!(contact_sheet(Input::new("a.mp4"), "s.png", 10.0, 11, 1, 320).is_err());
        assert!(contact_sheet(Input::new("a.mp4"), "s.png", 0.0, 4, 4, 320).is_err());
        assert!(thumbnail(Input::new("a.mp4"), "t.png", -1.0, None).is_err());
    }

    #[test]
    fn extract_audio_copies_aac_into_m4a() {
        let p = extract_audio(Input::new("a.mp4"), "a.m4a", true, None).unwrap();
        let args = p.to_args();
        let i = args.iter().position(|a| a == "-c:a").unwrap();
        assert_eq!(args[i + 1], "copy");
        assert!(!args.contains(&"-b:a".to_string()));
    }
}

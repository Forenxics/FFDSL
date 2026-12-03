//! Effect presets: named, validated effects that compile to an ffmpeg
//! filter graph, so callers never hand-write `filter_complex` strings.
//!
//! An [`Effects`] value describes what should happen to the video and
//! audio. A [`Composition`] adds optional extra inputs: clips appended after
//! the main input, an image overlay (watermark or logo), and a separate
//! audio track. [`plan`] checks both against the inputs' probed properties
//! ([`StreamInfo`]) and returns a [`Plan`] containing:
//! - the filter graph;
//! - the `-map` selectors;
//! - the expected output duration, used for fade-outs and progress.
//!
//! Filter order is fixed and deliberate:
//! 1. append / normalise clips;
//! 2. reverse;
//! 3. speed;
//! 4. rotate;
//! 5. fit;
//! 6. colour and look;
//! 7. denoise;
//! 8. sharpen;
//! 9. vignette;
//! 10. grain;
//! 11. image overlay;
//! 12. text;
//! 13. fades.
//!
//! So text isn't blurred or sharpened, and fades cover everything.
//!
//! Every value that reaches ffmpeg goes through
//! [`FilterGraph`], which escapes it and checks labels.
//! Free text (titles) can't inject filters.
//!
//! Dependency-free apart from the crate's own `filter_graph` module, so it
//! can be tested on its own. With the `schema` feature (on by default), the
//! types also derive serde and JSON Schema, which is how `ffdsl-mcp`
//! exposes them to MCP clients.

use crate::filter_graph::{FilterGraph, FilterNode};

// ---------------------------------------------------------------- types --

/// Effects applied to the main video/audio. Every field is optional; an
/// empty `Effects` means no filtering at all.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(
    feature = "schema",
    derive(serde::Deserialize, serde::Serialize, schemars::JsonSchema)
)]
#[cfg_attr(feature = "schema", serde(default, deny_unknown_fields))]
pub struct Effects {
    /// Fit the picture into an exact frame size, e.g. 1920x1080, or 1080x1920
    /// for vertical/Reels, or 1080x1080 for square.
    pub fit: Option<Fit>,
    /// Rotate or flip the picture (applied before `fit`).
    pub rotate: Option<Rotate>,
    /// Playback speed: 0.25 to 4. Below 1 is slow motion, above 1 is faster.
    /// Audio is time-stretched with its pitch kept.
    pub speed: Option<f64>,
    /// Play backwards (video and audio). Only allowed for sources up to 60
    /// seconds long, because ffmpeg must hold the whole clip in memory.
    pub reverse: bool,
    /// Brightness, contrast, saturation and gamma.
    pub color: Option<ColorAdjust>,
    /// A colour look: black and white, or sepia.
    pub look: Option<Look>,
    /// Reduce video noise.
    pub denoise: Option<Strength>,
    /// Sharpen the picture (useful after upscaling).
    pub sharpen: Option<Strength>,
    /// Darken the corners.
    pub vignette: bool,
    /// Add film grain.
    pub grain: Option<Strength>,
    /// Text overlays (titles, captions, credits).
    pub text: Vec<TextOverlay>,
    /// Fade in from black at the start, in seconds (video and audio).
    pub fade_in: Option<f64>,
    /// Fade out to black at the end, in seconds (video and audio).
    pub fade_out: Option<f64>,
    /// Remove camera shake (vid.stab, two passes: analyse, then correct).
    /// Applied first, to the main input; can't be combined with `append`.
    /// Optional component.
    pub stabilise: Option<Strength>,
    /// Correct lens distortion for a camera and lens in the lensfun
    /// database. Optional component.
    pub lens_correction: Option<LensCorrection>,
    /// Convert HDR (PQ/HLG) video to standard dynamic range with GPU tone
    /// mapping (libplacebo, needs Vulkan). Optional component.
    pub hdr_to_sdr: bool,
    /// frei0r video plugins, applied in order after the colour and clean-up
    /// effects. Optional component.
    pub video_plugins: Vec<VideoPlugin>,
    /// Audio-only effects.
    pub audio: AudioEffects,
}

/// Audio effects.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(
    feature = "schema",
    derive(serde::Deserialize, serde::Serialize, schemars::JsonSchema)
)]
#[cfg_attr(feature = "schema", serde(default, deny_unknown_fields))]
pub struct AudioEffects {
    /// Change volume by this many decibels (-30 to +30). -6 is roughly half
    /// as loud.
    pub volume_db: Option<f64>,
    /// Normalise loudness to this target in LUFS (-30 to -5). -14 suits
    /// YouTube and most streaming platforms; -16 suits podcasts.
    pub loudness_lufs: Option<f64>,
    /// Reduce background noise (hiss, hum).
    pub denoise: bool,
    /// Bass boost or cut in dB (-20 to +20).
    pub bass_db: Option<f64>,
    /// Treble boost or cut in dB (-20 to +20).
    pub treble_db: Option<f64>,
    /// Remove all audio from the output.
    pub mute: bool,
    /// Shift the pitch by this many semitones (-12 to +12) without changing
    /// the speed (rubberband). Optional component; when it is enabled,
    /// `speed` also uses rubberband for better-sounding audio.
    pub pitch_semitones: Option<f64>,
    /// LADSPA audio plugins, applied in order after bass/treble. Optional
    /// component.
    pub plugins: Vec<AudioPlugin>,
}

/// Fit the picture into a fixed frame.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "schema",
    derive(serde::Deserialize, serde::Serialize, schemars::JsonSchema)
)]
#[cfg_attr(feature = "schema", serde(deny_unknown_fields))]
pub struct Fit {
    /// Frame width in pixels (even number, 16-7680).
    pub width: u32,
    /// Frame height in pixels (even number, 16-4320).
    pub height: u32,
    /// How to handle a different aspect ratio. Default: `bars`.
    #[cfg_attr(feature = "schema", serde(default))]
    pub mode: FitMode,
    /// Colour of the bars in `bars` mode: a name like "black" or "white",
    /// or "#RRGGBB". Default black.
    #[cfg_attr(feature = "schema", serde(default))]
    pub bar_color: Option<String>,
}

/// How [`Fit`] handles an aspect-ratio mismatch.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "schema",
    derive(serde::Deserialize, serde::Serialize, schemars::JsonSchema)
)]
#[cfg_attr(feature = "schema", serde(rename_all = "snake_case"))]
pub enum FitMode {
    /// Scale to fit inside the frame and fill the rest with solid bars.
    #[default]
    Bars,
    /// Like `bars`, but the bars show a blurred, enlarged copy of the video.
    Blur,
    /// Scale to fill the frame and crop the overflow (no bars; edges lost).
    Crop,
    /// Scale to exactly the frame size, distorting the picture if needed.
    Stretch,
}

/// Rotation or flip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    feature = "schema",
    derive(serde::Deserialize, serde::Serialize, schemars::JsonSchema)
)]
#[cfg_attr(feature = "schema", serde(rename_all = "snake_case"))]
pub enum Rotate {
    /// 90 degrees clockwise.
    Clockwise,
    /// 90 degrees counter-clockwise.
    CounterClockwise,
    /// Upside down (180 degrees).
    UpsideDown,
    /// Mirror left-right.
    FlipHorizontal,
    /// Mirror top-bottom.
    FlipVertical,
}

/// Colour adjustments. Omitted fields stay neutral.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(
    feature = "schema",
    derive(serde::Deserialize, serde::Serialize, schemars::JsonSchema)
)]
#[cfg_attr(feature = "schema", serde(default, deny_unknown_fields))]
pub struct ColorAdjust {
    /// -1 to 1 (0 = unchanged). Small values like 0.05 are already visible.
    pub brightness: Option<f64>,
    /// 0 to 2 (1 = unchanged).
    pub contrast: Option<f64>,
    /// 0 to 3 (1 = unchanged, 0 = grey).
    pub saturation: Option<f64>,
    /// 0.1 to 10 (1 = unchanged; above 1 brightens mid-tones).
    pub gamma: Option<f64>,
}

/// A colour look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    feature = "schema",
    derive(serde::Deserialize, serde::Serialize, schemars::JsonSchema)
)]
#[cfg_attr(feature = "schema", serde(rename_all = "snake_case"))]
pub enum Look {
    /// Greyscale.
    BlackAndWhite,
    /// Warm brown tone.
    Sepia,
}

/// Effect strength.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    feature = "schema",
    derive(serde::Deserialize, serde::Serialize, schemars::JsonSchema)
)]
#[cfg_attr(feature = "schema", serde(rename_all = "snake_case"))]
pub enum Strength {
    /// Subtle.
    Light,
    /// Noticeable.
    Medium,
    /// Heavy.
    Strong,
}

/// A text overlay.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(
    feature = "schema",
    derive(serde::Deserialize, serde::Serialize, schemars::JsonSchema)
)]
#[cfg_attr(feature = "schema", serde(deny_unknown_fields))]
pub struct TextOverlay {
    /// The text (up to 500 characters; one line).
    pub text: String,
    /// Where to place it. Default: `bottom`.
    #[cfg_attr(feature = "schema", serde(default))]
    pub position: Position,
    /// Font size in pixels (8-400). Default 48.
    #[cfg_attr(feature = "schema", serde(default))]
    pub size: Option<u32>,
    /// Text colour: a name like "white" or "#RRGGBB". Default white.
    #[cfg_attr(feature = "schema", serde(default))]
    pub color: Option<String>,
    /// Draw a semi-transparent dark box behind the text for legibility.
    /// Default true.
    #[cfg_attr(feature = "schema", serde(default))]
    pub background: Option<bool>,
    /// Show from this many seconds into the output. Default: from the start.
    #[cfg_attr(feature = "schema", serde(default))]
    pub start: Option<f64>,
    /// Hide after this many seconds into the output. Default: until the end.
    #[cfg_attr(feature = "schema", serde(default))]
    pub end: Option<f64>,
}

/// Placement of text or an image overlay.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "schema",
    derive(serde::Deserialize, serde::Serialize, schemars::JsonSchema)
)]
#[cfg_attr(feature = "schema", serde(rename_all = "snake_case"))]
pub enum Position {
    /// Top centre.
    Top,
    /// Centre of the frame.
    Center,
    /// Bottom centre.
    #[default]
    Bottom,
    /// Top-left corner.
    TopLeft,
    /// Top-right corner.
    TopRight,
    /// Bottom-left corner.
    BottomLeft,
    /// Bottom-right corner.
    BottomRight,
}

/// An image placed over the video (watermark, logo, bug).
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "schema",
    derive(serde::Deserialize, serde::Serialize, schemars::JsonSchema)
)]
#[cfg_attr(feature = "schema", serde(deny_unknown_fields))]
pub struct ImageOverlay {
    /// Absolute path of the image (PNG with transparency works best).
    pub path: String,
    /// Where to place it. Default: `bottom_right`.
    #[cfg_attr(feature = "schema", serde(default))]
    pub position: Option<Position>,
    /// Image width as a fraction of the video width (0.02-1). Default 0.15.
    #[cfg_attr(feature = "schema", serde(default))]
    pub width_fraction: Option<f64>,
    /// Opacity from 0 (invisible) to 1 (solid). Default 1.
    #[cfg_attr(feature = "schema", serde(default))]
    pub opacity: Option<f64>,
    /// Distance from the frame edge in pixels (0-500). Default 24.
    #[cfg_attr(feature = "schema", serde(default))]
    pub margin: Option<u32>,
}

/// A separate audio file used with the video.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "schema",
    derive(serde::Deserialize, serde::Serialize, schemars::JsonSchema)
)]
#[cfg_attr(feature = "schema", serde(deny_unknown_fields))]
pub struct AudioTrack {
    /// Absolute path of the audio file (or a video file whose audio is used).
    pub path: String,
    /// `replace` the original audio, or `mix` it underneath. Default: `mix`.
    #[cfg_attr(feature = "schema", serde(default))]
    pub mode: AudioTrackMode,
    /// Volume change for this track in dB (-30 to +30). Default 0; -12 is
    /// typical for background music under speech.
    #[cfg_attr(feature = "schema", serde(default))]
    pub volume_db: Option<f64>,
}

/// How an [`AudioTrack`] combines with the original audio.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "schema",
    derive(serde::Deserialize, serde::Serialize, schemars::JsonSchema)
)]
#[cfg_attr(feature = "schema", serde(rename_all = "snake_case"))]
pub enum AudioTrackMode {
    /// Play both together.
    #[default]
    Mix,
    /// Discard the original audio.
    Replace,
}

/// Camera and lens for [`Effects::lens_correction`], named as in the
/// lensfun database (e.g. make "Canon", model "Canon EOS 5D Mark III",
/// lens "Canon EF 24-70mm f/2.8L II USM").
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(
    feature = "schema",
    derive(serde::Deserialize, serde::Serialize, schemars::JsonSchema)
)]
#[cfg_attr(feature = "schema", serde(deny_unknown_fields))]
pub struct LensCorrection {
    /// Camera maker.
    pub make: String,
    /// Camera model.
    pub model: String,
    /// Lens model. Default: the camera's fixed lens, if it has one.
    #[cfg_attr(feature = "schema", serde(default))]
    pub lens: Option<String>,
    /// Focal length in mm used for the shot (1-2000). Default 18.
    #[cfg_attr(feature = "schema", serde(default))]
    pub focal_length: Option<f64>,
    /// Aperture (f-number, 0.5-64). Default 3.5.
    #[cfg_attr(feature = "schema", serde(default))]
    pub aperture: Option<f64>,
}

/// A frei0r video plugin (see the server's component list for what is
/// installed).
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(
    feature = "schema",
    derive(serde::Deserialize, serde::Serialize, schemars::JsonSchema)
)]
#[cfg_attr(feature = "schema", serde(deny_unknown_fields))]
pub struct VideoPlugin {
    /// Plugin name, e.g. "glow", "cartoon", "vertigo".
    pub name: String,
    /// The plugin's parameters, `|`-separated in the plugin's order, e.g.
    /// "0.5" or "0.2|0.8". Default: the plugin's defaults.
    #[cfg_attr(feature = "schema", serde(default))]
    pub params: Option<String>,
}

/// A LADSPA audio plugin.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(
    feature = "schema",
    derive(serde::Deserialize, serde::Serialize, schemars::JsonSchema)
)]
#[cfg_attr(feature = "schema", serde(deny_unknown_fields))]
pub struct AudioPlugin {
    /// Library name (file name without extension), e.g. "cmt".
    pub library: String,
    /// Plugin label inside the library, e.g. "delay_5s".
    pub plugin: String,
    /// Control values, e.g. "c0=0.3|c1=0.5". Default: the plugin's defaults.
    #[cfg_attr(feature = "schema", serde(default))]
    pub controls: Option<String>,
}

/// What the optional components need from the caller. The planner refuses
/// an effect whose resource is missing, with a message saying so.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Resources {
    /// Where the stabilise analysis pass writes its transforms file (and
    /// the correction reads it). `None`: `stabilise` is unavailable.
    pub stabilise_file: Option<std::path::PathBuf>,
    /// The lensfun database folder. `None`: `lens_correction` is unavailable.
    pub lensfun_db: Option<std::path::PathBuf>,
    /// libplacebo with a working Vulkan device. `false`: `hdr_to_sdr` is
    /// unavailable.
    pub libplacebo: bool,
    /// rubberband is available (`pitch_semitones`, and better `speed`).
    pub rubberband: bool,
    /// Installed frei0r plugin names. `None`: frei0r is unavailable.
    pub frei0r_plugins: Option<Vec<String>>,
    /// Installed LADSPA library names. `None`: LADSPA is unavailable.
    pub ladspa_libraries: Option<Vec<String>>,
}

/// An extra ffmpeg run needed before the main one (stabilise analysis).
/// Input: the main input with the same seek; output: `-f null`.
#[derive(Debug, Clone, PartialEq)]
pub struct PrePass {
    /// What it does, for previews.
    pub description: String,
    /// The pass's `-filter_complex`.
    pub filter_complex: String,
    /// Its `-map`.
    pub map: String,
    /// Source seconds to analyse (the pass's `-t`), if limited.
    pub source_duration: Option<f64>,
}

/// What the planner needs to know about each input, usually from a probe.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StreamInfo {
    /// Duration in seconds, if known.
    pub duration_secs: Option<f64>,
    /// Width of the first video stream.
    pub width: Option<u32>,
    /// Height of the first video stream.
    pub height: Option<u32>,
    /// Frame rate of the first video stream.
    pub fps: Option<f64>,
    /// Whether the input has a video stream.
    pub has_video: bool,
    /// Whether the input has an audio stream.
    pub has_audio: bool,
}

/// The inputs of a composition, in ffmpeg input order:
/// `0` = main, `1..=n` = `append`, then the overlay image, then the audio
/// track.
#[derive(Debug, Clone, Default)]
pub struct Composition {
    /// The main input.
    pub main: StreamInfo,
    /// Seconds skipped at the start of the main input (its `-ss`).
    pub main_start: f64,
    /// Clips appended after the main input, in order.
    pub append: Vec<StreamInfo>,
    /// Image overlay and the probed image.
    pub overlay: Option<(ImageOverlay, StreamInfo)>,
    /// Extra audio track and the probed file.
    pub audio_track: Option<(AudioTrack, StreamInfo)>,
    /// Output duration limit (the output's `-t`), if any.
    pub max_duration: Option<f64>,
}

impl Composition {
    /// A composition with just a main input.
    pub fn single(main: StreamInfo) -> Self {
        Self {
            main,
            ..Self::default()
        }
    }

    /// Number of ffmpeg inputs the composition expects.
    pub fn input_count(&self) -> usize {
        1 + self.append.len() + usize::from(self.overlay.is_some()) + usize::from(self.audio_track.is_some())
    }
}

/// The compiled result.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    /// The `-filter_complex` value, or `None` if no filtering is needed.
    pub filter_complex: Option<String>,
    /// `-map` selectors for the output, in order. Empty means ffmpeg's
    /// default stream selection.
    pub maps: Vec<String>,
    /// Expected output duration in seconds, if it can be computed.
    pub output_duration: Option<f64>,
    /// Whether the output will contain audio.
    pub has_audio: bool,
    /// Things worth telling the user (e.g. an appended clip without audio).
    pub notes: Vec<String>,
    /// Runs needed before the main one, in order.
    pub pre_passes: Vec<PrePass>,
    /// The graph uses libplacebo: the caller must create a Vulkan device
    /// (`-init_hw_device vulkan=… -filter_hw_device …`).
    pub needs_vulkan: bool,
}

impl Plan {
    /// Attach this plan's filter graph and stream maps to `output`. Inputs
    /// must be added to the pipeline in [`Composition`] order: main,
    /// appended clips, overlay image, audio track.
    pub fn apply(&self, output: crate::Output) -> crate::Output {
        let mut output = match &self.filter_complex {
            Some(graph) => output.filter_complex(graph.clone()),
            None => output,
        };
        for m in &self.maps {
            output = output.map(m.clone());
        }
        output
    }
}

/// Why effects couldn't be planned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectsError(pub String);

impl std::fmt::Display for EffectsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for EffectsError {}

fn err<T>(msg: impl Into<String>) -> Result<T, EffectsError> {
    Err(EffectsError(msg.into()))
}

// ----------------------------------------------------------- validation --

fn check_range(field: &str, value: f64, min: f64, max: f64) -> Result<(), EffectsError> {
    if value.is_finite() && (min..=max).contains(&value) {
        Ok(())
    } else {
        err(format!("{field} must be between {min} and {max} (got {value})"))
    }
}

/// Accept colour names (letters only) and #RRGGBB; return ffmpeg's form.
fn parse_color(field: &str, value: &str) -> Result<String, EffectsError> {
    if let Some(hex) = value.strip_prefix('#') {
        if hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return Ok(format!("0x{hex}"));
        }
    } else if !value.is_empty() && value.len() <= 32 && value.chars().all(|c| c.is_ascii_alphabetic()) {
        return Ok(value.to_ascii_lowercase());
    }
    err(format!(
        "{field} {value:?} must be a colour name like \"white\" or \"#RRGGBB\""
    ))
}

/// Plugin and library names: a bare name, never a path.
fn check_name(field: &str, value: &str) -> Result<(), EffectsError> {
    let ok = (1..=64).contains(&value.len())
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '+'))
        && !value.starts_with('.');
    if ok {
        Ok(())
    } else {
        err(format!(
            "{field} {value:?} must be a plain name (letters, digits, _ - . +), not a path"
        ))
    }
}

/// Plugin parameter strings: short, from a small character set.
fn check_params(field: &str, value: &str, extra: &[char]) -> Result<(), EffectsError> {
    let ok = (1..=200).contains(&value.len())
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '|' | '-' | '+' | '_') || extra.contains(&c));
    if ok {
        Ok(())
    } else {
        err(format!("{field} {value:?} has characters that aren't allowed"))
    }
}

/// Free text for lens/camera names: 1-100 printable characters.
fn check_label(field: &str, value: &str) -> Result<(), EffectsError> {
    let n = value.chars().count();
    if (1..=100).contains(&n) && !value.chars().any(char::is_control) {
        Ok(())
    } else {
        err(format!("{field} must be 1-100 characters on one line"))
    }
}

/// A path as a filter option value: forward slashes work on every
/// platform and avoid backslash escaping.
fn filter_path(path: &std::path::Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// "a, b, c" (at most 30, then "…").
fn list_some(items: &[String]) -> String {
    let mut s = items.iter().take(30).cloned().collect::<Vec<_>>().join(", ");
    if items.len() > 30 {
        s.push_str(", …");
    }
    if s.is_empty() {
        s.push_str("none");
    }
    s
}

fn unavailable<T>(field: &str, component: &str) -> Result<T, EffectsError> {
    err(format!(
        "{field} needs the optional {component} component, which isn't enabled or installed on this server \
         (see ffmpeg_components)"
    ))
}

impl Effects {
    /// True if nothing is requested.
    pub fn is_empty(&self) -> bool {
        self == &Effects::default()
    }

    fn validate(&self) -> Result<(), EffectsError> {
        if let Some(fit) = &self.fit {
            if !(16..=7680).contains(&fit.width) || !(16..=4320).contains(&fit.height) {
                return err("fit width must be 16-7680 and height 16-4320");
            }
            if fit.width % 2 != 0 || fit.height % 2 != 0 {
                return err("fit width and height must be even numbers (required by most encoders)");
            }
            if let Some(c) = &fit.bar_color {
                parse_color("fit.bar_color", c)?;
            }
        }
        if let Some(s) = self.speed {
            check_range("speed", s, 0.25, 4.0)?;
        }
        if let Some(c) = &self.color {
            if let Some(v) = c.brightness {
                check_range("color.brightness", v, -1.0, 1.0)?;
            }
            if let Some(v) = c.contrast {
                check_range("color.contrast", v, 0.0, 2.0)?;
            }
            if let Some(v) = c.saturation {
                check_range("color.saturation", v, 0.0, 3.0)?;
            }
            if let Some(v) = c.gamma {
                check_range("color.gamma", v, 0.1, 10.0)?;
            }
        }
        if self.text.len() > 10 {
            return err("at most 10 text overlays");
        }
        for (i, t) in self.text.iter().enumerate() {
            let chars = t.text.chars().count();
            if chars == 0 || chars > 500 {
                return err(format!("text[{i}].text must be 1-500 characters"));
            }
            if t.text.chars().any(char::is_control) {
                return err(format!(
                    "text[{i}].text must be a single line without control characters"
                ));
            }
            if let Some(size) = t.size {
                if !(8..=400).contains(&size) {
                    return err(format!("text[{i}].size must be 8-400"));
                }
            }
            if let Some(c) = &t.color {
                parse_color(&format!("text[{i}].color"), c)?;
            }
            for (name, v) in [("start", t.start), ("end", t.end)] {
                if let Some(v) = v {
                    check_range(&format!("text[{i}].{name}"), v, 0.0, 86_400.0)?;
                }
            }
            if let (Some(s), Some(e)) = (t.start, t.end) {
                if e <= s {
                    return err(format!("text[{i}].end must be after start"));
                }
            }
        }
        for (name, v) in [("fade_in", self.fade_in), ("fade_out", self.fade_out)] {
            if let Some(v) = v {
                check_range(name, v, 0.05, 60.0)?;
            }
        }
        let a = &self.audio;
        if let Some(v) = a.volume_db {
            check_range("audio.volume_db", v, -30.0, 30.0)?;
        }
        if let Some(v) = a.loudness_lufs {
            check_range("audio.loudness_lufs", v, -30.0, -5.0)?;
        }
        for (name, v) in [("audio.bass_db", a.bass_db), ("audio.treble_db", a.treble_db)] {
            if let Some(v) = v {
                check_range(name, v, -20.0, 20.0)?;
            }
        }
        if let Some(v) = a.pitch_semitones {
            check_range("audio.pitch_semitones", v, -12.0, 12.0)?;
        }
        if let Some(l) = &self.lens_correction {
            check_label("lens_correction.make", &l.make)?;
            check_label("lens_correction.model", &l.model)?;
            if let Some(lens) = &l.lens {
                check_label("lens_correction.lens", lens)?;
            }
            if let Some(v) = l.focal_length {
                check_range("lens_correction.focal_length", v, 1.0, 2000.0)?;
            }
            if let Some(v) = l.aperture {
                check_range("lens_correction.aperture", v, 0.5, 64.0)?;
            }
        }
        if self.video_plugins.len() > 10 || a.plugins.len() > 10 {
            return err("at most 10 video_plugins and 10 audio.plugins");
        }
        for (i, p) in self.video_plugins.iter().enumerate() {
            check_name(&format!("video_plugins[{i}].name"), &p.name)?;
            if let Some(params) = &p.params {
                check_params(&format!("video_plugins[{i}].params"), params, &['/', '#'])?;
            }
        }
        for (i, p) in a.plugins.iter().enumerate() {
            check_name(&format!("audio.plugins[{i}].library"), &p.library)?;
            check_name(&format!("audio.plugins[{i}].plugin"), &p.plugin)?;
            if let Some(c) = &p.controls {
                check_params(&format!("audio.plugins[{i}].controls"), c, &['='])?;
            }
        }
        Ok(())
    }
}

// -------------------------------------------------------------- builder --

/// Helper that threads auto-generated labels through a [`FilterGraph`].
struct Builder {
    graph: FilterGraph,
    counter: usize,
    nodes: usize,
}

impl Builder {
    fn new() -> Self {
        Self {
            graph: FilterGraph::new(),
            counter: 0,
            nodes: 0,
        }
    }

    fn label(&mut self, prefix: &str) -> String {
        self.counter += 1;
        format!("{prefix}{}", self.counter)
    }

    /// Add `node` reading `inputs` and return its new output label.
    fn add(&mut self, node: FilterNode, inputs: &[&str], prefix: &str) -> String {
        let out = self.label(prefix);
        let mut node = node;
        for i in inputs {
            node = node.input(*i);
        }
        self.graph = std::mem::take(&mut self.graph).node(node.output(out.clone()));
        self.nodes += 1;
        out
    }

    /// Add a node with several outputs (split/asplit).
    fn add_multi(&mut self, node: FilterNode, input: &str, count: usize, prefix: &str) -> Vec<String> {
        let outs: Vec<String> = (0..count).map(|_| self.label(prefix)).collect();
        let mut node = node.input(input);
        for o in &outs {
            node = node.output(o.clone());
        }
        self.graph = std::mem::take(&mut self.graph).node(node);
        self.nodes += 1;
        outs
    }

    /// Apply a single-input filter to `cur`, replacing it.
    fn chain(&mut self, cur: &mut String, node: FilterNode, prefix: &str) {
        *cur = self.add(node, &[cur.as_str()], prefix);
    }
}

/// Scale the video at `cur` into the `fit` frame using its mode (bars with
/// `bar_color`, crop, stretch or blurred fill), ending with square pixels.
/// Used for the main input and for every appended clip.
fn fit_into(b: &mut Builder, cur: &mut String, fit: &Fit) -> Result<(), EffectsError> {
    let (w, h) = (fit.width.to_string(), fit.height.to_string());
    match fit.mode {
        FitMode::Bars => {
            let color = fit
                .bar_color
                .as_deref()
                .map(|c| parse_color("fit.bar_color", c))
                .transpose()?
                .unwrap_or_else(|| "black".into());
            b.chain(
                cur,
                node("scale")
                    .arg("w", &w)
                    .arg("h", &h)
                    .arg("force_original_aspect_ratio", "decrease")
                    .arg("force_divisible_by", "2"),
                "v",
            );
            b.chain(
                cur,
                node("pad")
                    .arg("w", &w)
                    .arg("h", &h)
                    .arg("x", "(ow-iw)/2")
                    .arg("y", "(oh-ih)/2")
                    .arg("color", color),
                "v",
            );
        }
        FitMode::Crop => {
            b.chain(
                cur,
                node("scale")
                    .arg("w", &w)
                    .arg("h", &h)
                    .arg("force_original_aspect_ratio", "increase"),
                "v",
            );
            b.chain(cur, node("crop").arg("w", &w).arg("h", &h), "v");
        }
        FitMode::Stretch => {
            b.chain(cur, node("scale").arg("w", &w).arg("h", &h), "v");
        }
        FitMode::Blur => {
            let parts = b.add_multi(node("split").arg("outputs", "2"), cur, 2, "v");
            let mut bg = parts[0].clone();
            let mut fg = parts[1].clone();
            b.chain(
                &mut bg,
                node("scale")
                    .arg("w", &w)
                    .arg("h", &h)
                    .arg("force_original_aspect_ratio", "increase"),
                "v",
            );
            b.chain(&mut bg, node("crop").arg("w", &w).arg("h", &h), "v");
            b.chain(&mut bg, node("gblur").arg("sigma", "30"), "v");
            b.chain(
                &mut fg,
                node("scale")
                    .arg("w", &w)
                    .arg("h", &h)
                    .arg("force_original_aspect_ratio", "decrease")
                    .arg("force_divisible_by", "2"),
                "v",
            );
            *cur = b.add(
                node("overlay")
                    .arg("x", "(main_w-overlay_w)/2")
                    .arg("y", "(main_h-overlay_h)/2"),
                &[bg.as_str(), fg.as_str()],
                "v",
            );
        }
    }
    b.chain(cur, node("setsar").arg("sar", "1"), "v");
    Ok(())
}

fn node(name: &str) -> FilterNode {
    FilterNode::new(name)
}

fn num(v: f64) -> String {
    // Short, plain decimal (no exponent) that ffmpeg parses.
    let s = format!("{v:.6}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-" {
        "0".into()
    } else {
        s.to_string()
    }
}

/// `(x, y)` expressions placing an item of size (`iw`/`ih` names given) at
/// `pos` with margin `m`.
fn place(pos: Position, w: &str, h: &str, m: u32) -> (String, String) {
    let cx = format!("(main_w-{w})/2");
    let cy = format!("(main_h-{h})/2");
    let l = m.to_string();
    let r = format!("main_w-{w}-{m}");
    let t = m.to_string();
    let b = format!("main_h-{h}-{m}");
    match pos {
        Position::Top => (cx, t),
        Position::Center => (cx, cy),
        Position::Bottom => (cx, b),
        Position::TopLeft => (l, t),
        Position::TopRight => (r, t),
        Position::BottomLeft => (l, b),
        Position::BottomRight => (r, b),
    }
}

/// The font `drawtext` uses. Windows ffmpeg builds often lack fontconfig,
/// so a system font file is named explicitly there.
fn font_arg() -> (&'static str, &'static str) {
    if cfg!(windows) {
        ("fontfile", "C:/Windows/Fonts/arial.ttf")
    } else {
        ("font", "Sans")
    }
}

fn atempo_chain(b: &mut Builder, cur: &mut String, speed: f64) {
    // atempo accepts 0.5-2.0 per instance on older ffmpeg; chain as needed.
    let mut rest = speed;
    while rest > 2.0 {
        b.chain(cur, node("atempo").arg("tempo", "2"), "a");
        rest /= 2.0;
    }
    while rest < 0.5 {
        b.chain(cur, node("atempo").arg("tempo", "0.5"), "a");
        rest /= 0.5;
    }
    if (rest - 1.0).abs() > 1e-9 {
        b.chain(cur, node("atempo").arg("tempo", num(rest)), "a");
    }
}

/// Compile `effects` for `comp`.
///
/// # Errors
///
/// [`EffectsError`] with a message naming the offending field when a value
/// is out of range, or when an effect needs information the inputs don't
/// have (e.g. `fade_out` with an unknown duration).
pub fn plan(effects: &Effects, comp: &Composition) -> Result<Plan, EffectsError> {
    plan_with(effects, comp, &Resources::default())
}

/// [`plan`] with the optional components in `res` available.
///
/// # Errors
///
/// As [`plan`], and when an effect needs a component that `res` doesn't
/// provide (or names a plugin that isn't installed).
#[allow(clippy::too_many_lines)]
pub fn plan_with(effects: &Effects, comp: &Composition, res: &Resources) -> Result<Plan, EffectsError> {
    effects.validate()?;
    // Optional components: refuse early, before any graph is built.
    if effects.stabilise.is_some() {
        if res.stabilise_file.is_none() {
            return unavailable("stabilise", "stabilise (vid.stab)");
        }
        if !comp.append.is_empty() {
            return err("stabilise can't be combined with append yet; stabilise the clip first, then join");
        }
        if !comp.main.has_video {
            return err("stabilise needs a video stream");
        }
    }
    if effects.lens_correction.is_some() && res.lensfun_db.is_none() {
        return unavailable("lens_correction", "lens correction (lensfun)");
    }
    if effects.hdr_to_sdr && !res.libplacebo {
        return unavailable("hdr_to_sdr", "libplacebo (with a working Vulkan GPU)");
    }
    if effects.audio.pitch_semitones.is_some() && !res.rubberband {
        return unavailable("audio.pitch_semitones", "rubberband");
    }
    if !effects.video_plugins.is_empty() {
        let Some(installed) = &res.frei0r_plugins else {
            return unavailable("video_plugins", "frei0r");
        };
        for (i, p) in effects.video_plugins.iter().enumerate() {
            if !installed.iter().any(|n| n == &p.name) {
                return err(format!(
                    "video_plugins[{i}].name {:?} is not an installed frei0r plugin (installed: {})",
                    p.name,
                    list_some(installed)
                ));
            }
        }
    }
    if !effects.audio.plugins.is_empty() {
        let Some(installed) = &res.ladspa_libraries else {
            return unavailable("audio.plugins", "LADSPA");
        };
        for (i, p) in effects.audio.plugins.iter().enumerate() {
            if !installed.iter().any(|n| n == &p.library) {
                return err(format!(
                    "audio.plugins[{i}].library {:?} is not an installed LADSPA library (installed: {})",
                    p.library,
                    list_some(installed)
                ));
            }
        }
    }
    if !comp.main.has_video && !effects.is_empty() && effects.fit.is_some() {
        return err("the main input has no video stream to fit");
    }
    if let Some((ov, _)) = &comp.overlay {
        if let Some(v) = ov.width_fraction {
            check_range("overlay.width_fraction", v, 0.02, 1.0)?;
        }
        if let Some(v) = ov.opacity {
            check_range("overlay.opacity", v, 0.0, 1.0)?;
        }
        if ov.margin.is_some_and(|m| m > 500) {
            return err("overlay.margin must be 0-500");
        }
    }
    if let Some((track, info)) = &comp.audio_track {
        if !info.has_audio {
            return err("audio_track file has no audio stream");
        }
        if let Some(v) = track.volume_db {
            check_range("audio_track.volume_db", v, -30.0, 30.0)?;
        }
    }

    let speed = effects.speed.unwrap_or(1.0);
    let append_count = comp.append.len();
    let overlay_index = 1 + append_count;
    let track_index = overlay_index + usize::from(comp.overlay.is_some());

    // ---- durations -------------------------------------------------------
    let main_len = comp.main.duration_secs.map(|d| (d - comp.main_start).max(0.0));
    let source_len = std::iter::once(main_len)
        .chain(comp.append.iter().map(|a| a.duration_secs))
        .try_fold(0.0, |acc, d| d.map(|d| acc + d));
    let mut output_duration = source_len.map(|d| d / speed);
    if let Some(max) = comp.max_duration {
        output_duration = Some(output_duration.map_or(max, |d| d.min(max)));
    }
    if effects.reverse {
        match source_len {
            Some(len) if len <= 60.0 => {}
            Some(len) => {
                return err(format!(
                    "reverse needs the whole clip in memory; allowed up to 60 s, this is {len:.0} s. Trim it first."
                ))
            }
            None => return err("reverse needs a known source duration"),
        }
    }
    if effects.fade_out.is_some() && output_duration.is_none() {
        return err("fade_out needs a known duration (the input's duration couldn't be determined)");
    }
    if let (Some(d), Some(fo)) = (output_duration, effects.fade_out) {
        if fo >= d {
            return err(format!("fade_out ({fo} s) must be shorter than the output ({d:.1} s)"));
        }
    }

    // Anything to do at all?
    let wants_video = effects.fit.is_some()
        || effects.rotate.is_some()
        || (speed - 1.0).abs() > 1e-9
        || effects.reverse
        || effects.color.is_some()
        || effects.look.is_some()
        || effects.denoise.is_some()
        || effects.sharpen.is_some()
        || effects.vignette
        || effects.grain.is_some()
        || !effects.text.is_empty()
        || effects.fade_in.is_some()
        || effects.fade_out.is_some()
        || comp.overlay.is_some()
        || append_count > 0
        || effects.stabilise.is_some()
        || effects.lens_correction.is_some()
        || effects.hdr_to_sdr
        || !effects.video_plugins.is_empty();
    let a = &effects.audio;
    let wants_audio_fx = (speed - 1.0).abs() > 1e-9
        || effects.reverse
        || a.volume_db.is_some()
        || a.loudness_lufs.is_some()
        || a.denoise
        || a.bass_db.is_some()
        || a.treble_db.is_some()
        || effects.fade_in.is_some()
        || effects.fade_out.is_some()
        || comp.audio_track.is_some()
        || append_count > 0
        || a.pitch_semitones.is_some()
        || !a.plugins.is_empty();

    if !wants_video && !wants_audio_fx && !a.mute {
        return Ok(Plan {
            filter_complex: None,
            maps: Vec::new(),
            output_duration,
            has_audio: comp.main.has_audio,
            notes: Vec::new(),
            pre_passes: Vec::new(),
            needs_vulkan: false,
        });
    }

    let mut b = Builder::new();
    let mut notes = Vec::new();

    // ---- sources (append/normalise) -------------------------------------
    let all_have_audio = comp.main.has_audio && comp.append.iter().all(|x| x.has_audio);
    let (mut v, mut aud): (Option<String>, Option<String>);
    let mut fit_done = false;
    // Output frame size where known (needed to size an image overlay).
    let mut frame: Option<(u32, u32)>;
    if append_count > 0 {
        if !comp.main.has_video || comp.append.iter().any(|x| !x.has_video) {
            return err("every appended clip needs a video stream");
        }
        // Common frame: the fit size, or the main input's size.
        let (w, h) = match &effects.fit {
            Some(f) => (f.width, f.height),
            None => match (comp.main.width, comp.main.height) {
                (Some(w), Some(h)) => (w - w % 2, h - h % 2),
                _ => return err("can't append clips: the main input's resolution is unknown"),
            },
        };
        frame = Some((w, h));
        let fps = comp.main.fps.filter(|f| f.is_finite() && *f > 0.0).unwrap_or(30.0);
        let mut concat_inputs = Vec::new();
        // Every clip gets the requested fit (mode and bar colour included),
        // or bars at the main input's size when no fit was asked for.
        let common = effects.fit.clone().unwrap_or(Fit {
            width: w,
            height: h,
            mode: FitMode::Bars,
            bar_color: None,
        });
        for i in 0..=append_count {
            let mut cur = format!("{i}:v");
            fit_into(&mut b, &mut cur, &common)?;
            b.chain(&mut cur, node("fps").arg("fps", num(fps)), "v");
            concat_inputs.push(cur);
            if all_have_audio {
                let src = format!("{i}:a");
                let mut ac = b.add(node("aresample").arg("osr", "48000"), &[src.as_str()], "a");
                b.chain(
                    &mut ac,
                    node("aformat")
                        .arg("sample_fmts", "fltp")
                        .arg("channel_layouts", "stereo"),
                    "a",
                );
                concat_inputs.push(ac);
            }
        }
        let refs: Vec<&str> = concat_inputs.iter().map(String::as_str).collect();
        let n = (append_count + 1).to_string();
        let concat = node("concat")
            .arg("n", n)
            .arg("v", "1")
            .arg("a", if all_have_audio { "1" } else { "0" });
        if all_have_audio {
            let vout = b.label("v");
            let aout = b.label("a");
            let mut cn = concat;
            for r in &refs {
                cn = cn.input(*r);
            }
            b.graph = std::mem::take(&mut b.graph).node(cn.output(vout.clone()).output(aout.clone()));
            b.nodes += 1;
            v = Some(vout);
            aud = Some(aout);
        } else {
            v = Some(b.add(concat, &refs, "v"));
            aud = None;
            if comp.main.has_audio || comp.append.iter().any(|x| x.has_audio) {
                notes.push("Not every clip has audio, so the joined output has no original audio.".into());
            }
        }
        fit_done = effects.fit.is_some();
    } else {
        v = comp.main.has_video.then(|| "0:v".to_string());
        aud = comp.main.has_audio.then(|| "0:a".to_string());
        frame = comp.main.width.zip(comp.main.height);
    }

    // ---- video chain -------------------------------------------------------

    let mut pre_passes = Vec::new();
    if let Some(mut cur) = v.take() {
        // Stabilise first, on the original frames (the analysis pass sees
        // the same input with the same seek).
        if let (Some(s), Some(file)) = (effects.stabilise, &res.stabilise_file) {
            let (shakiness, smoothing) = match s {
                Strength::Light => ("4", "10"),
                Strength::Medium => ("6", "20"),
                Strength::Strong => ("9", "40"),
            };
            let path = filter_path(file);
            let detect = FilterGraph::new()
                .node(
                    node("vidstabdetect")
                        .input("0:v")
                        .arg("result", &path)
                        .arg("shakiness", shakiness)
                        .arg("accuracy", "15")
                        .output("d"),
                )
                .to_filter_complex()
                .map_err(|e| EffectsError(format!("internal graph error: {e}")))?;
            pre_passes.push(PrePass {
                description: "stabilise: analyse camera motion".into(),
                filter_complex: detect,
                map: "[d]".into(),
                source_duration: comp.max_duration.map(|d| d * speed),
            });
            b.chain(
                &mut cur,
                node("vidstabtransform")
                    .arg("input", &path)
                    .arg("smoothing", smoothing)
                    .arg("optzoom", "1")
                    .arg("interpol", "bicubic"),
                "v",
            );
            // vid.stab's own recommendation: a light sharpen after correcting.
            b.chain(
                &mut cur,
                node("unsharp")
                    .arg("luma_msize_x", "5")
                    .arg("luma_msize_y", "5")
                    .arg("luma_amount", "0.8"),
                "v",
            );
        }
        if let (Some(l), Some(db)) = (&effects.lens_correction, &res.lensfun_db) {
            let mut n = node("lensfun")
                .arg("make", &l.make)
                .arg("model", &l.model)
                .arg("db_path", filter_path(db))
                .arg("interpolation", "lanczos");
            if let Some(lens) = &l.lens {
                n = n.arg("lens_model", lens);
            }
            if let Some(f) = l.focal_length {
                n = n.arg("focal_length", num(f));
            }
            if let Some(a) = l.aperture {
                n = n.arg("aperture", num(a));
            }
            b.chain(&mut cur, n, "v");
        }
        if effects.hdr_to_sdr {
            b.chain(
                &mut cur,
                node("libplacebo")
                    .arg("tonemapping", "auto")
                    .arg("colorspace", "bt709")
                    .arg("color_primaries", "bt709")
                    .arg("color_trc", "bt709")
                    .arg("range", "tv")
                    .arg("format", "yuv420p"),
                "v",
            );
        }
        if effects.reverse {
            b.chain(&mut cur, node("reverse"), "v");
        }
        if (speed - 1.0).abs() > 1e-9 {
            b.chain(&mut cur, node("setpts").arg("expr", format!("PTS/{}", num(speed))), "v");
        }
        if let Some(r) = effects.rotate {
            match r {
                Rotate::Clockwise => b.chain(&mut cur, node("transpose").arg("dir", "clock"), "v"),
                Rotate::CounterClockwise => b.chain(&mut cur, node("transpose").arg("dir", "cclock"), "v"),
                Rotate::UpsideDown => {
                    b.chain(&mut cur, node("hflip"), "v");
                    b.chain(&mut cur, node("vflip"), "v");
                }
                Rotate::FlipHorizontal => b.chain(&mut cur, node("hflip"), "v"),
                Rotate::FlipVertical => b.chain(&mut cur, node("vflip"), "v"),
            }
            if matches!(r, Rotate::Clockwise | Rotate::CounterClockwise) {
                frame = frame.map(|(w, h)| (h, w));
            }
        }
        if let (Some(fit), false) = (&effects.fit, fit_done) {
            fit_into(&mut b, &mut cur, fit)?;
            frame = Some((fit.width, fit.height));
        }
        if let Some(c) = &effects.color {
            let mut n = node("eq");
            let mut any = false;
            for (k, val) in [
                ("brightness", c.brightness),
                ("contrast", c.contrast),
                ("saturation", c.saturation),
                ("gamma", c.gamma),
            ] {
                if let Some(val) = val {
                    n = n.arg(k, num(val));
                    any = true;
                }
            }
            if any {
                b.chain(&mut cur, n, "v");
            }
        }
        match effects.look {
            Some(Look::BlackAndWhite) => b.chain(&mut cur, node("hue").arg("s", "0"), "v"),
            Some(Look::Sepia) => b.chain(
                &mut cur,
                node("colorchannelmixer")
                    .arg("rr", "0.393")
                    .arg("rg", "0.769")
                    .arg("rb", "0.189")
                    .arg("gr", "0.349")
                    .arg("gg", "0.686")
                    .arg("gb", "0.168")
                    .arg("br", "0.272")
                    .arg("bg", "0.534")
                    .arg("bb", "0.131"),
                "v",
            ),
            None => {}
        }
        if let Some(s) = effects.denoise {
            let v = match s {
                Strength::Light => "2",
                Strength::Medium => "4",
                Strength::Strong => "8",
            };
            b.chain(&mut cur, node("hqdn3d").arg("luma_spatial", v), "v");
        }
        if let Some(s) = effects.sharpen {
            let amt = match s {
                Strength::Light => "0.4",
                Strength::Medium => "0.8",
                Strength::Strong => "1.3",
            };
            b.chain(
                &mut cur,
                node("unsharp")
                    .arg("luma_msize_x", "5")
                    .arg("luma_msize_y", "5")
                    .arg("luma_amount", amt),
                "v",
            );
        }
        if effects.vignette {
            b.chain(&mut cur, node("vignette"), "v");
        }
        if let Some(s) = effects.grain {
            let v = match s {
                Strength::Light => "8",
                Strength::Medium => "16",
                Strength::Strong => "28",
            };
            b.chain(&mut cur, node("noise").arg("alls", v).arg("allf", "t"), "v");
        }
        for p in &effects.video_plugins {
            let mut n = node("frei0r").arg("filter_name", &p.name);
            if let Some(params) = &p.params {
                n = n.arg("filter_params", params);
            }
            b.chain(&mut cur, n, "v");
        }
        if let Some((ov, info)) = &comp.overlay {
            if !info.has_video {
                return err("overlay image has no picture");
            }
            let Some((fw, _)) = frame else {
                return err("can't size the overlay: the output resolution is unknown (set fit)");
            };
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let px = ((f64::from(fw) * ov.width_fraction.unwrap_or(0.15)).round() as u32).max(2);
            let src = format!("{overlay_index}:v");
            let mut img = b.add(
                node("scale").arg("w", px.to_string()).arg("h", "-1"),
                &[src.as_str()],
                "o",
            );
            b.chain(&mut img, node("format").arg("pix_fmts", "rgba"), "o");
            let opacity = ov.opacity.unwrap_or(1.0);
            if opacity < 1.0 {
                b.chain(&mut img, node("colorchannelmixer").arg("aa", num(opacity)), "o");
            }
            let (x, y) = place(
                ov.position.unwrap_or(Position::BottomRight),
                "overlay_w",
                "overlay_h",
                ov.margin.unwrap_or(24),
            );
            cur = b.add(
                node("overlay").arg("x", x).arg("y", y),
                &[cur.as_str(), img.as_str()],
                "v",
            );
        }
        for t in &effects.text {
            let (fk, fv) = font_arg();
            let size = t.size.unwrap_or(48);
            let (x, y) = place(t.position, "text_w", "text_h", (size / 2).max(16));
            // drawtext names the frame size w/h, not main_w/main_h.
            let x = x.replace("main_w", "w").replace("main_h", "h");
            let y = y.replace("main_w", "w").replace("main_h", "h");
            let color = t
                .color
                .as_deref()
                .map(|c| parse_color("text.color", c))
                .transpose()?
                .unwrap_or_else(|| "white".into());
            let mut n = node("drawtext")
                .arg(fk, fv)
                // `%` starts drawtext's own expansions; disable them so the
                // text is literal.
                .arg("expansion", "none")
                .arg("text", &t.text)
                .arg("fontsize", size.to_string())
                .arg("fontcolor", color)
                .arg("x", x)
                .arg("y", y);
            if t.background.unwrap_or(true) {
                n = n
                    .arg("box", "1")
                    .arg("boxcolor", "black@0.5")
                    .arg("boxborderw", (size / 4).max(4).to_string());
            }
            match (t.start, t.end) {
                (None, None) => {}
                (s, e) => {
                    let s = s.unwrap_or(0.0);
                    let expr = match e {
                        Some(e) => format!("between(t,{},{})", num(s), num(e)),
                        None => format!("gte(t,{})", num(s)),
                    };
                    n = n.arg("enable", expr);
                }
            }
            b.chain(&mut cur, n, "v");
        }
        if let Some(fi) = effects.fade_in {
            b.chain(
                &mut cur,
                node("fade").arg("t", "in").arg("st", "0").arg("d", num(fi)),
                "v",
            );
        }
        if let (Some(fo), Some(d)) = (effects.fade_out, output_duration) {
            b.chain(
                &mut cur,
                node("fade").arg("t", "out").arg("st", num(d - fo)).arg("d", num(fo)),
                "v",
            );
        }
        v = Some(cur);
    }

    // ---- audio chain -------------------------------------------------------
    let mut has_audio = false;
    let mut audio_out: Option<String> = None;
    if !a.mute {
        let replaced = matches!(
            comp.audio_track,
            Some((
                AudioTrack {
                    mode: AudioTrackMode::Replace,
                    ..
                },
                _
            ))
        );
        let mut cur: Option<String> = if replaced { None } else { aud.take() };
        if let Some(mut c) = cur.take() {
            if effects.reverse {
                b.chain(&mut c, node("areverse"), "a");
            }
            let pitch = a.pitch_semitones.filter(|p| p.abs() > 1e-9);
            if res.rubberband && ((speed - 1.0).abs() > 1e-9 || pitch.is_some()) {
                // One rubberband instance does both, with better quality
                // than atempo.
                let mut n = node("rubberband").arg("tempo", num(speed));
                if let Some(p) = pitch {
                    n = n.arg("pitch", num(2f64.powf(p / 12.0))).arg("formant", "preserved");
                }
                b.chain(&mut c, n.arg("pitchq", "quality"), "a");
            } else if (speed - 1.0).abs() > 1e-9 {
                atempo_chain(&mut b, &mut c, speed);
            }
            cur = Some(c);
        }
        if let Some((track, _)) = &comp.audio_track {
            let src = format!("{track_index}:a");
            let mut t = b.add(node("aresample").arg("osr", "48000"), &[src.as_str()], "a");
            if let Some(db) = track.volume_db {
                b.chain(&mut t, node("volume").arg("volume", format!("{}dB", num(db))), "a");
            }
            if let Some(d) = output_duration {
                b.chain(&mut t, node("atrim").arg("end", num(d)), "a");
            }
            cur = Some(match (track.mode, cur) {
                (AudioTrackMode::Mix, Some(orig)) => {
                    let mut o = orig;
                    b.chain(&mut o, node("aresample").arg("osr", "48000"), "a");
                    b.add(
                        node("amix")
                            .arg("inputs", "2")
                            .arg("duration", "first")
                            .arg("dropout_transition", "0")
                            .arg("normalize", "0"),
                        &[o.as_str(), t.as_str()],
                        "a",
                    )
                }
                (_, _) => t,
            });
        }
        if let Some(mut c) = cur {
            if a.denoise {
                b.chain(&mut c, node("afftdn"), "a");
            }
            if let Some(g) = a.bass_db {
                b.chain(&mut c, node("bass").arg("g", num(g)), "a");
            }
            if let Some(g) = a.treble_db {
                b.chain(&mut c, node("treble").arg("g", num(g)), "a");
            }
            for p in &a.plugins {
                let mut n = node("ladspa").arg("file", &p.library).arg("plugin", &p.plugin);
                if let Some(controls) = &p.controls {
                    n = n.arg("controls", controls);
                }
                b.chain(&mut c, n, "a");
            }
            if let Some(db) = a.volume_db {
                b.chain(&mut c, node("volume").arg("volume", format!("{}dB", num(db))), "a");
            }
            if let Some(target) = a.loudness_lufs {
                b.chain(
                    &mut c,
                    node("loudnorm")
                        .arg("I", num(target))
                        .arg("TP", "-1.5")
                        .arg("LRA", "11"),
                    "a",
                );
                // loudnorm upsamples to 192 kHz internally.
                b.chain(&mut c, node("aresample").arg("osr", "48000"), "a");
            }
            if let Some(fi) = effects.fade_in {
                b.chain(
                    &mut c,
                    node("afade").arg("t", "in").arg("st", "0").arg("d", num(fi)),
                    "a",
                );
            }
            if let (Some(fo), Some(d)) = (effects.fade_out, output_duration) {
                b.chain(
                    &mut c,
                    node("afade").arg("t", "out").arg("st", num(d - fo)).arg("d", num(fo)),
                    "a",
                );
            }
            has_audio = true;
            audio_out = Some(c);
        }
    }

    // ---- maps --------------------------------------------------------------
    let mut maps = Vec::new();
    for label in [v, audio_out].into_iter().flatten() {
        if label.contains(':') {
            // An untouched input stream (e.g. audio with no effects).
            maps.push(label);
        } else {
            maps.push(format!("[{label}]"));
        }
    }

    let filter_complex = if b.nodes == 0 {
        None
    } else {
        Some(
            b.graph
                .to_filter_complex()
                .map_err(|e| EffectsError(format!("internal graph error: {e}")))?,
        )
    };
    Ok(Plan {
        filter_complex,
        maps,
        output_duration,
        has_audio,
        notes,
        pre_passes,
        needs_vulkan: effects.hdr_to_sdr,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn video(w: u32, h: u32, secs: f64, audio: bool) -> StreamInfo {
        StreamInfo {
            duration_secs: Some(secs),
            width: Some(w),
            height: Some(h),
            fps: Some(24.0),
            has_video: true,
            has_audio: audio,
        }
    }

    fn fit(w: u32, h: u32, mode: FitMode) -> Option<Fit> {
        Some(Fit {
            width: w,
            height: h,
            mode,
            bar_color: None,
        })
    }

    #[test]
    fn empty_effects_mean_no_graph() {
        let p = plan(&Effects::default(), &Composition::single(video(1344, 768, 120.0, true))).unwrap();
        assert_eq!(p.filter_complex, None);
        assert!(p.maps.is_empty());
        assert_eq!(p.output_duration, Some(120.0));
    }

    #[test]
    fn fit_bars_video_only_maps_audio_directly() {
        let e = Effects {
            fit: fit(1920, 1080, FitMode::Bars),
            ..Effects::default()
        };
        let p = plan(&e, &Composition::single(video(1344, 768, 120.0, true))).unwrap();
        let fc = p.filter_complex.unwrap();
        assert!(
            fc.starts_with("[0:v]scale=w=1920:h=1080:force_original_aspect_ratio=decrease"),
            "{fc}"
        );
        assert!(fc.contains("pad=w=1920:h=1080"), "{fc}");
        assert_eq!(p.maps.len(), 2);
        assert_eq!(p.maps[1], "0:a");
    }

    #[test]
    fn fades_use_output_duration_after_speed_and_trim() {
        let e = Effects {
            speed: Some(2.0),
            fade_out: Some(1.0),
            ..Effects::default()
        };
        let mut c = Composition::single(video(640, 360, 100.0, true));
        c.main_start = 20.0;
        let p = plan(&e, &c).unwrap();
        assert_eq!(p.output_duration, Some(40.0));
        let fc = p.filter_complex.unwrap();
        assert!(fc.contains("fade=t=out:st=39:d=1"), "{fc}");
        assert!(fc.contains("afade=t=out:st=39:d=1"), "{fc}");
        assert!(fc.contains("atempo=tempo=2"), "{fc}");
    }

    #[test]
    fn atempo_is_chained_for_extreme_speeds() {
        let e = Effects {
            speed: Some(0.25),
            ..Effects::default()
        };
        let fc = plan(&e, &Composition::single(video(640, 360, 10.0, true)))
            .unwrap()
            .filter_complex
            .unwrap();
        assert_eq!(fc.matches("atempo=tempo=0.5").count(), 2, "{fc}");
    }

    #[test]
    fn validation_messages_name_the_field() {
        let e = Effects {
            speed: Some(9.0),
            ..Effects::default()
        };
        assert!(plan(&e, &Composition::single(video(640, 360, 10.0, true)))
            .unwrap_err()
            .0
            .contains("speed"));
        let e = Effects {
            fit: fit(1921, 1080, FitMode::Bars),
            ..Effects::default()
        };
        assert!(plan(&e, &Composition::single(video(640, 360, 10.0, true)))
            .unwrap_err()
            .0
            .contains("even"));
        let e = Effects {
            reverse: true,
            ..Effects::default()
        };
        assert!(plan(&e, &Composition::single(video(640, 360, 120.0, true)))
            .unwrap_err()
            .0
            .contains("60"));
        let e = Effects {
            fade_out: Some(5.0),
            ..Effects::default()
        };
        let mut unknown = video(640, 360, 1.0, true);
        unknown.duration_secs = None;
        assert!(plan(&e, &Composition::single(unknown))
            .unwrap_err()
            .0
            .contains("duration"));
    }

    #[test]
    fn text_is_escaped_and_cannot_inject() {
        let e = Effects {
            text: vec![TextOverlay {
                text: "a:b, c; [x] it's 100%".into(),
                position: Position::Top,
                size: None,
                color: Some("#FF8800".into()),
                background: None,
                start: Some(1.0),
                end: Some(3.0),
            }],
            ..Effects::default()
        };
        let fc = plan(&e, &Composition::single(video(640, 360, 10.0, false)))
            .unwrap()
            .filter_complex
            .unwrap();
        assert!(fc.contains(r"text=\'a:b\, c\; \[x\] it\'\\\'\'s 100%\'"), "{fc}");
        assert!(fc.contains("fontcolor=0xFF8800"), "{fc}");
        assert!(fc.contains("expansion=none"), "{fc}");
        let bad = Effects {
            text: vec![TextOverlay {
                text: "line1\nline2".into(),
                position: Position::Top,
                size: None,
                color: None,
                background: None,
                start: None,
                end: None,
            }],
            ..Effects::default()
        };
        assert!(plan(&bad, &Composition::single(video(640, 360, 10.0, false))).is_err());
    }

    #[test]
    fn mute_drops_audio() {
        let e = Effects {
            audio: AudioEffects {
                mute: true,
                ..AudioEffects::default()
            },
            ..Effects::default()
        };
        let p = plan(&e, &Composition::single(video(640, 360, 10.0, true))).unwrap();
        assert!(!p.has_audio);
        assert_eq!(p.maps, ["0:v"]);
    }

    #[test]
    fn append_without_audio_everywhere_notes_it() {
        let mut c = Composition::single(video(640, 360, 5.0, true));
        c.append = vec![video(1280, 720, 5.0, false)];
        let p = plan(&Effects::default(), &c).unwrap();
        assert!(!p.has_audio);
        assert_eq!(p.output_duration, Some(10.0));
        assert_eq!(p.notes.len(), 1);
        assert!(p.filter_complex.unwrap().contains("concat=n=2:v=1:a=0"));
    }

    #[test]
    fn append_applies_the_requested_fit_mode_to_every_clip() {
        let mut c = Composition::single(video(1920, 1080, 5.0, true));
        c.append = vec![video(1280, 720, 5.0, true), video(720, 1280, 5.0, true)];

        // Blur: one blurred background per clip, not plain bars.
        let e = Effects {
            fit: fit(1080, 1920, FitMode::Blur),
            ..Effects::default()
        };
        let fc = plan(&e, &c).unwrap().filter_complex.unwrap();
        assert_eq!(fc.matches("gblur=sigma=30").count(), 3, "{fc}");
        assert_eq!(fc.matches("split=outputs=2").count(), 3, "{fc}");
        assert!(!fc.contains("pad="), "{fc}");
        for i in 0..3 {
            assert!(fc.contains(&format!("[{i}:v]split=outputs=2")), "{fc}");
        }
        // The fit is done before the join and not repeated after it.
        let after_concat = &fc[fc.find("concat=").unwrap()..];
        assert!(!after_concat.contains("gblur"), "{fc}");

        // Crop and stretch: no bars either.
        for (mode, marker) in [
            (FitMode::Crop, "crop=w=1080:h=1920"),
            (FitMode::Stretch, "scale=w=1080:h=1920["),
        ] {
            let e = Effects {
                fit: fit(1080, 1920, mode),
                ..Effects::default()
            };
            let fc = plan(&e, &c).unwrap().filter_complex.unwrap();
            assert_eq!(fc.matches(marker).count(), 3, "{fc}");
            assert!(!fc.contains("pad="), "{fc}");
        }

        // Bars keep the requested colour on every clip.
        let e = Effects {
            fit: Some(Fit {
                width: 1920,
                height: 1080,
                mode: FitMode::Bars,
                bar_color: Some("white".into()),
            }),
            ..Effects::default()
        };
        let fc = plan(&e, &c).unwrap().filter_complex.unwrap();
        assert_eq!(fc.matches(":color=white").count(), 3, "{fc}");
    }

    #[test]
    fn append_without_fit_uses_bars_at_the_main_size() {
        let mut c = Composition::single(video(1280, 720, 5.0, true));
        c.append = vec![video(640, 480, 5.0, true)];
        let p = plan(&Effects::default(), &c).unwrap();
        let fc = p.filter_complex.unwrap();
        assert_eq!(fc.matches("pad=w=1280:h=720").count(), 2, "{fc}");
        assert_eq!(p.output_duration, Some(10.0));
    }

    #[test]
    fn bad_bar_color_on_append_is_refused() {
        let mut c = Composition::single(video(1280, 720, 5.0, true));
        c.append = vec![video(640, 480, 5.0, true)];
        let e = Effects {
            fit: Some(Fit {
                width: 1280,
                height: 720,
                mode: FitMode::Bars,
                bar_color: Some("red;movie".into()),
            }),
            ..Effects::default()
        };
        assert!(plan(&e, &c).is_err());
    }

    #[test]
    fn colors_are_validated() {
        assert_eq!(parse_color("c", "#00ff00").unwrap(), "0x00ff00");
        assert_eq!(parse_color("c", "White").unwrap(), "white");
        assert!(parse_color("c", "red;movie").is_err());
        assert!(parse_color("c", "#12345").is_err());
    }

    fn with_all() -> Resources {
        Resources {
            stabilise_file: Some(std::path::PathBuf::from(r"C:\Temp\ffdsl\stab.trf")),
            lensfun_db: Some(std::path::PathBuf::from(r"C:\ffdsl\lensfun\version_1")),
            libplacebo: true,
            rubberband: true,
            frei0r_plugins: Some(vec!["glow".into(), "cartoon".into()]),
            ladspa_libraries: Some(vec!["cmt".into()]),
        }
    }

    #[test]
    fn optional_components_are_refused_without_resources() {
        let comp = Composition::single(video(1920, 1080, 10.0, true));
        let cases: Vec<(Effects, &str)> = vec![
            (
                Effects {
                    stabilise: Some(Strength::Medium),
                    ..Effects::default()
                },
                "vid.stab",
            ),
            (
                Effects {
                    lens_correction: Some(LensCorrection {
                        make: "Canon".into(),
                        model: "X".into(),
                        ..LensCorrection::default()
                    }),
                    ..Effects::default()
                },
                "lensfun",
            ),
            (
                Effects {
                    hdr_to_sdr: true,
                    ..Effects::default()
                },
                "libplacebo",
            ),
            (
                Effects {
                    video_plugins: vec![VideoPlugin {
                        name: "glow".into(),
                        params: None,
                    }],
                    ..Effects::default()
                },
                "frei0r",
            ),
            (
                Effects {
                    audio: AudioEffects {
                        pitch_semitones: Some(2.0),
                        ..AudioEffects::default()
                    },
                    ..Effects::default()
                },
                "rubberband",
            ),
            (
                Effects {
                    audio: AudioEffects {
                        plugins: vec![AudioPlugin {
                            library: "cmt".into(),
                            plugin: "amp".into(),
                            controls: None,
                        }],
                        ..AudioEffects::default()
                    },
                    ..Effects::default()
                },
                "LADSPA",
            ),
        ];
        for (fx, component) in cases {
            let e = plan(&fx, &comp).unwrap_err().0;
            assert!(e.contains(component) && e.contains("ffmpeg_components"), "{e}");
            assert!(plan_with(&fx, &comp, &with_all()).is_ok(), "{component}");
        }
    }

    #[test]
    fn stabilise_adds_an_analysis_pass_and_corrects_first() {
        let comp = Composition {
            max_duration: Some(4.0),
            ..Composition::single(video(1920, 1080, 10.0, true))
        };
        let fx = Effects {
            stabilise: Some(Strength::Strong),
            speed: Some(2.0),
            ..Effects::default()
        };
        let p = plan_with(&fx, &comp, &with_all()).unwrap();
        assert_eq!(p.pre_passes.len(), 1);
        let pass = &p.pre_passes[0];
        assert!(
            pass.filter_complex.contains("vidstabdetect") && pass.filter_complex.contains("C:/Temp/ffdsl/stab.trf")
        );
        assert_eq!(pass.source_duration, Some(8.0));
        let g = p.filter_complex.unwrap();
        assert!(g.find("vidstabtransform").unwrap() < g.find("setpts").unwrap(), "{g}");
        // Not with append.
        let comp = Composition {
            append: vec![video(1920, 1080, 2.0, true)],
            ..Composition::single(video(1920, 1080, 10.0, true))
        };
        assert!(plan_with(&fx, &comp, &with_all()).unwrap_err().0.contains("append"));
    }

    #[test]
    fn plugins_must_be_installed_plain_names() {
        let comp = Composition::single(video(640, 360, 5.0, true));
        let fx = |name: &str| Effects {
            video_plugins: vec![VideoPlugin {
                name: name.into(),
                params: Some("0.5|0.2".into()),
            }],
            ..Effects::default()
        };
        let g = plan_with(&fx("glow"), &comp, &with_all())
            .unwrap()
            .filter_complex
            .unwrap();
        assert!(g.contains("frei0r=filter_name=glow:filter_params="), "{g}");
        let e = plan_with(&fx("vertigo"), &comp, &with_all()).unwrap_err().0;
        assert!(e.contains("installed: glow, cartoon"), "{e}");
        for bad in ["../evil", "C:/x/glow", "glow;movie", ""] {
            assert!(plan_with(&fx(bad), &comp, &with_all()).is_err(), "{bad}");
        }
        let bad_params = Effects {
            video_plugins: vec![VideoPlugin {
                name: "glow".into(),
                params: Some("1:movie=x".into()),
            }],
            ..Effects::default()
        };
        assert!(plan_with(&bad_params, &comp, &with_all()).is_err());
    }

    #[test]
    fn rubberband_does_speed_and_pitch_in_one_pass() {
        let comp = Composition::single(video(640, 360, 5.0, true));
        let fx = Effects {
            speed: Some(1.5),
            audio: AudioEffects {
                pitch_semitones: Some(12.0),
                ..AudioEffects::default()
            },
            ..Effects::default()
        };
        let g = plan_with(&fx, &comp, &with_all()).unwrap().filter_complex.unwrap();
        assert!(
            g.contains("rubberband=tempo=1.5:pitch=2:formant=preserved:pitchq=quality"),
            "{g}"
        );
        assert!(!g.contains("atempo"));
        // Without rubberband, speed still works with atempo.
        let fx = Effects {
            speed: Some(1.5),
            ..Effects::default()
        };
        assert!(plan(&fx, &comp).unwrap().filter_complex.unwrap().contains("atempo"));
    }

    #[test]
    fn lens_and_hdr_use_server_paths_and_vulkan() {
        let comp = Composition::single(video(640, 360, 5.0, true));
        let fx = Effects {
            lens_correction: Some(LensCorrection {
                make: "Canon".into(),
                model: "Canon EOS 5D Mark III".into(),
                lens: Some("Canon EF 24-70mm f/2.8L II USM".into()),
                focal_length: Some(24.0),
                aperture: None,
            }),
            hdr_to_sdr: true,
            ..Effects::default()
        };
        let p = plan_with(&fx, &comp, &with_all()).unwrap();
        assert!(p.needs_vulkan);
        let g = p.filter_complex.unwrap();
        assert!(
            g.contains("C:/ffdsl/lensfun/version_1") && g.contains("libplacebo"),
            "{g}"
        );
        assert!(g.find("lensfun").unwrap() < g.find("libplacebo").unwrap());
    }
}

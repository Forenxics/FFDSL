//! What the MCP tools are allowed to touch (audit H3, M1, M7).
//!
//! The caller is an LLM, and an LLM can be steered by text it has read
//! (file names, media metadata, documents). So every path and option that
//! reaches ffmpeg is checked here first, whatever the tool description says.
//!
//! Always enforced:
//! - Paths must be absolute: relative paths would depend on whatever
//!   working directory the MCP client started the server in.
//! - No stdin/stdout (`-`), pipes (`pipe:`), option-like paths (`-x`) or
//!   control characters.
//! - Inputs and outputs must have a media file extension, so the tools can't
//!   be pointed at source code, keys, config files, or playlist files that
//!   pull in other files.
//! - Output must not be the same file as the input.
//! - Codec/preset/bitrate/... values must be short plain tokens.
//! - Local inputs are opened with `-protocol_whitelist file`.
//!
//! Configurable (environment variables, read once at startup):
//!
//! | Variable | Default | Effect |
//! |---|---|---|
//! | `FFDSL_ALLOWED_DIRS` | unset (no restriction) | Path list (`;` on Windows, `:` elsewhere). All inputs and outputs must be inside one of these directories. |
//! | `FFDSL_ALLOW_URLS` | off | Allow URL/protocol inputs (`https://…`, `rtsp://…`). Outputs are always local. |
//! | `FFDSL_ALLOW_FILTER_COMPLEX` | off | Allow the raw `filter_complex` field, limited to the filters in [`ALLOWED_FILTERS`]. |
//! | `FFDSL_RUN_TIMEOUT_SECS` | 3600 | Kill `ffmpeg_run` after this long (`0` = no limit). |
//! | `FFDSL_PROBE_TIMEOUT_SECS` | 30 | Kill `ffmpeg_probe` after this long (`0` = no limit). |
//! | `FFDSL_ENABLE_<COMPONENT>` | off | Optional components (stabilise, rubberband, libplacebo, vmaf, lensfun, whisper, frei0r, ladspa, avisynth, vapoursynth); see `components.rs`. `.avs`/`.vpy` script inputs are accepted only with `FFDSL_ENABLE_AVISYNTH`/`FFDSL_ENABLE_VAPOURSYNTH`. |
//! | `FFDSL_HW_FILTERS` | `auto` | GPU filters in `filter_complex`: `auto` allows every GPU type that passes a test run on this computer, `off` none, or a list such as `vulkan,qsv` (each still tested). See `hw.rs`. |
//!
//! Depends only on `ffdsl` and `hw.rs`, so it can be tested on its own.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ffdsl::is_local_path;

use crate::components::{self, Component, ComponentSettings};
use crate::hw::{self, HwFamily, HwSetting};

/// File extensions accepted for inputs and outputs (compared
/// case-insensitively). Deliberately excludes playlists and lists
/// (`m3u8`, `txt`, `ffconcat`, ...), which make ffmpeg read other files.
pub const MEDIA_EXTENSIONS: &[&str] = &[
    // video
    "mp4", "m4v", "mov", "mkv", "webm", "avi", "flv", "wmv", "mpg", "mpeg", "ts", "m2ts", "mts", "3gp", "ogv", "mxf",
    "vob", "y4m", // audio
    "mp3", "m4a", "aac", "wav", "flac", "ogg", "oga", "opus", "wma", "aif", "aiff", "ac3", "eac3", "mka", "amr",
    // images (single frames and `%03d` sequences)
    "png", "jpg", "jpeg", "webp", "gif", "bmp", "tif", "tiff", "avif", // subtitles (as standalone streams)
    "srt", "vtt", "ass", "ssa",
];

/// Filters accepted in a raw `filter_complex` (when enabled). An allowlist,
/// because a denylist can't keep up: some filters read or write arbitrary
/// files (`movie`, `amovie`, `metadata`, `sendcmd`, `subtitles`, `lut3d`),
/// and some load native code (`ladspa`, `lv2`, `frei0r`). Every filter here
/// only transforms the streams it is given.
pub const ALLOWED_FILTERS: &[&str] = &[
    // video geometry / timing
    "scale",
    "crop",
    "pad",
    "fps",
    "framerate",
    "setpts",
    "setsar",
    "setdar",
    "transpose",
    "hflip",
    "vflip",
    "rotate",
    "trim",
    "tpad",
    "reverse",
    "select",
    "zoompan",
    "tile",
    "thumbnail",
    "minterpolate",
    "format",
    "null",
    "copy",
    "split",
    "setparams",
    // video combining
    "overlay",
    "hstack",
    "vstack",
    "xstack",
    "concat",
    "blend",
    "xfade",
    "alphamerge",
    // video look
    "fade",
    "drawbox",
    "drawgrid",
    "drawtext",
    "boxblur",
    "gblur",
    "smartblur",
    "unsharp",
    "eq",
    "hue",
    "colorchannelmixer",
    "colorkey",
    "chromakey",
    "negate",
    "edgedetect",
    "vignette",
    "noise",
    "delogo",
    "lutyuv",
    "lutrgb",
    "geq",
    "colorspace",
    "tonemap",
    "palettegen",
    "paletteuse",
    "yadif",
    "bwdif",
    "hqdn3d",
    "nlmeans",
    "deblock",
    // ffmpeg 9.1+: per-frame lattice palette (RGB→PAL8), HDR gain map
    "latticepal",
    "gainmap",
    // audio
    "atrim",
    "asetpts",
    "aresample",
    "aformat",
    "anull",
    "acopy",
    "asplit",
    "amix",
    "amerge",
    "pan",
    "volume",
    "loudnorm",
    "dynaudnorm",
    "acompressor",
    "atempo",
    "afade",
    "acrossfade",
    "adelay",
    "apad",
    "areverse",
    "aselect",
    "highpass",
    "lowpass",
    "bandpass",
    "equalizer",
    "bass",
    "treble",
    "afftdn",
    "silenceremove",
    "channelsplit",
    "join",
    "aecho",
    "showwaves",
    "showspectrum",
];

/// Where an input comes from, after validation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputSource {
    /// A local file (the path as given, validated).
    Local(PathBuf),
    /// A URL or protocol input (only when URLs are enabled).
    Url(String),
}

/// The server's security settings.
#[derive(Debug, Clone)]
pub struct Policy {
    /// Canonicalized allowed directories. Empty means no restriction.
    pub allowed_dirs: Vec<PathBuf>,
    /// Allow URL/protocol inputs.
    pub allow_urls: bool,
    /// Allow the raw `filter_complex` field.
    pub allow_filter_complex: bool,
    /// Timeout for `ffmpeg_run`.
    pub run_timeout: Option<Duration>,
    /// Timeout for `ffmpeg_probe`.
    pub probe_timeout: Option<Duration>,
    /// Which GPU filter families `filter_complex` may use (when they pass
    /// a test run).
    pub hw: HwSetting,
    /// Optional components (`FFDSL_ENABLE_*`).
    pub components: ComponentSettings,
    /// Problems that didn't stop the server (e.g. an allowed folder that
    /// isn't there right now), for the log.
    pub warnings: Vec<String>,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            allowed_dirs: Vec::new(),
            allow_urls: false,
            allow_filter_complex: false,
            run_timeout: Some(Duration::from_secs(3600)),
            probe_timeout: Some(Duration::from_secs(30)),
            hw: HwSetting::Auto,
            components: ComponentSettings::default(),
            warnings: Vec::new(),
        }
    }
}

fn parse_bool(name: &str, value: &OsString) -> Result<bool, String> {
    match value.to_string_lossy().trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "" | "0" | "false" | "no" | "off" => Ok(false),
        other => Err(format!("{name}={other:?} is not a boolean (use 1/0, true/false)")),
    }
}

fn parse_timeout(name: &str, value: &OsString) -> Result<Option<Duration>, String> {
    let text = value.to_string_lossy();
    let secs: u64 = text
        .trim()
        .parse()
        .map_err(|_| format!("{name}={text:?} is not a whole number of seconds"))?;
    Ok((secs > 0).then(|| Duration::from_secs(secs)))
}

fn has_control_chars(s: &str) -> bool {
    s.chars().any(char::is_control)
}

fn extension_ok(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| MEDIA_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

/// The script component for `.avs`/`.vpy` inputs.
fn script_component(path: &Path) -> Option<Component> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "avs" => Some(Component::Avisynth),
        "vpy" => Some(Component::Vapoursynth),
        _ => None,
    }
}

fn extension_hint() -> String {
    format!("a media file extension such as .{}", MEDIA_EXTENSIONS[..8].join(", ."))
}

impl Policy {
    /// Read the policy from the process environment.
    ///
    /// # Errors
    ///
    /// A message naming the invalid variable.
    pub fn from_env() -> Result<Self, String> {
        Self::from_lookup(crate::settings::lookup())
    }

    /// Build the policy from any variable lookup (used by tests).
    ///
    /// # Errors
    ///
    /// A message naming the invalid variable.
    pub fn from_lookup(get: impl Fn(&str) -> Option<OsString>) -> Result<Self, String> {
        let mut policy = Self::default();

        if let Some(value) = get("FFDSL_ALLOWED_DIRS") {
            for dir in std::env::split_paths(&value).filter(|d| !d.as_os_str().is_empty()) {
                if !dir.is_absolute() {
                    return Err(format!("FFDSL_ALLOWED_DIRS: {} is not an absolute path", dir.display()));
                }
                match dir.canonicalize() {
                    Ok(canonical) if canonical.is_dir() => policy.allowed_dirs.push(canonical),
                    Ok(_) => return Err(format!("FFDSL_ALLOWED_DIRS: {} is not a directory", dir.display())),
                    // Missing now (e.g. an unplugged drive): keep it, so the
                    // list still restricts. It matches nothing until it
                    // exists again (checked on each use).
                    Err(e) => {
                        policy.warnings.push(format!(
                            "allowed folder {} is not available right now ({e}); files there are refused until it is",
                            dir.display()
                        ));
                        policy.allowed_dirs.push(dir);
                    }
                }
            }
        }
        if let Some(v) = get("FFDSL_ALLOW_URLS") {
            policy.allow_urls = parse_bool("FFDSL_ALLOW_URLS", &v)?;
        }
        if let Some(v) = get("FFDSL_ALLOW_FILTER_COMPLEX") {
            policy.allow_filter_complex = parse_bool("FFDSL_ALLOW_FILTER_COMPLEX", &v)?;
        }
        if let Some(v) = get("FFDSL_RUN_TIMEOUT_SECS") {
            policy.run_timeout = parse_timeout("FFDSL_RUN_TIMEOUT_SECS", &v)?;
        }
        if let Some(v) = get("FFDSL_PROBE_TIMEOUT_SECS") {
            policy.probe_timeout = parse_timeout("FFDSL_PROBE_TIMEOUT_SECS", &v)?;
        }
        if let Some(v) = get("FFDSL_HW_FILTERS") {
            policy.hw = HwSetting::parse(&v.to_string_lossy())?;
        }
        policy.components = ComponentSettings::from_lookup(&get)?;
        Ok(policy)
    }

    /// A human-readable summary, used in the startup log and in the
    /// instructions the server gives to clients.
    pub fn describe(&self) -> String {
        let dirs = if self.allowed_dirs.is_empty() {
            "any directory (FFDSL_ALLOWED_DIRS not set)".to_string()
        } else {
            self.allowed_dirs
                .iter()
                .map(|d| d.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        };
        let secs = |t: Option<Duration>| t.map_or("none".to_string(), |d| format!("{}s", d.as_secs()));
        format!(
            "paths: absolute, media extensions only, inside {dirs}; URL inputs: {}; filter_complex: {}; \
             hardware filters: {}; {}; run timeout: {}; probe timeout: {}",
            if self.allow_urls { "allowed" } else { "disabled" },
            if self.allow_filter_complex {
                "allowed (allowlisted filters)"
            } else {
                "disabled"
            },
            self.hw.describe(),
            self.components.describe(),
            secs(self.run_timeout),
            secs(self.probe_timeout),
        )
    }

    fn within_allowed(&self, canonical: &Path) -> bool {
        self.allowed_dirs.is_empty()
            || self.allowed_dirs.iter().any(|d| {
                // A folder that was missing at startup may exist now.
                let d = d.canonicalize().unwrap_or_else(|_| d.clone());
                canonical.starts_with(&d)
            })
    }

    fn outside_message(&self, what: &str, path: &Path) -> String {
        format!(
            "{what} {} is outside the allowed directories ({})",
            path.display(),
            self.allowed_dirs
                .iter()
                .map(|d| d.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        )
    }

    /// Checks shared by inputs and outputs.
    fn check_common(what: &str, raw: &str) -> Result<(), String> {
        if raw.trim().is_empty() {
            return Err(format!("{what} path must not be empty"));
        }
        if has_control_chars(raw) {
            return Err(format!("{what} path contains control characters"));
        }
        if raw == "-" || raw.starts_with("pipe:") {
            return Err(format!("{what} {raw:?}: stdin/stdout and pipes are not supported"));
        }
        if raw.starts_with('-') {
            return Err(format!("{what} {raw:?} must not start with '-'"));
        }
        Ok(())
    }

    /// Validate an input path or URL.
    ///
    /// # Errors
    ///
    /// A message explaining what's wrong, suitable for the model.
    pub fn check_input(&self, raw: &str) -> Result<InputSource, String> {
        Self::check_common("input", raw)?;

        if !is_local_path(raw) {
            return if self.allow_urls {
                Ok(InputSource::Url(raw.to_string()))
            } else {
                Err(format!(
                    "input {raw:?} is a URL or protocol, which is disabled (set FFDSL_ALLOW_URLS=1 to allow)"
                ))
            };
        }

        let path = Path::new(raw);
        if !path.is_absolute() {
            return Err(format!("input {raw:?} must be an absolute path"));
        }
        if let Some(c) = script_component(path) {
            self.check_script(raw, c)?;
        } else if !extension_ok(path) {
            return Err(format!("input {raw:?} must have {}", extension_hint()));
        }
        let canonical = path
            .canonicalize()
            .map_err(|e| format!("input {raw:?} cannot be opened: {e}"))?;
        if !canonical.is_file() {
            return Err(format!("input {raw:?} is not a regular file"));
        }
        if !self.within_allowed(&canonical) {
            return Err(self.outside_message("input", path));
        }
        Ok(InputSource::Local(path.to_path_buf()))
    }

    /// Validate an output path. Outputs are always local files.
    ///
    /// # Errors
    ///
    /// A message explaining what's wrong, suitable for the model.
    pub fn check_output(&self, raw: &str) -> Result<PathBuf, String> {
        self.check_output_ext(raw, None)
    }

    /// [`Policy::check_output`] for a tool with its own output types (e.g.
    /// transcripts: `.srt`, `.txt`, `.json`) instead of media extensions.
    ///
    /// # Errors
    ///
    /// A message explaining what's wrong, suitable for the model.
    pub fn check_output_ext(&self, raw: &str, extensions: Option<&[&str]>) -> Result<PathBuf, String> {
        Self::check_common("output", raw)?;
        if !is_local_path(raw) {
            return Err(format!(
                "output {raw:?} must be a local file path, not a URL or protocol"
            ));
        }
        let path = Path::new(raw);
        if !path.is_absolute() {
            return Err(format!("output {raw:?} must be an absolute path"));
        }
        match extensions {
            None if !extension_ok(path) => {
                return Err(format!("output {raw:?} must have {}", extension_hint()));
            }
            Some(list) => {
                let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
                if !ext.is_some_and(|e| list.contains(&e.as_str())) {
                    return Err(format!("output {raw:?} must end in .{}", list.join(", .")));
                }
            }
            None => {}
        }
        if path.is_dir() {
            return Err(format!("output {raw:?} is a directory"));
        }
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .ok_or_else(|| format!("output {raw:?} has no parent directory"))?;
        let canonical_parent = parent.canonicalize().map_err(|e| {
            format!(
                "output directory {} does not exist or can't be opened: {e}",
                parent.display()
            )
        })?;
        if !self.within_allowed(&canonical_parent) {
            return Err(self.outside_message("output", path));
        }
        Ok(path.to_path_buf())
    }

    /// Validate where a Markdown job report may be saved: an absolute `.md`
    /// path inside the allowed directories that doesn't exist yet (reports
    /// never replace a file).
    ///
    /// # Errors
    ///
    /// A message explaining what's wrong, suitable for the model.
    pub fn check_report_output(&self, raw: &str) -> Result<PathBuf, String> {
        Self::check_common("save_to", raw)?;
        let path = Path::new(raw);
        if !is_local_path(raw) || !path.is_absolute() {
            return Err(format!("save_to {raw:?} must be an absolute local path"));
        }
        if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("md")) {
            return Err(format!("save_to {raw:?} must end in .md"));
        }
        if path.exists() {
            return Err(format!("save_to {raw:?} already exists; pick a new file name"));
        }
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .ok_or_else(|| format!("save_to {raw:?} has no parent directory"))?;
        let canonical_parent = parent.canonicalize().map_err(|e| {
            format!(
                "save_to directory {} does not exist or can't be opened: {e}",
                parent.display()
            )
        })?;
        if !self.within_allowed(&canonical_parent) {
            return Err(self.outside_message("save_to", path));
        }
        Ok(path.to_path_buf())
    }

    /// Validate a raw `filter_complex` string.
    ///
    /// # Errors
    ///
    /// A message explaining what's wrong, suitable for the model.
    ///
    /// Returns the GPU family the graph uses, if any: the caller must then
    /// add [`hw::device_args`] so `hwupload` has a device. GPU families are
    /// only tested (by running ffmpeg) when the graph uses a GPU filter.
    /// Scripts run code, so a script input needs its component turned on
    /// and its runtime working.
    fn check_script(&self, raw: &str, c: Component) -> Result<(), String> {
        let kind = if c == Component::Avisynth {
            "an AviSynth+"
        } else {
            "a VapourSynth"
        };
        if !self.components.enabled.contains(&c) {
            return Err(format!(
                "input {raw:?} is {kind} script. Opening a script runs its code, so scripts are refused unless \
                 {}=1 is set (see ffmpeg_components)",
                c.env_var()
            ));
        }
        components::script_usable(&self.components, c)
            .map_err(|e| format!("input {raw:?} is {kind} script, but {e} (see ffmpeg_components)"))
    }

    pub fn check_filter_complex(&self, graph: &str) -> Result<Option<HwFamily>, String> {
        self.check_filter_complex_with(graph, || hw::available(&self.hw))
    }

    /// [`Policy::check_filter_complex`] with the available GPU families
    /// supplied by `available` (called at most once, and only if needed).
    pub fn check_filter_complex_with(
        &self,
        graph: &str,
        available: impl FnOnce() -> Vec<HwFamily>,
    ) -> Result<Option<HwFamily>, String> {
        if !self.allow_filter_complex {
            return Err("filter_complex is disabled on this server (set FFDSL_ALLOW_FILTER_COMPLEX=1 to allow)".into());
        }
        if has_control_chars(graph) {
            return Err("filter_complex contains control characters".into());
        }
        // drawtext is allowed, but not its options that read other files.
        let lower = graph.to_ascii_lowercase();
        if lower.contains("textfile") {
            return Err("filter_complex: drawtext's textfile option is not allowed (use text=)".into());
        }
        let names = filter_names(graph);
        if names.is_empty() {
            return Err("filter_complex contains no filters".into());
        }
        // GPU filters by family, keeping the first name of each for messages.
        let mut families: Vec<(HwFamily, String)> = Vec::new();
        let mut helper: Option<String> = None;
        for name in names {
            if ALLOWED_FILTERS.contains(&name.as_str()) {
                continue;
            }
            if let Some(why) = hw::never_reason(&name) {
                return Err(format!("filter_complex: filter {name:?} is not allowed: it {why}"));
            }
            if hw::HW_HELPERS.contains(&name.as_str()) {
                helper.get_or_insert(name);
                continue;
            }
            match hw::family_of(&name) {
                Some(f) => {
                    if !families.iter().any(|(g, _)| *g == f) {
                        families.push((f, name));
                    }
                }
                None => {
                    return Err(format!(
                        "filter_complex: filter {name:?} is not in this server's allowlist ({} filters; see ALLOWED_FILTERS in policy.rs, or ffmpeg_list_filters)",
                        ALLOWED_FILTERS.len()
                    ))
                }
            }
        }
        let family = match families.as_slice() {
            [] => {
                if let Some(h) = helper {
                    return Err(format!(
                        "filter_complex: {h} needs a hardware filter (e.g. scale_vulkan) in the same graph"
                    ));
                }
                return Ok(None);
            }
            [(f, _)] => *f,
            [(a, an), (b, bn), ..] => {
                return Err(format!(
                    "filter_complex: {an} ({}) and {bn} ({}) use different GPU APIs; use one per graph",
                    a.name(),
                    b.name()
                ))
            }
        };
        let (_, first) = &families[0];
        if self.hw == HwSetting::Off {
            return Err(format!(
                "filter_complex: {first} is a {} GPU filter, and GPU filters are turned off on this server (FFDSL_HW_FILTERS=off)",
                family.name()
            ));
        }
        if let HwSetting::Only(list) = &self.hw {
            if !list.contains(&family) {
                return Err(format!(
                    "filter_complex: {first} is a {} GPU filter, which FFDSL_HW_FILTERS doesn't enable on this server",
                    family.name()
                ));
            }
        }
        let available = available();
        if !available.contains(&family) {
            let have = if available.is_empty() {
                "none".to_string()
            } else {
                available.iter().map(|f| f.name()).collect::<Vec<_>>().join(", ")
            };
            return Err(format!(
                "filter_complex: {first} needs {} GPU support, which didn't pass the test run on this computer \
                 (usable GPU types: {have}; see ffmpeg_list_filters)",
                family.name()
            ));
        }
        Ok(Some(family))
    }
}

/// Refuse to write the output over the input.
///
/// # Errors
///
/// A message if both paths resolve to the same existing file.
pub fn check_distinct(input: &Path, output: &Path) -> Result<(), String> {
    if let (Ok(a), Ok(b)) = (input.canonicalize(), output.canonicalize()) {
        if a == b {
            return Err(format!("output {} is the same file as the input", output.display()));
        }
    }
    Ok(())
}

/// Validate a short option value (codec, preset, bitrate, frame rate, seek
/// time, duration, resolution, pixel format).
///
/// # Errors
///
/// A message naming the field.
pub fn check_token(field: &str, value: &str) -> Result<(), String> {
    let ok = !value.is_empty()
        && value.len() <= 64
        && value.chars().all(|c| c.is_ascii_alphanumeric() || "._:+/-".contains(c));
    if ok {
        Ok(())
    } else {
        Err(format!(
            "{field} {value:?} is not a valid value (1-64 chars: letters, digits and . _ : + / -)"
        ))
    }
}

/// Validate a CRF value. x264/x265 use 0-51, AV1/VP9 encoders up to 63.
///
/// # Errors
///
/// A message if out of range.
pub fn check_crf(crf: u8) -> Result<(), String> {
    if crf <= 63 {
        Ok(())
    } else {
        Err(format!(
            "crf {crf} is out of range (0-51 for x264/x265, up to 63 for AV1/VP9)"
        ))
    }
}

/// The filter names used in a filter graph string, parsed the way ffmpeg's
/// graph parser splits filters: on `,` and `;` outside `'…'` quotes, with
/// `\` escaping the next character, after skipping leading `[label]`s. An
/// instance suffix (`scale@main`) is dropped.
pub fn filter_names(graph: &str) -> Vec<String> {
    let chars: Vec<char> = graph.chars().collect();
    let mut i = 0;
    let mut names = Vec::new();

    while i < chars.len() {
        // Skip whitespace and any number of leading [label]s.
        loop {
            while i < chars.len() && chars[i].is_whitespace() {
                i += 1;
            }
            if i < chars.len() && chars[i] == '[' {
                while i < chars.len() && chars[i] != ']' {
                    i += 1;
                }
                i += 1; // past ']'
            } else {
                break;
            }
        }

        // The filter name runs until '=', '[', ',', ';' or whitespace.
        let start = i;
        while i < chars.len() && !matches!(chars[i], '=' | '[' | ',' | ';') && !chars[i].is_whitespace() {
            i += 1;
        }
        let raw_name: String = chars[start..i.min(chars.len())].iter().collect();
        let name = raw_name.split('@').next().unwrap_or_default().to_string();
        if !name.is_empty() {
            names.push(name);
        }

        // Skip arguments and trailing labels up to the next separator. This
        // must match ffmpeg's av_get_token exactly: inside '…' everything,
        // including '\', is literal until the next quote; outside, '\'
        // escapes the next character. (Treating '\' as an escape inside
        // quotes would let `text='x\',movie=…` hide a filter.)
        let mut in_quote = false;
        while i < chars.len() {
            let c = chars[i];
            i += 1;
            if in_quote {
                if c == '\'' {
                    in_quote = false;
                }
            } else if c == '\\' {
                i += 1; // the escaped character is literal
            } else if c == '\'' {
                in_quote = true;
            } else if c == ',' || c == ';' {
                break;
            }
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn vars(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let owned: Vec<(String, OsString)> = pairs.iter().map(|(k, v)| (k.to_string(), OsString::from(v))).collect();
        move |key| owned.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
    }

    /// A temp dir containing `in.mp4` (a placeholder; only existence and the
    /// extension matter to the policy).
    fn fixture(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ffdsl-policy-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("in.mp4"), b"x").unwrap();
        fs::write(dir.join("notes.txt"), b"x").unwrap();
        dir
    }

    fn s(p: &Path) -> String {
        p.to_string_lossy().into_owned()
    }

    #[test]
    fn defaults_are_restrictive_but_usable() {
        let p = Policy::from_lookup(vars(&[])).unwrap();
        assert!(p.allowed_dirs.is_empty());
        assert!(!p.allow_urls && !p.allow_filter_complex);
        assert_eq!(p.run_timeout, Some(Duration::from_secs(3600)));
        assert_eq!(p.probe_timeout, Some(Duration::from_secs(30)));
    }

    #[test]
    fn env_parsing_and_errors() {
        let dir = fixture("env");
        let p = Policy::from_lookup(vars(&[
            ("FFDSL_ALLOWED_DIRS", &s(&dir)),
            ("FFDSL_ALLOW_URLS", "TRUE"),
            ("FFDSL_RUN_TIMEOUT_SECS", "0"),
        ]))
        .unwrap();
        assert_eq!(p.allowed_dirs, vec![dir.canonicalize().unwrap()]);
        assert!(p.allow_urls);
        assert_eq!(p.run_timeout, None);

        assert!(Policy::from_lookup(vars(&[("FFDSL_ALLOW_URLS", "maybe")])).is_err());
        assert!(Policy::from_lookup(vars(&[("FFDSL_RUN_TIMEOUT_SECS", "soon")])).is_err());
        assert!(Policy::from_lookup(vars(&[("FFDSL_ALLOWED_DIRS", "relative/dir")])).is_err());
        // A missing folder (unplugged drive) doesn't stop the server: it is
        // kept, with a warning, and matches nothing until it exists.
        let missing = dir.join("does-not-exist");
        let p = Policy::from_lookup(vars(&[("FFDSL_ALLOWED_DIRS", &s(&missing))])).unwrap();
        assert_eq!(p.allowed_dirs, vec![missing.clone()]);
        assert!(p.warnings.iter().any(|w| w.contains("not available")));
        let elsewhere = dir.join("x.mp4");
        fs::write(&elsewhere, b"x").unwrap();
        assert!(p.check_input(&s(&elsewhere)).is_err(), "still restricted");
        fs::create_dir_all(&missing).unwrap();
        let inside = missing.join("y.mp4");
        fs::write(&inside, b"x").unwrap();
        assert!(p.check_input(&s(&inside)).is_ok(), "usable once it exists");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn input_checks() {
        let dir = fixture("in");
        let p = Policy::default();
        let input = dir.join("in.mp4");
        assert_eq!(p.check_input(&s(&input)).unwrap(), InputSource::Local(input.clone()));

        for bad in ["", "   ", "-", "pipe:0", "-i", "in.mp4", "a\u{7}b.mp4"] {
            assert!(p.check_input(bad).is_err(), "{bad:?} should be rejected");
        }
        assert!(p
            .check_input(&s(&dir.join("notes.txt")))
            .unwrap_err()
            .contains("extension"));
        assert!(p
            .check_input(&s(&dir.join("missing.mp4")))
            .unwrap_err()
            .contains("cannot be opened"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn urls_and_protocols_need_opt_in() {
        let off = Policy::default();
        for url in [
            "https://example.com/a.mp4",
            "concat:a.mp4|b.mp4",
            "file:/etc/passwd",
            "subfile,,start,0,end,1,,:/x",
        ] {
            assert!(off.check_input(url).unwrap_err().contains("FFDSL_ALLOW_URLS"), "{url}");
        }
        let on = Policy {
            allow_urls: true,
            ..Policy::default()
        };
        assert_eq!(
            on.check_input("https://example.com/a.mp4").unwrap(),
            InputSource::Url("https://example.com/a.mp4".into())
        );
        // Pipes stay blocked even with URLs on.
        assert!(on.check_input("pipe:0").is_err());
    }

    #[test]
    fn output_checks() {
        let dir = fixture("out");
        let p = Policy::default();
        let out = dir.join("out.mkv");
        assert_eq!(p.check_output(&s(&out)).unwrap(), out);

        assert!(p
            .check_output(&s(&dir.join("lib.rs")))
            .unwrap_err()
            .contains("extension"));
        assert!(p.check_output(&s(&dir.join("playlist.m3u8"))).is_err());
        assert!(p
            .check_output(&s(&dir.join("no-such-dir").join("o.mp4")))
            .unwrap_err()
            .contains("does not exist"));
        assert!(p.check_output("https://example.com/o.mp4").is_err());
        assert!(p.check_output("relative.mp4").is_err());
        assert!(p.check_output("-").is_err());
        // Case-insensitive extension match.
        assert!(p.check_output(&s(&dir.join("OUT.MP4"))).is_ok());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn allowed_dirs_are_enforced_including_via_dotdot() {
        let root = fixture("allowed");
        let inside = root.join("inside");
        fs::create_dir_all(&inside).unwrap();
        fs::write(inside.join("in.mp4"), b"x").unwrap();
        let p = Policy::from_lookup(vars(&[("FFDSL_ALLOWED_DIRS", &s(&inside))])).unwrap();

        assert!(p.check_input(&s(&inside.join("in.mp4"))).is_ok());
        assert!(p.check_output(&s(&inside.join("o.mp4"))).is_ok());
        // root/in.mp4 exists but is outside; so is a ".." escape.
        assert!(p.check_input(&s(&root.join("in.mp4"))).unwrap_err().contains("outside"));
        assert!(p
            .check_input(&s(&inside.join("..").join("in.mp4")))
            .unwrap_err()
            .contains("outside"));
        assert!(p
            .check_output(&s(&inside.join("..").join("o.mp4")))
            .unwrap_err()
            .contains("outside"));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn output_may_not_be_the_input() {
        let dir = fixture("same");
        let input = dir.join("in.mp4");
        assert!(check_distinct(&input, &input).is_err());
        assert!(check_distinct(&input, &dir.join(".").join("in.mp4")).is_err());
        assert!(check_distinct(&input, &dir.join("new.mp4")).is_ok());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn tokens_and_crf() {
        for ok in [
            "libx264",
            "copy",
            "4M",
            "192k",
            "30000/1001",
            "00:00:10.5",
            "yuv420p",
            "1280x720",
            "-5",
        ] {
            assert!(check_token("v", ok).is_ok(), "{ok}");
        }
        for bad in ["", "a b", "x;y", "$(rm)", "a\nb", &"x".repeat(65)] {
            assert!(check_token("v", bad).is_err(), "{bad:?}");
        }
        assert!(check_crf(23).is_ok() && check_crf(63).is_ok() && check_crf(64).is_err());
    }

    #[test]
    fn filter_complex_is_off_by_default_and_allowlisted_when_on() {
        assert!(Policy::default().check_filter_complex("[0:v]scale=1280:-1[v]").is_err());
        let on = Policy {
            allow_filter_complex: true,
            ..Policy::default()
        };
        assert!(on
            .check_filter_complex("[0:v]scale=1280:-1,hflip[v];[0:a]volume=0.5[a]")
            .is_ok());
        assert!(on.check_filter_complex("[0:v]drawtext=text='a\\, b':x=10[v]").is_ok());
        for bad in [
            "movie=/etc/passwd[m];[0:v][m]overlay",
            "[0:v]scale=1,metadata=mode=print:file=/tmp/x[v]",
            "[0:a]ladspa=file=evil[a]",
            "[0:v]drawtext=textfile=/etc/passwd[v]",
            "[0:v]scale@x=1,sendcmd=f=c.txt[v]",
            "",
        ] {
            assert!(on.check_filter_complex(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn gpu_filters_need_a_tested_family() {
        let on = |hw| Policy {
            allow_filter_complex: true,
            hw,
            ..Policy::default()
        };
        let vk = on(HwSetting::Assume(vec![HwFamily::Vulkan, HwFamily::OpenCl]));
        let graph = "[0:v]format=nv12,hwupload,scale_vulkan=w=1280:h=720,hwdownload,format=nv12[v]";
        assert_eq!(vk.check_filter_complex(graph), Ok(Some(HwFamily::Vulkan)));
        // Not available here.
        let err = vk
            .check_filter_complex("[0:v]hwupload,scale_cuda=1280:720,hwdownload[v]")
            .unwrap_err();
        assert!(err.contains("cuda") && err.contains("vulkan"), "{err}");
        // Two APIs in one graph.
        let err = vk
            .check_filter_complex("[0:v]hwupload,avgblur_opencl,hwdownload,hwupload,hflip_vulkan,hwdownload[v]")
            .unwrap_err();
        assert!(err.contains("one per graph"), "{err}");
        // Helpers alone, and code-loading filters even when OpenCL works.
        assert!(vk
            .check_filter_complex("[0:v]hwupload,hwdownload[v]")
            .unwrap_err()
            .contains("needs a hardware filter"));
        assert!(vk
            .check_filter_complex("[0:v]hwupload,program_opencl=source=k.cl:kernel=x,hwdownload[v]")
            .unwrap_err()
            .contains("kernel"));
        // Off: refused without testing anything.
        let off = on(HwSetting::Off);
        let err = off
            .check_filter_complex_with(graph, || panic!("must not test when off"))
            .unwrap_err();
        assert!(err.contains("FFDSL_HW_FILTERS=off"), "{err}");
        // Software graphs never trigger the GPU test.
        assert_eq!(
            off.check_filter_complex_with("[0:v]hflip[v]", || panic!("no GPU filter")),
            Ok(None)
        );
    }

    #[test]
    fn scripts_are_refused_unless_enabled() {
        let abs = |f: &str| {
            if cfg!(windows) {
                format!(r"C:\clips\{f}")
            } else {
                format!("/clips/{f}")
            }
        };
        let p = Policy::default();
        let err = p.check_input(&abs("edit.avs")).unwrap_err();
        assert!(
            err.contains("FFDSL_ENABLE_AVISYNTH") && err.contains("runs its code"),
            "{err}"
        );
        assert!(p
            .check_input(&abs("edit.vpy"))
            .unwrap_err()
            .contains("FFDSL_ENABLE_VAPOURSYNTH"));
        // Scripts are never outputs.
        assert!(p.check_output(&abs("x.avs")).is_err());
    }

    #[test]
    fn transcript_outputs_use_their_own_extensions() {
        let dir = std::env::temp_dir();
        let p = Policy::default();
        let srt = dir.join("t.srt").to_string_lossy().into_owned();
        assert!(p.check_output_ext(&srt, Some(&["srt", "txt", "json"])).is_ok());
        let mp4 = dir.join("t.mp4").to_string_lossy().into_owned();
        assert!(p
            .check_output_ext(&mp4, Some(&["srt", "txt", "json"]))
            .unwrap_err()
            .contains(".srt"));
        let txt = dir.join("t.txt").to_string_lossy().into_owned();
        assert!(p.check_output(&txt).is_err(), "media outputs still refuse .txt");
    }

    #[test]
    fn hw_setting_from_env() {
        let p = Policy::from_lookup(|k| (k == "FFDSL_HW_FILTERS").then(|| OsString::from("vulkan,qsv"))).unwrap();
        assert_eq!(p.hw, HwSetting::Only(vec![HwFamily::Vulkan, HwFamily::Qsv]));
        assert!(p.describe().contains("only vulkan, qsv"));
        assert!(Policy::from_lookup(|k| (k == "FFDSL_HW_FILTERS").then(|| OsString::from("gpu"))).is_err());
        assert_eq!(Policy::from_lookup(|_| None).unwrap().hw, HwSetting::Auto);
    }

    #[test]
    fn filter_name_parsing_respects_quotes_and_escapes() {
        assert_eq!(
            filter_names("[0:v]scale=1:2,hflip[a];[a][1:v]overlay"),
            ["scale", "hflip", "overlay"]
        );
        // A ',' inside quotes or escaped is not a separator.
        assert_eq!(
            filter_names("drawtext=text='a, movie':x=1,vflip"),
            ["drawtext", "vflip"]
        );
        assert_eq!(filter_names(r"drawtext=text=a\,movie,vflip"), ["drawtext", "vflip"]);
        // Our own builder's escaped output parses back to the same names.
        assert_eq!(
            filter_names(r"[0:v]metadata=value=\'x\,y\;z\'[m];[m]hflip"),
            ["metadata", "hflip"]
        );
        assert_eq!(filter_names("scale@main=1"), ["scale"]);
        // Inside quotes a backslash is literal, so this quote closes and the
        // `movie` filter must be seen.
        assert_eq!(filter_names(r"drawtext=text='x\',movie=a.mp4"), ["drawtext", "movie"]);
    }

    #[test]
    fn report_output_checks() {
        let dir = fixture("report");
        let p = Policy::default();
        assert!(p.check_report_output(&s(&dir.join("jobs.md"))).is_ok());
        assert!(p
            .check_report_output(&s(&dir.join("jobs.txt")))
            .unwrap_err()
            .contains(".md"));
        assert!(p.check_report_output("jobs.md").unwrap_err().contains("absolute"));
        fs::write(dir.join("old.md"), b"x").unwrap();
        assert!(p
            .check_report_output(&s(&dir.join("old.md")))
            .unwrap_err()
            .contains("exists"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn describe_mentions_every_setting() {
        let d = Policy::default().describe();
        for part in [
            "any directory",
            "URL inputs: disabled",
            "filter_complex: disabled",
            "3600s",
            "30s",
        ] {
            assert!(d.contains(part), "{d}");
        }
    }
}

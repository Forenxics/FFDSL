//! Optional components: extra ffmpeg capabilities that are off unless the
//! user turns them on, and that may need something installed first.
//!
//! | Component | Gives | Needs | Install |
//! |---|---|---|---|
//! | `stabilise` | `effects.stabilise` | vid.stab in ffmpeg | built in |
//! | `rubberband` | `audio.pitch_semitones`, better `speed` | rubberband in ffmpeg | built in |
//! | `libplacebo` | `effects.hdr_to_sdr` | libplacebo in ffmpeg + a Vulkan GPU that passes the GPU test | built in |
//! | `vmaf` | `ffmpeg_compare_quality` | libvmaf in ffmpeg | built in |
//! | `lensfun` | `effects.lens_correction` | lensfun in ffmpeg + its database | `ffdsl-mcp install lensfun` |
//! | `whisper` | `ffmpeg_transcribe` | whisper in ffmpeg + a model | `ffdsl-mcp install whisper [model]` |
//! | `frei0r` | `effects.video_plugins` | frei0r in ffmpeg + plugins | `ffdsl-mcp install frei0r` |
//! | `ladspa` | `audio.plugins` | LADSPA in ffmpeg + 64-bit plugin libraries | copy into the `ladspa` folder |
//! | `avisynth` | `.avs` script inputs | AviSynth+ | `ffdsl-mcp install avisynth` (winget) |
//! | `vapoursynth` | `.vpy` script inputs | VapourSynth | `ffdsl-mcp install vapoursynth` (winget) |
//!
//! Each is turned on with `FFDSL_ENABLE_<NAME>=1` and is usable only when
//! it is enabled, compiled into the installed ffmpeg, and installed.
//! Downloads come from the official sources over HTTPS and are checked
//! against SHA-256 hashes pinned below (the lensfun database is the
//! exception: it is published as a nightly snapshot without a hash, so its
//! hash is recorded at install time instead).
//!
//! Everything is kept in one folder ffdsl owns (`FFDSL_COMPONENTS_DIR`,
//! default `%LOCALAPPDATA%\ffdsl\components`): plugins are only ever
//! loaded from there, by plain name, with `FREI0R_PATH`/`LADSPA_PATH` set
//! for the ffmpeg process.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::Duration;

use ffdsl::effects::Resources;
use ffdsl::{Input, Output, Pipeline, RunOptions};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::hw::{self, HwFamily, HwSetting};

/// An optional component.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Component {
    Stabilise,
    Rubberband,
    Libplacebo,
    Vmaf,
    Lensfun,
    Whisper,
    Frei0r,
    Ladspa,
    Avisynth,
    Vapoursynth,
}

impl Component {
    /// Every component, in display order.
    pub const ALL: [Component; 10] = [
        Component::Stabilise,
        Component::Rubberband,
        Component::Libplacebo,
        Component::Vmaf,
        Component::Lensfun,
        Component::Whisper,
        Component::Frei0r,
        Component::Ladspa,
        Component::Avisynth,
        Component::Vapoursynth,
    ];

    /// Short name, as used on the command line.
    pub fn name(self) -> &'static str {
        match self {
            Component::Stabilise => "stabilise",
            Component::Rubberband => "rubberband",
            Component::Libplacebo => "libplacebo",
            Component::Vmaf => "vmaf",
            Component::Lensfun => "lensfun",
            Component::Whisper => "whisper",
            Component::Frei0r => "frei0r",
            Component::Ladspa => "ladspa",
            Component::Avisynth => "avisynth",
            Component::Vapoursynth => "vapoursynth",
        }
    }

    /// The setting that turns it on.
    pub fn env_var(self) -> &'static str {
        match self {
            Component::Stabilise => "FFDSL_ENABLE_STABILISE",
            Component::Rubberband => "FFDSL_ENABLE_RUBBERBAND",
            Component::Libplacebo => "FFDSL_ENABLE_LIBPLACEBO",
            Component::Vmaf => "FFDSL_ENABLE_VMAF",
            Component::Lensfun => "FFDSL_ENABLE_LENSFUN",
            Component::Whisper => "FFDSL_ENABLE_WHISPER",
            Component::Frei0r => "FFDSL_ENABLE_FREI0R",
            Component::Ladspa => "FFDSL_ENABLE_LADSPA",
            Component::Avisynth => "FFDSL_ENABLE_AVISYNTH",
            Component::Vapoursynth => "FFDSL_ENABLE_VAPOURSYNTH",
        }
    }

    /// What it gives.
    pub fn summary(self) -> &'static str {
        match self {
            Component::Stabilise => "effects.stabilise: remove camera shake (vid.stab, two passes)",
            Component::Rubberband => "audio.pitch_semitones, and better-sounding speed changes (rubberband)",
            Component::Libplacebo => "effects.hdr_to_sdr: GPU tone mapping of HDR video (libplacebo, Vulkan)",
            Component::Vmaf => "ffmpeg_compare_quality: VMAF, PSNR and SSIM scores (libvmaf)",
            Component::Lensfun => "effects.lens_correction: fix lens distortion (lensfun database)",
            Component::Whisper => "ffmpeg_transcribe: speech to subtitles or text (whisper.cpp models)",
            Component::Frei0r => "effects.video_plugins: about 100 frei0r video effects",
            Component::Ladspa => "audio.plugins: LADSPA audio effects",
            Component::Avisynth => ".avs AviSynth+ scripts as inputs",
            Component::Vapoursynth => ".vpy VapourSynth scripts as inputs",
        }
    }

    /// ffmpeg filters it needs.
    fn filters(self) -> &'static [&'static str] {
        match self {
            Component::Stabilise => &["vidstabdetect", "vidstabtransform"],
            Component::Rubberband => &["rubberband"],
            Component::Libplacebo => &["libplacebo"],
            Component::Vmaf => &["libvmaf"],
            Component::Lensfun => &["lensfun"],
            Component::Whisper => &["whisper"],
            Component::Frei0r => &["frei0r"],
            Component::Ladspa => &["ladspa"],
            Component::Avisynth | Component::Vapoursynth => &[],
        }
    }

    /// ffmpeg demuxer it needs.
    fn demuxer(self) -> Option<&'static str> {
        match self {
            Component::Avisynth => Some("avisynth"),
            Component::Vapoursynth => Some("vapoursynth"),
            _ => None,
        }
    }

    /// The install command, for components that need one.
    pub fn install_hint(self) -> Option<&'static str> {
        match self {
            Component::Lensfun => Some("ffdsl-mcp install lensfun"),
            Component::Whisper => Some("ffdsl-mcp install whisper [model]"),
            Component::Frei0r => Some("ffdsl-mcp install frei0r"),
            Component::Ladspa => Some("ffdsl-mcp install ladspa (shows where to put the libraries)"),
            Component::Avisynth => Some("ffdsl-mcp install avisynth"),
            Component::Vapoursynth => Some("ffdsl-mcp install vapoursynth"),
            _ => None,
        }
    }

    /// A risk the user should know about before enabling it.
    pub fn warning(self) -> Option<&'static str> {
        match self {
            Component::Avisynth | Component::Vapoursynth => Some(
                "Opening a script runs the code in it (and any plugins it loads). Only scripts inside the \
                 allowed folders are accepted, and the tools can't write scripts, but anyone who can put a \
                 script there can run code as you.",
            ),
            Component::Frei0r | Component::Ladspa => {
                Some("Plugins are native code; only plugins in ffdsl's components folder are loaded.")
            }
            _ => None,
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim().to_ascii_lowercase();
        let s = match s.as_str() {
            "stabilize" | "vidstab" => "stabilise",
            "lensfun-db" | "lens" => "lensfun",
            "whisper-model" => "whisper",
            other => other,
        }
        .to_string();
        Component::ALL.into_iter().find(|c| c.name() == s)
    }
}

// ------------------------------------------------------------ settings --

/// The components settings (environment variables, read at startup).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentSettings {
    /// Where components are installed (`None` if no data folder could be
    /// found and none was set).
    pub dir: Option<PathBuf>,
    /// Components turned on.
    pub enabled: BTreeSet<Component>,
    /// Whisper model used by `ffmpeg_transcribe` by default.
    pub whisper_model: String,
}

impl Default for ComponentSettings {
    fn default() -> Self {
        Self {
            dir: None,
            enabled: BTreeSet::new(),
            whisper_model: "base".into(),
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

/// The platform's per-user data folder for ffdsl components.
fn default_dir(get: &impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let nonempty = |k: &str| get(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = if cfg!(windows) {
        nonempty("LOCALAPPDATA").or_else(|| nonempty("USERPROFILE").map(|h| h.join("AppData").join("Local")))
    } else if cfg!(target_os = "macos") {
        nonempty("HOME").map(|h| h.join("Library").join("Application Support"))
    } else {
        nonempty("XDG_DATA_HOME").or_else(|| nonempty("HOME").map(|h| h.join(".local").join("share")))
    }?;
    Some(base.join("ffdsl").join("components"))
}

impl ComponentSettings {
    /// Read from the process environment.
    ///
    /// # Errors
    ///
    /// A message naming the invalid variable.
    pub fn from_env() -> Result<Self, String> {
        Self::from_lookup(crate::settings::lookup())
    }

    /// Read from `get` (testable form of [`ComponentSettings::from_env`]).
    ///
    /// # Errors
    ///
    /// A message naming the invalid variable.
    pub fn from_lookup(get: impl Fn(&str) -> Option<OsString>) -> Result<Self, String> {
        let dir = match get("FFDSL_COMPONENTS_DIR").filter(|v| !v.is_empty()) {
            Some(v) => {
                let p = PathBuf::from(v);
                if !p.is_absolute() {
                    return Err(format!("FFDSL_COMPONENTS_DIR: {} is not an absolute path", p.display()));
                }
                Some(p)
            }
            None => default_dir(&get),
        };
        let mut s = Self { dir, ..Self::default() };
        for c in Component::ALL {
            if let Some(v) = get(c.env_var()) {
                if parse_bool(c.env_var(), &v)? {
                    s.enabled.insert(c);
                }
            }
        }
        if let Some(v) = get("FFDSL_WHISPER_MODEL").filter(|v| !v.is_empty()) {
            let name = v.to_string_lossy().trim().to_string();
            if whisper_model(&name).is_none() {
                return Err(format!(
                    "FFDSL_WHISPER_MODEL={name:?} is not a known model (use one of: {})",
                    WHISPER_MODELS.iter().map(|m| m.name).collect::<Vec<_>>().join(", ")
                ));
            }
            s.whisper_model = name;
        }
        Ok(s)
    }

    /// For the policy summary.
    pub fn describe(&self) -> String {
        if self.enabled.is_empty() {
            "optional components: none enabled".into()
        } else {
            format!(
                "optional components enabled: {}",
                self.enabled.iter().map(|c| c.name()).collect::<Vec<_>>().join(", ")
            )
        }
    }

    fn sub(&self, name: &str) -> Option<PathBuf> {
        self.dir.as_ref().map(|d| d.join(name))
    }

    /// Scratch folder for work files (stabilise transforms, quality logs).
    pub fn tmp_dir(&self) -> PathBuf {
        let dir = self.sub("tmp").unwrap_or_else(|| std::env::temp_dir().join("ffdsl"));
        let _ = fs::create_dir_all(&dir);
        dir
    }
}

// ------------------------------------------------------- pinned sources --

/// A pinned download.
#[derive(Debug, Clone, Copy)]
pub struct Download {
    pub url: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

/// frei0r 3.7.1 (github.com/dyne/frei0r, 2026-11-12); hashes as published
/// with the release.
fn frei0r_download() -> Option<Download> {
    if cfg!(windows) {
        Some(Download {
            url: "https://github.com/dyne/frei0r/releases/download/v3.7.1/frei0r-3.7.1_win64.zip",
            size: 3_081_817,
            sha256: "6c169ecddb8f70725a3e57694f0eb8284eaa20d7b710384711039e8a10ad6d23",
        })
    } else if cfg!(target_os = "macos") {
        Some(Download {
            url: "https://github.com/dyne/frei0r/releases/download/v3.7.1/frei0r-3.7.1_osx.zip",
            size: 920_112,
            sha256: "bcbb2ba599bd2394ccc8dd3a33d59a81bba71eb83706c404c3aed453a2061edf",
        })
    } else if cfg!(target_os = "linux") {
        Some(Download {
            url: "https://github.com/dyne/frei0r/releases/download/v3.7.1/frei0r-3.7.1_linux.tar.gz",
            size: 6_891_724,
            sha256: "e3e41abbb0d7658a7790585286521640377d34a2594275def807aa011afddc66",
        })
    } else {
        None
    }
}

/// A whisper.cpp model (huggingface.co/ggerganov/whisper.cpp).
#[derive(Debug, Clone, Copy)]
pub struct WhisperModel {
    pub name: &'static str,
    pub file: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

/// Curated models with their Hugging Face LFS SHA-256s. `.en` models are
/// English-only (a little better for English); `q5_0`/`q5_1` are quantised
/// (smaller, nearly as accurate).
pub const WHISPER_MODELS: &[WhisperModel] = &[
    WhisperModel {
        name: "tiny",
        file: "ggml-tiny.bin",
        size: 77_691_713,
        sha256: "be07e048e1e599ad46341c8d2a135645097a538221678b7acdd1b1919c6e1b21",
    },
    WhisperModel {
        name: "tiny.en",
        file: "ggml-tiny.en.bin",
        size: 77_704_715,
        sha256: "921e4cf8686fdd993dcd081a5da5b6c365bfde1162e72b08d75ac75289920b1f",
    },
    WhisperModel {
        name: "base",
        file: "ggml-base.bin",
        size: 147_951_465,
        sha256: "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe",
    },
    WhisperModel {
        name: "base.en",
        file: "ggml-base.en.bin",
        size: 147_964_211,
        sha256: "a03779c86df3323075f5e796cb2ce5029f00ec8869eee3fdfb897afe36c6d002",
    },
    WhisperModel {
        name: "small",
        file: "ggml-small.bin",
        size: 487_601_967,
        sha256: "1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b",
    },
    WhisperModel {
        name: "small.en",
        file: "ggml-small.en.bin",
        size: 487_614_201,
        sha256: "c6138d6d58ecc8322097e0f987c32f1be8bb0a18532a3f88f734d1bbf9c41e5d",
    },
    WhisperModel {
        name: "medium-q5_0",
        file: "ggml-medium-q5_0.bin",
        size: 539_212_467,
        sha256: "19fea4b380c3a618ec4723c3eef2eb785ffba0d0538cf43f8f235e7b3b34220f",
    },
    WhisperModel {
        name: "medium.en-q5_0",
        file: "ggml-medium.en-q5_0.bin",
        size: 539_225_533,
        sha256: "76733e26ad8fe1c7a5bf7531a9d41917b2adc0f20f2e4f5531688a8c6cd88eb0",
    },
    WhisperModel {
        name: "large-v3-turbo-q5_0",
        file: "ggml-large-v3-turbo-q5_0.bin",
        size: 574_041_195,
        sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
    },
    WhisperModel {
        name: "large-v3-turbo",
        file: "ggml-large-v3-turbo.bin",
        size: 1_624_555_275,
        sha256: "1fc70f774d38eb169993ac391eea357ef47c88757ef72ee5943879b7e8e2bc69",
    },
];

const WHISPER_BASE_URL: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/";

/// Silero voice-activity model (huggingface.co/ggml-org/whisper-vad):
/// splits speech from silence so subtitles break at pauses.
const VAD_MODEL: WhisperModel = WhisperModel {
    name: "silero-v6.2.0",
    file: "ggml-silero-v6.2.0.bin",
    size: 885_098,
    sha256: "2aa269b785eeb53a82983a20501ddf7c1d9c48e33ab63a41391ac6c9f7fb6987",
};
const VAD_BASE_URL: &str = "https://huggingface.co/ggml-org/whisper-vad/resolve/main/";

/// The lensfun database, format version 2 (what ffmpeg's lensfun reads).
const LENSFUN_DB_URL: &str = "https://lensfun.github.io/db/version_2.tar.bz2";

pub fn whisper_model(name: &str) -> Option<&'static WhisperModel> {
    WHISPER_MODELS.iter().find(|m| m.name == name)
}

// ------------------------------------------------------- installed data --

fn plugin_ext(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "dll" | "so" | "dylib"))
}

/// Plugin file stems in `dir`, sorted.
fn plugin_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && plugin_ext(p))
        .filter_map(|p| p.file_stem().and_then(|s| s.to_str()).map(str::to_string))
        .filter(|n| {
            n.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '+'))
        })
        .collect();
    names.sort();
    names.dedup();
    names
}

/// The folder holding frei0r's filter plugins (recorded at install).
pub fn frei0r_dir(s: &ComponentSettings) -> Option<PathBuf> {
    let root = s.sub("frei0r")?;
    let rel = fs::read_to_string(root.join("plugin_dir.txt")).ok()?;
    let dir = root.join(rel.trim());
    dir.is_dir().then_some(dir)
}

pub fn ladspa_dir(s: &ComponentSettings) -> Option<PathBuf> {
    s.sub("ladspa")
}

pub fn lensfun_db(s: &ComponentSettings) -> Option<PathBuf> {
    let db = s.sub("lensfun")?.join("db");
    let has_xml = fs::read_dir(&db)
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| e.path().extension().is_some_and(|x| x == "xml"));
    has_xml.then_some(db)
}

pub fn whisper_path(s: &ComponentSettings, model: &WhisperModel) -> Option<PathBuf> {
    s.sub("whisper").map(|d| d.join(model.file))
}

pub fn vad_path(s: &ComponentSettings) -> Option<PathBuf> {
    s.sub("whisper").map(|d| d.join(VAD_MODEL.file)).filter(|p| p.is_file())
}

/// Installed whisper models (names).
pub fn installed_whisper_models(s: &ComponentSettings) -> Vec<String> {
    WHISPER_MODELS
        .iter()
        .filter(|m| whisper_path(s, m).is_some_and(|p| p.is_file()))
        .map(|m| m.name.to_string())
        .collect()
}

// ------------------------------------------------------- ffmpeg support --

/// Filters and demuxers in the installed ffmpeg build.
#[derive(Debug, Default)]
struct Caps {
    filters: BTreeSet<String>,
    demuxers: BTreeSet<String>,
}

fn ffmpeg_list(arg: &str) -> String {
    let mut command = Command::new(ffdsl::FFMPEG);
    command.args(["-hide_banner", arg]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    command
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// Names from `ffmpeg -filters`/`-demuxers`: the second column of the rows
/// after the legend's `--` line.
fn listed_names(text: &str) -> BTreeSet<String> {
    text.lines()
        .skip_while(|l| !l.trim_start().starts_with("--"))
        .skip(1)
        .filter_map(|l| l.split_whitespace().nth(1))
        .flat_map(|n| n.split(','))
        .map(str::to_string)
        .collect()
}

fn caps() -> &'static Caps {
    static CAPS: OnceLock<Caps> = OnceLock::new();
    CAPS.get_or_init(|| Caps {
        filters: listed_names(&ffmpeg_list("-filters")),
        demuxers: listed_names(&ffmpeg_list("-demuxers")),
    })
}

fn in_ffmpeg(c: Component) -> bool {
    let caps = caps();
    c.filters().iter().all(|f| caps.filters.contains(*f)) && c.demuxer().is_none_or(|d| caps.demuxers.contains(d))
}

/// Open a one-frame script to check the runtime (AviSynth+, VapourSynth)
/// is installed and works. Once per process.
fn script_runtime(s: &ComponentSettings, c: Component) -> Result<(), String> {
    static AVS: OnceLock<Result<(), String>> = OnceLock::new();
    static VPY: OnceLock<Result<(), String>> = OnceLock::new();
    let (cell, ext, body) = match c {
        Component::Avisynth => (&AVS, "avs", "BlankClip(length=1, width=64, height=64)\n"),
        Component::Vapoursynth => (
            &VPY,
            "vpy",
            "import vapoursynth as vs\nvs.core.std.BlankClip(width=64, height=64, length=1).set_output()\n",
        ),
        _ => return Ok(()),
    };
    cell.get_or_init(|| {
        let script = s.tmp_dir().join(format!("runtime-test.{ext}"));
        fs::write(&script, body).map_err(|e| format!("could not write a test script: {e}"))?;
        let result = Pipeline::new()
            .input(Input::new(&script))
            .output(Output::new("-").raw_arg("-frames:v", "1").raw_arg("-f", "null"))
            .run_blocking(
                &RunOptions {
                    timeout: Some(Duration::from_secs(60)),
                },
                |_| {},
            );
        let _ = fs::remove_file(&script);
        result.map(|_| ()).map_err(|e| {
            let text = e.to_string();
            let line = text
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("test failed")
                .trim();
            let runtime = if c == Component::Avisynth {
                "AviSynth+"
            } else {
                "VapourSynth"
            };
            format!(
                "{runtime} didn't open a test script ({line}); is it installed? (ffdsl-mcp install {})",
                c.name()
            )
        })
    })
    .clone()
}

/// Whether script inputs of component `c` can be opened (ffmpeg support
/// and a working runtime). The caller checks that `c` is enabled.
///
/// # Errors
///
/// What is missing.
pub fn script_usable(s: &ComponentSettings, c: Component) -> Result<(), String> {
    if !in_ffmpeg(c) {
        return Err(format!("this ffmpeg build has no {} support", c.name()));
    }
    script_runtime(s, c)
}

// --------------------------------------------------------------- status --

/// One component's state, as reported by `ffmpeg_components`.
#[derive(Debug, Clone, Serialize)]
pub struct ComponentStatus {
    pub name: &'static str,
    pub gives: &'static str,
    /// Turned on in the settings.
    pub enabled: bool,
    /// Compiled into the installed ffmpeg.
    pub in_ffmpeg: bool,
    /// What it needs is installed (always true for built-ins).
    pub installed: bool,
    /// Enabled, in ffmpeg and installed: requests can use it.
    pub usable: bool,
    pub detail: String,
    /// The setting that turns it on.
    pub setting: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub install: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<&'static str>,
    /// Installed plugins / models.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<String>,
}

/// What requests may use right now.
#[derive(Debug, Clone, Default)]
pub struct Available {
    pub usable: BTreeSet<Component>,
    pub frei0r_dir: Option<PathBuf>,
    pub frei0r_plugins: Vec<String>,
    pub ladspa_dir: Option<PathBuf>,
    pub ladspa_libraries: Vec<String>,
    pub lensfun_db: Option<PathBuf>,
    pub whisper_models: Vec<String>,
}

impl Available {
    pub fn has(&self, c: Component) -> bool {
        self.usable.contains(&c)
    }

    /// The planner's view, with `stabilise_file` as the transforms file.
    pub fn resources(&self, stabilise_file: Option<PathBuf>) -> Resources {
        Resources {
            stabilise_file: stabilise_file.filter(|_| self.has(Component::Stabilise)),
            lensfun_db: self.lensfun_db.clone().filter(|_| self.has(Component::Lensfun)),
            libplacebo: self.has(Component::Libplacebo),
            rubberband: self.has(Component::Rubberband),
            frei0r_plugins: self.has(Component::Frei0r).then(|| self.frei0r_plugins.clone()),
            ladspa_libraries: self.has(Component::Ladspa).then(|| self.ladspa_libraries.clone()),
        }
    }
}

/// Check every component (runs ffmpeg once per process for its filter and
/// demuxer lists; runtime tests only for enabled script components).
pub fn status(s: &ComponentSettings, hw_setting: &HwSetting) -> (Vec<ComponentStatus>, Available) {
    let mut avail = Available::default();
    let mut out = Vec::new();
    for c in Component::ALL {
        let enabled = s.enabled.contains(&c);
        let in_ff = in_ffmpeg(c);
        let mut items = Vec::new();
        let (installed, mut detail): (bool, String) = match c {
            Component::Stabilise | Component::Rubberband | Component::Vmaf => (true, "built into ffmpeg".into()),
            Component::Libplacebo => {
                // Only test the GPU when it matters (enabled and present).
                if enabled && in_ff {
                    let vk = hw::available(hw_setting).contains(&HwFamily::Vulkan);
                    (
                        vk,
                        if vk {
                            "Vulkan GPU ok".into()
                        } else {
                            "needs a Vulkan GPU that passes the GPU test".into()
                        },
                    )
                } else {
                    (true, "built into ffmpeg; also needs a working Vulkan GPU".into())
                }
            }
            Component::Lensfun => match lensfun_db(s) {
                Some(db) => {
                    avail.lensfun_db = Some(db);
                    (true, "database installed".into())
                }
                None => (false, "database not installed".into()),
            },
            Component::Whisper => {
                items = installed_whisper_models(s);
                avail.whisper_models.clone_from(&items);
                let has_default = items.contains(&s.whisper_model);
                let detail = if has_default {
                    format!("default model {} installed", s.whisper_model)
                } else {
                    format!("default model {} not installed", s.whisper_model)
                };
                (has_default, detail)
            }
            Component::Frei0r => match frei0r_dir(s) {
                Some(dir) => {
                    items = plugin_names(&dir);
                    avail.frei0r_plugins.clone_from(&items);
                    avail.frei0r_dir = Some(dir);
                    (!items.is_empty(), format!("{} filter plugins", items.len()))
                }
                None => (false, "plugins not installed".into()),
            },
            Component::Ladspa => match ladspa_dir(s) {
                Some(dir) => {
                    items = plugin_names(&dir);
                    avail.ladspa_libraries.clone_from(&items);
                    let n = items.len();
                    avail.ladspa_dir = Some(dir.clone());
                    (n > 0, format!("{n} libraries in {}", dir.display()))
                }
                None => (false, "no components folder".into()),
            },
            Component::Avisynth | Component::Vapoursynth => {
                if enabled && in_ff {
                    match script_runtime(s, c) {
                        Ok(()) => (true, "runtime ok".into()),
                        Err(e) => (false, e),
                    }
                } else {
                    (false, "runtime not checked (enable it first)".into())
                }
            }
        };
        if !in_ff {
            detail = format!("not compiled into this ffmpeg build; {detail}");
        }
        let usable = enabled && in_ff && installed;
        if usable {
            avail.usable.insert(c);
        }
        out.push(ComponentStatus {
            name: c.name(),
            gives: c.summary(),
            enabled,
            in_ffmpeg: in_ff,
            installed,
            usable,
            detail,
            setting: c.env_var(),
            install: c.install_hint(),
            warning: c.warning(),
            items,
        });
    }
    (out, avail)
}

// -------------------------------------------------------------- install --

fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file = fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// Download `url` to `dest` with curl (HTTPS only, redirects too), then
/// check its SHA-256 against `expected` (if any). Returns the SHA-256.
fn download(url: &str, dest: &Path, expected: Option<&str>) -> Result<String, String> {
    let part = dest.with_extension("part");
    let status = Command::new("curl")
        .args([
            "-fL",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--retry",
            "2",
            "--progress-bar",
            "-o",
        ])
        .arg(&part)
        .arg(url)
        .status()
        .map_err(|e| format!("could not run curl: {e}"))?;
    if !status.success() {
        let _ = fs::remove_file(&part);
        return Err(format!("download failed ({status}): {url}"));
    }
    let got = sha256_file(&part)?;
    if let Some(want) = expected {
        if !got.eq_ignore_ascii_case(want) {
            let _ = fs::remove_file(&part);
            return Err(format!(
                "SHA-256 mismatch for {url}: expected {want}, got {got}. Nothing was installed."
            ));
        }
    }
    fs::rename(&part, dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    Ok(got)
}

/// Extract an archive with the system `tar` (bsdtar on Windows and macOS
/// reads zip too). tar refuses absolute paths and `..` by default.
fn extract(archive: &Path, into: &Path) -> Result<(), String> {
    fs::create_dir_all(into).map_err(|e| e.to_string())?;
    let status = Command::new("tar")
        .arg("-xf")
        .arg(archive)
        .arg("-C")
        .arg(into)
        .status()
        .map_err(|e| format!("could not run tar: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("extracting {} failed ({status})", archive.display()))
    }
}

/// The folder under `root` with the most plugin files, preferring one
/// named `filter` (frei0r's own layout).
fn best_plugin_dir(root: &Path) -> Option<PathBuf> {
    let mut best: Option<(bool, usize, PathBuf)> = None;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        let mut count = 0;
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if plugin_ext(&p) {
                count += 1;
            }
        }
        if count > 0 {
            let is_filter = dir.file_name().is_some_and(|n| n == "filter" || n == "filters");
            let key = (is_filter, count);
            if best.as_ref().is_none_or(|(f, c, _)| key > (*f, *c)) {
                best = Some((is_filter, count, dir));
            }
        }
    }
    best.map(|(_, _, d)| d)
}

fn replace_dir(staging: &Path, target: &Path) -> Result<(), String> {
    if target.exists() {
        fs::remove_dir_all(target).map_err(|e| format!("could not remove the old {}: {e}", target.display()))?;
    }
    fs::rename(staging, target).map_err(|e| format!("{}: {e}", target.display()))
}

fn mib(bytes: u64) -> String {
    #[allow(clippy::cast_precision_loss)]
    let m = bytes as f64 / 1_048_576.0;
    format!("{m:.1} MiB")
}

fn install_frei0r(dir: &Path) -> Result<(), String> {
    let d = frei0r_download().ok_or("no frei0r build is published for this platform")?;
    println!("Downloading frei0r 3.7.1 ({}) from {}", mib(d.size), d.url);
    let staging = dir.join("frei0r.new");
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
    let archive = dir.join(if d.url.ends_with(".zip") {
        "frei0r.zip"
    } else {
        "frei0r.tar.gz"
    });
    download(d.url, &archive, Some(d.sha256))?;
    println!("SHA-256 verified.");
    extract(&archive, &staging)?;
    let _ = fs::remove_file(&archive);
    let plugins = best_plugin_dir(&staging).ok_or("the archive contains no plugins")?;
    let rel = plugins.strip_prefix(&staging).map_err(|e| e.to_string())?.to_path_buf();
    fs::write(staging.join("plugin_dir.txt"), rel.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
    fs::write(
        staging.join("INSTALLED.txt"),
        format!("frei0r 3.7.1\nsource: {}\nsha256: {}\n", d.url, d.sha256),
    )
    .map_err(|e| e.to_string())?;
    let target = dir.join("frei0r");
    replace_dir(&staging, &target)?;
    let n = plugin_names(&target.join(&rel)).len();
    println!("Installed {n} frei0r filter plugins in {}", target.join(rel).display());
    Ok(())
}

fn install_whisper(dir: &Path, model: &str) -> Result<(), String> {
    let m = whisper_model(model).ok_or_else(|| {
        format!(
            "unknown whisper model {model:?}; choose one of: {}",
            WHISPER_MODELS
                .iter()
                .map(|m| format!("{} ({})", m.name, mib(m.size)))
                .collect::<Vec<_>>()
                .join(", ")
        )
    })?;
    let wdir = dir.join("whisper");
    fs::create_dir_all(&wdir).map_err(|e| e.to_string())?;
    for (what, file, size, sha, base) in [
        ("model", m.file, m.size, m.sha256, WHISPER_BASE_URL),
        (
            "voice-activity model",
            VAD_MODEL.file,
            VAD_MODEL.size,
            VAD_MODEL.sha256,
            VAD_BASE_URL,
        ),
    ] {
        let dest = wdir.join(file);
        if dest.is_file() && sha256_file(&dest).is_ok_and(|h| h == sha) {
            println!("{what} {file} is already installed.");
            continue;
        }
        let url = format!("{base}{file}");
        println!("Downloading whisper {what} {file} ({}) from {url}", mib(size));
        download(&url, &dest, Some(sha))?;
        println!("SHA-256 verified.");
    }
    println!(
        "Installed whisper model {} in {}. Set FFDSL_WHISPER_MODEL={} to make it the default.",
        m.name,
        wdir.display(),
        m.name
    );
    Ok(())
}

fn install_lensfun(dir: &Path) -> Result<(), String> {
    println!("Downloading the lensfun database (format 2) from {LENSFUN_DB_URL}");
    println!("Note: lensfun publishes this as a nightly snapshot without a hash; its SHA-256 is recorded below.");
    let staging = dir.join("lensfun.new");
    let _ = fs::remove_dir_all(&staging);
    let db = staging.join("db");
    fs::create_dir_all(&db).map_err(|e| e.to_string())?;
    let archive = dir.join("lensfun-db.tar.bz2");
    let sha = download(LENSFUN_DB_URL, &archive, None)?;
    extract(&archive, &db)?;
    let _ = fs::remove_file(&archive);
    let count = fs::read_dir(&db)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "xml"))
        .count();
    if count == 0 {
        return Err("the database archive contained no XML files".into());
    }
    fs::write(
        staging.join("INSTALLED.txt"),
        format!("lensfun db version 2\nsource: {LENSFUN_DB_URL}\nsha256: {sha}\n"),
    )
    .map_err(|e| e.to_string())?;
    replace_dir(&staging, &dir.join("lensfun"))?;
    println!("Installed {count} lensfun database files (SHA-256 {sha}).");
    Ok(())
}

fn install_with_winget(id: &str, name: &str, url: &str) -> Result<(), String> {
    if !cfg!(windows) {
        println!("Install {name} with your system's package manager, or from {url}.");
        return Ok(());
    }
    println!("Installing {name} with winget (id {id}). The installer may ask for administrator rights.");
    let status = Command::new("winget")
        .args([
            "install",
            "--id",
            id,
            "--exact",
            "--accept-package-agreements",
            "--accept-source-agreements",
        ])
        .status()
        .map_err(|e| format!("could not run winget: {e}. Install {name} from {url}."))?;
    if status.success() {
        println!("{name} installed. Restart Claude Desktop so ffmpeg picks it up.");
        Ok(())
    } else {
        Err(format!("winget failed ({status}). Install {name} from {url}."))
    }
}

/// `ffdsl-mcp install <component> [arg]`.
fn install(settings: &ComponentSettings, c: Component, arg: Option<&str>) -> Result<(), String> {
    let dir = settings
        .dir
        .clone()
        .ok_or("no components folder: set FFDSL_COMPONENTS_DIR to an absolute path")?;
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if let Some(w) = c.warning() {
        println!("Note: {w}");
    }
    match c {
        Component::Stabilise | Component::Rubberband | Component::Libplacebo | Component::Vmaf => {
            println!(
                "{} is built into ffmpeg ({}): nothing to download.",
                c.name(),
                if in_ffmpeg(c) {
                    "present in your build"
                } else {
                    "NOT in your build; install a full ffmpeg build"
                }
            );
        }
        Component::Frei0r => install_frei0r(&dir)?,
        Component::Whisper => install_whisper(&dir, arg.unwrap_or(&settings.whisper_model))?,
        Component::Lensfun => install_lensfun(&dir)?,
        Component::Ladspa => {
            let l = dir.join("ladspa");
            fs::create_dir_all(&l).map_err(|e| e.to_string())?;
            println!(
                "There is no official 64-bit LADSPA plugin pack for every platform, so nothing is downloaded.\n\
                 Copy 64-bit LADSPA plugin libraries (.dll / .so / .dylib) into:\n  {}\n\
                 Only libraries in that folder can be used, by file name (e.g. cmt.dll -> library \"cmt\").",
                l.display()
            );
        }
        Component::Avisynth => install_with_winget("AviSynth.AviSynthPlus", "AviSynth+", "https://avs-plus.net")?,
        Component::Vapoursynth => {
            install_with_winget("VapourSynth.VapourSynth", "VapourSynth", "https://www.vapoursynth.com")?;
        }
    }
    println!(
        "Turn it on with: ffdsl-mcp config set {} on   (running servers pick it up without a restart)",
        c.name()
    );
    Ok(())
}

fn print_status(settings: &ComponentSettings) {
    let (rows, _) = status(settings, &HwSetting::Auto);
    println!(
        "Components folder: {}",
        settings
            .dir
            .as_ref()
            .map_or("(none)".into(), |d| d.display().to_string())
    );
    println!(
        "{:<12} {:<8} {:<7} {:<9} {:<6}  detail",
        "component", "enabled", "ffmpeg", "installed", "usable"
    );
    for r in rows {
        println!(
            "{:<12} {:<8} {:<7} {:<9} {:<6}  {}",
            r.name, r.enabled, r.in_ffmpeg, r.installed, r.usable, r.detail
        );
    }
}

const HELP: &str = "ffdsl-mcp: MCP server for ffmpeg (runs on stdio when started without arguments).

Usage:
  ffdsl-mcp                         run the MCP server
  ffdsl-mcp components              show the optional components and their state
  ffdsl-mcp install <component>     install a component's files (see below)
  ffdsl-mcp install whisper <model> install a whisper model (default: base)
  ffdsl-mcp config                  show the settings; `config help` for set/unset/2fa
  ffdsl-mcp help                    this text

Components: stabilise, rubberband, libplacebo, vmaf (built into ffmpeg),
lensfun, whisper, frei0r, ladspa, avisynth, vapoursynth.
Whisper models: tiny, tiny.en, base, base.en, small, small.en, medium-q5_0,
medium.en-q5_0, large-v3-turbo-q5_0, large-v3-turbo.

Turn a component on with `ffdsl-mcp config set <name> on` (saved in
%LOCALAPPDATA%\\ffdsl\\settings.env, shared by every app that runs ffdsl;
environment variables set by the app override it). Files go to
FFDSL_COMPONENTS_DIR (default %LOCALAPPDATA%\\ffdsl\\components).";

/// Run a command-line subcommand. `None` means "no subcommand: serve".
pub fn cli(args: &[String]) -> Option<i32> {
    let first = args.first()?;
    let settings = match ComponentSettings::from_env() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("ffdsl-mcp: invalid configuration: {e}");
            return Some(2);
        }
    };
    Some(match first.as_str() {
        "help" | "--help" | "-h" => {
            println!("{HELP}");
            0
        }
        "config" | "settings" => crate::settings::cli(&args[1..]),
        "components" | "status" => {
            print_status(&settings);
            0
        }
        "install" => {
            let Some(c) = args.get(1).and_then(|n| Component::parse(n)) else {
                eprintln!("usage: ffdsl-mcp install <component> [model]\n\n{HELP}");
                return Some(2);
            };
            match install(&settings, c, args.get(2).map(String::as_str)) {
                Ok(()) => 0,
                Err(e) => {
                    eprintln!("ffdsl-mcp install {}: {e}", c.name());
                    1
                }
            }
        }
        other => {
            eprintln!("ffdsl-mcp: unknown command {other:?}\n\n{HELP}");
            2
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let owned: Vec<(String, String)> = pairs.iter().map(|(k, v)| ((*k).into(), (*v).into())).collect();
        move |k| owned.iter().find(|(n, _)| n == k).map(|(_, v)| OsString::from(v))
    }

    #[test]
    fn settings_from_env() {
        let abs = if cfg!(windows) { r"C:\ffdsl\comp" } else { "/ffdsl/comp" };
        let s = ComponentSettings::from_lookup(vars(&[
            ("FFDSL_COMPONENTS_DIR", abs),
            ("FFDSL_ENABLE_STABILISE", "1"),
            ("FFDSL_ENABLE_FREI0R", "true"),
            ("FFDSL_ENABLE_AVISYNTH", "0"),
            ("FFDSL_WHISPER_MODEL", "small.en"),
        ]))
        .unwrap();
        assert_eq!(s.dir, Some(PathBuf::from(abs)));
        assert_eq!(s.enabled, BTreeSet::from([Component::Stabilise, Component::Frei0r]));
        assert_eq!(s.whisper_model, "small.en");
        assert!(s.describe().contains("stabilise, frei0r"));
        // Off by default; bad values refused.
        let d = ComponentSettings::from_lookup(vars(&[("LOCALAPPDATA", r"C:\L"), ("HOME", "/h")])).unwrap();
        assert!(d.enabled.is_empty() && d.dir.is_some());
        assert!(ComponentSettings::from_lookup(vars(&[("FFDSL_ENABLE_VMAF", "maybe")])).is_err());
        assert!(ComponentSettings::from_lookup(vars(&[("FFDSL_WHISPER_MODEL", "huge")])).is_err());
        assert!(ComponentSettings::from_lookup(vars(&[("FFDSL_COMPONENTS_DIR", "relative")])).is_err());
    }

    #[test]
    fn names_parse_with_aliases() {
        assert_eq!(Component::parse("Stabilize"), Some(Component::Stabilise));
        assert_eq!(Component::parse("lensfun-db"), Some(Component::Lensfun));
        assert_eq!(Component::parse("nope"), None);
        for c in Component::ALL {
            assert_eq!(Component::parse(c.name()), Some(c));
            assert!(c.env_var().starts_with("FFDSL_ENABLE_"));
        }
    }

    #[test]
    fn pinned_hashes_look_like_sha256() {
        let all = WHISPER_MODELS
            .iter()
            .map(|m| m.sha256)
            .chain([VAD_MODEL.sha256])
            .chain(frei0r_download().map(|d| d.sha256));
        for h in all {
            assert_eq!(h.len(), 64);
            assert!(h.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        }
    }

    #[test]
    fn plugin_folders_and_names() {
        let root = std::env::temp_dir().join(format!("ffdsl-comp-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let filter = root.join("frei0r-3.7.1_win64").join("filter");
        let mixer = root.join("frei0r-3.7.1_win64").join("mixer2");
        fs::create_dir_all(&filter).unwrap();
        fs::create_dir_all(&mixer).unwrap();
        for n in ["glow.dll", "cartoon.dll", "bad name.dll", "readme.txt"] {
            fs::write(filter.join(n), b"x").unwrap();
        }
        for n in ["a.dll", "b.dll", "c.dll"] {
            fs::write(mixer.join(n), b"x").unwrap();
        }
        // Prefers the `filter` folder even with fewer files.
        assert_eq!(best_plugin_dir(&root), Some(filter.clone()));
        assert_eq!(plugin_names(&filter), ["cartoon", "glow"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn listed_names_parse_ffmpeg_tables() {
        let demuxers = "File formats:\n D. = Demuxing supported\n --\n D  avisynth        AviSynth script\n D  mov,mp4,m4a   QuickTime / MOV\n";
        let names = listed_names(demuxers);
        assert!(names.contains("avisynth") && names.contains("mp4"));
    }

    #[test]
    fn resources_only_for_usable_components() {
        let mut a = Available {
            frei0r_plugins: vec!["glow".into()],
            lensfun_db: Some(PathBuf::from("db")),
            ..Available::default()
        };
        let r = a.resources(Some(PathBuf::from("t.trf")));
        assert_eq!(r, Resources::default());
        a.usable = BTreeSet::from([Component::Frei0r, Component::Stabilise]);
        let r = a.resources(Some(PathBuf::from("t.trf")));
        assert_eq!(r.frei0r_plugins, Some(vec!["glow".to_string()]));
        assert_eq!(r.stabilise_file, Some(PathBuf::from("t.trf")));
        assert_eq!(r.lensfun_db, None);
    }
}

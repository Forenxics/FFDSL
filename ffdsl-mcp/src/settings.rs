//! The user's own settings for ffdsl-mcp, shared by every app that starts
//! it (Claude Desktop, Clobster, ...).
//!
//! Settings live in `settings.env` in ffdsl's data folder
//! (`%LOCALAPPDATA%\ffdsl\settings.env` on Windows; `FFDSL_SETTINGS`
//! overrides the path): one `NAME=value` per line, `#` comments, the same
//! names as the environment variables. Lookup order for every setting:
//!
//! 1. the process environment (what the app sets, e.g. `.mcp.json` `env`);
//! 2. `settings.env`;
//! 3. the built-in default.
//!
//! The running server notices when the file changes (and when a timed
//! grant expires) and applies the new settings without a restart.
//!
//! Who may change what:
//!
//! | Tier | Settings | From the terminal | From the AI (`ffmpeg_settings_change`) |
//! |---|---|---|---|
//! | harmless | optional components that only use what you installed, whisper model, GPU filters, timeouts, sidecars; and turning anything *off* | yes | after a simple Yes/No confirmation |
//! | protected | turning on URL inputs, raw `filter_complex`, AviSynth/VapourSynth scripts; any change to the allowed folders that isn't only removing some | yes | only with a code from an authenticator app (2FA, see `totp.rs`) |
//! | terminal only | components/journal folders, hashing limit, the 2FA itself | yes | never |
//!
//! Note what this does and doesn't protect against: it stops the AI from
//! widening its own access *through ffdsl's tools*. An AI that also has a
//! general shell or file access as you (another MCP server, a computer-use
//! tool) could edit this file directly; that is outside what ffdsl can
//! police.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::policy::Policy;

/// Overrides the settings file's path.
pub const SETTINGS_PATH_ENV: &str = "FFDSL_SETTINGS";

/// ffdsl's per-user data folder (`%LOCALAPPDATA%\ffdsl`, macOS
/// `~/Library/Application Support/ffdsl`, else `$XDG_DATA_HOME/ffdsl` or
/// `~/.local/share/ffdsl`).
pub fn data_dir(get: &impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let nonempty = |k: &str| get(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = if cfg!(windows) {
        nonempty("LOCALAPPDATA").or_else(|| nonempty("USERPROFILE").map(|h| h.join("AppData").join("Local")))
    } else if cfg!(target_os = "macos") {
        nonempty("HOME").map(|h| h.join("Library").join("Application Support"))
    } else {
        nonempty("XDG_DATA_HOME").or_else(|| nonempty("HOME").map(|h| h.join(".local").join("share")))
    }?;
    Some(base.join("ffdsl"))
}

fn env_get(k: &str) -> Option<OsString> {
    std::env::var_os(k)
}

/// The settings file's path.
pub fn settings_path() -> Option<PathBuf> {
    match std::env::var_os(SETTINGS_PATH_ENV).filter(|v| !v.is_empty()) {
        Some(p) => Some(PathBuf::from(p)),
        None => data_dir(&env_get).map(|d| d.join("settings.env")),
    }
}

/// The audit log of settings changes.
pub fn audit_path() -> Option<PathBuf> {
    data_dir(&env_get).map(|d| d.join("settings-audit.jsonl"))
}

pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

// ------------------------------------------------------------- the file --

const EXPIRES_SUFFIX: &str = "__EXPIRES";

/// The parsed settings file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SettingsFile {
    pub values: BTreeMap<String, String>,
    /// Unix time after which a value no longer applies (timed grants).
    pub expires: BTreeMap<String, u64>,
}

impl SettingsFile {
    /// Parse `NAME=value` lines; `#` starts a comment line.
    ///
    /// # Errors
    ///
    /// A message naming the bad line.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut f = Self::default();
        for (i, raw) in text.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (k, v) = line
                .split_once('=')
                .ok_or_else(|| format!("settings line {}: expected NAME=value", i + 1))?;
            let (k, v) = (k.trim(), v.trim());
            if !k
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
                || k.is_empty()
            {
                return Err(format!("settings line {}: {k:?} is not a setting name", i + 1));
            }
            if let Some(base) = k.strip_suffix(EXPIRES_SUFFIX) {
                let t = v
                    .parse()
                    .map_err(|_| format!("settings line {}: {k} must be a unix time", i + 1))?;
                f.expires.insert(base.to_string(), t);
            } else {
                f.values.insert(k.to_string(), v.to_string());
            }
        }
        Ok(f)
    }

    /// Read `path`; a missing file is empty.
    ///
    /// # Errors
    ///
    /// A message if it exists but can't be read or parsed.
    pub fn load(path: &Path) -> Result<Self, String> {
        match fs::read_to_string(path) {
            Ok(text) => Self::parse(&text).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    pub fn render(&self) -> String {
        let mut s = String::from(
            "# ffdsl-mcp settings: NAME=value, one per line. Environment variables set by the app\n\
             # (e.g. .mcp.json \"env\") take precedence. Change with `ffdsl-mcp config set`, or edit here;\n\
             # the running server picks up changes automatically. NAME__EXPIRES=<unix time> ends a timed grant.\n",
        );
        for (k, v) in &self.values {
            s.push_str(&format!("{k}={v}\n"));
            if let Some(t) = self.expires.get(k) {
                s.push_str(&format!("{k}{EXPIRES_SUFFIX}={t}\n"));
            }
        }
        s
    }

    /// Write atomically (temp file, then rename).
    ///
    /// # Errors
    ///
    /// A message if the folder or file can't be written.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let tmp = path.with_extension("env.tmp");
        fs::write(&tmp, self.render()).map_err(|e| format!("{}: {e}", tmp.display()))?;
        fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Values in force at `now` (expired grants dropped).
    pub fn active(&self, now: u64) -> BTreeMap<String, String> {
        self.values
            .iter()
            .filter(|(k, _)| self.expires.get(*k).is_none_or(|t| *t > now))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    /// The earliest future expiry, if any.
    pub fn next_expiry(&self, now: u64) -> Option<u64> {
        self.expires.values().copied().filter(|t| *t > now).min()
    }

    pub fn set(&mut self, key: &str, value: Option<&str>, expires: Option<u64>) {
        match value {
            Some(v) => {
                self.values.insert(key.to_string(), v.to_string());
            }
            None => {
                self.values.remove(key);
            }
        }
        match (value, expires) {
            (Some(_), Some(t)) => {
                self.expires.insert(key.to_string(), t);
            }
            _ => {
                self.expires.remove(key);
            }
        }
    }
}

/// A lookup over the environment first, then `file`.
pub fn lookup_with(file: BTreeMap<String, String>) -> impl Fn(&str) -> Option<OsString> {
    move |k: &str| std::env::var_os(k).or_else(|| file.get(k).map(OsString::from))
}

/// The lookup every setting reader uses: environment, then the settings
/// file (an unreadable file is reported and ignored).
pub fn lookup() -> impl Fn(&str) -> Option<OsString> {
    let file = match settings_path().map(|p| SettingsFile::load(&p)) {
        Some(Ok(f)) => f.active(now_secs()),
        Some(Err(e)) => {
            eprintln!("ffdsl-mcp: ignoring the settings file: {e}");
            BTreeMap::new()
        }
        None => BTreeMap::new(),
    };
    lookup_with(file)
}

// ------------------------------------------------------------ the keys --

/// Who may change a setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    /// The AI may change it after a simple Yes/No from the user.
    Harmless,
    /// The AI may *widen* it only with an authenticator code; narrowing it
    /// is harmless.
    Protected,
    /// Only from the terminal or by editing the file.
    TerminalOnly,
}

/// How a value is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Bool,
    Text,
    Dirs,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct KeyInfo {
    pub name: &'static str,
    /// Short names for the command line (`ffdsl-mcp config set whisper on`).
    pub aliases: &'static [&'static str],
    pub tier: Tier,
    pub kind: Kind,
    pub help: &'static str,
}

const fn key(
    name: &'static str,
    aliases: &'static [&'static str],
    tier: Tier,
    kind: Kind,
    help: &'static str,
) -> KeyInfo {
    KeyInfo {
        name,
        aliases,
        tier,
        kind,
        help,
    }
}

/// Every setting ffdsl-mcp reads.
pub const KEYS: &[KeyInfo] = &[
    key(
        "FFDSL_ALLOWED_DIRS",
        &["dirs", "allowed_dirs"],
        Tier::Protected,
        Kind::Dirs,
        "Folders inputs and outputs must be in (; on Windows). Empty = anywhere.",
    ),
    key(
        "FFDSL_ALLOW_URLS",
        &["urls"],
        Tier::Protected,
        Kind::Bool,
        "Allow URL inputs (https://, rtsp://).",
    ),
    key(
        "FFDSL_ALLOW_FILTER_COMPLEX",
        &["filter_complex"],
        Tier::Protected,
        Kind::Bool,
        "Allow raw filter_complex (allowlisted filters only).",
    ),
    key(
        "FFDSL_ENABLE_AVISYNTH",
        &["avisynth"],
        Tier::Protected,
        Kind::Bool,
        "Accept .avs script inputs (scripts run code).",
    ),
    key(
        "FFDSL_ENABLE_VAPOURSYNTH",
        &["vapoursynth"],
        Tier::Protected,
        Kind::Bool,
        "Accept .vpy script inputs (scripts run code).",
    ),
    key(
        "FFDSL_ENABLE_STABILISE",
        &["stabilise", "stabilize"],
        Tier::Harmless,
        Kind::Bool,
        "effects.stabilise (vid.stab).",
    ),
    key(
        "FFDSL_ENABLE_RUBBERBAND",
        &["rubberband"],
        Tier::Harmless,
        Kind::Bool,
        "audio.pitch_semitones and better speed changes.",
    ),
    key(
        "FFDSL_ENABLE_LIBPLACEBO",
        &["libplacebo"],
        Tier::Harmless,
        Kind::Bool,
        "effects.hdr_to_sdr (needs a Vulkan GPU).",
    ),
    key(
        "FFDSL_ENABLE_VMAF",
        &["vmaf"],
        Tier::Harmless,
        Kind::Bool,
        "ffmpeg_compare_quality.",
    ),
    key(
        "FFDSL_ENABLE_LENSFUN",
        &["lensfun"],
        Tier::Harmless,
        Kind::Bool,
        "effects.lens_correction (needs the database).",
    ),
    key(
        "FFDSL_ENABLE_WHISPER",
        &["whisper"],
        Tier::Harmless,
        Kind::Bool,
        "ffmpeg_transcribe (needs a model).",
    ),
    key(
        "FFDSL_WHISPER_MODEL",
        &["whisper_model"],
        Tier::Harmless,
        Kind::Text,
        "Default whisper model (must be installed to be used).",
    ),
    key(
        "FFDSL_ENABLE_FREI0R",
        &["frei0r"],
        Tier::Harmless,
        Kind::Bool,
        "effects.video_plugins (installed frei0r plugins only).",
    ),
    key(
        "FFDSL_ENABLE_LADSPA",
        &["ladspa"],
        Tier::Harmless,
        Kind::Bool,
        "audio.plugins (libraries you copied in only).",
    ),
    key(
        "FFDSL_HW_FILTERS",
        &["gpu", "hw_filters"],
        Tier::Harmless,
        Kind::Text,
        "GPU filters in filter_complex: auto, off, or a list like vulkan,qsv.",
    ),
    key(
        "FFDSL_RUN_TIMEOUT_SECS",
        &["run_timeout"],
        Tier::Harmless,
        Kind::Text,
        "Stop a run after this many seconds (0 = no limit).",
    ),
    key(
        "FFDSL_PROBE_TIMEOUT_SECS",
        &["probe_timeout"],
        Tier::Harmless,
        Kind::Text,
        "Stop a probe after this many seconds (0 = no limit).",
    ),
    key(
        "FFDSL_SIDECARS",
        &["sidecars"],
        Tier::Harmless,
        Kind::Bool,
        "Write <output>.ffdsl.json next to outputs.",
    ),
    key(
        "FFDSL_COMPONENTS_DIR",
        &["components_dir"],
        Tier::TerminalOnly,
        Kind::Text,
        "Where optional components are installed.",
    ),
    key(
        "FFDSL_JOURNAL",
        &["journal"],
        Tier::TerminalOnly,
        Kind::Bool,
        "Record jobs.",
    ),
    key(
        "FFDSL_JOURNAL_DIR",
        &["journal_dir"],
        Tier::TerminalOnly,
        Kind::Text,
        "Where job records are kept.",
    ),
    key(
        "FFDSL_HASH_MAX_MB",
        &["hash_max_mb"],
        Tier::TerminalOnly,
        Kind::Text,
        "Largest file hashed in job records.",
    ),
];

/// Find a setting by name or alias (case-insensitive).
pub fn find_key(name: &str) -> Option<&'static KeyInfo> {
    let n = name.trim();
    KEYS.iter()
        .find(|k| k.name.eq_ignore_ascii_case(n) || k.aliases.iter().any(|a| a.eq_ignore_ascii_case(n)))
}

fn is_true(v: Option<&str>) -> bool {
    v.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
}

/// Normalise friendly values: on/off → 1/0 for switches.
pub fn normalise(info: &KeyInfo, value: &str) -> String {
    let v = value.trim();
    if info.kind == Kind::Bool {
        match v.to_ascii_lowercase().as_str() {
            "on" | "true" | "yes" | "1" | "enable" | "enabled" => return "1".into(),
            "off" | "false" | "no" | "0" | "disable" | "disabled" => return "0".into(),
            _ => {}
        }
    }
    v.to_string()
}

fn dir_set(v: Option<&str>) -> Vec<String> {
    let v = v.unwrap_or("");
    std::env::split_paths(v)
        .map(|p| {
            let s = p.to_string_lossy().trim().trim_end_matches(['\\', '/']).to_string();
            if cfg!(windows) {
                s.to_ascii_lowercase()
            } else {
                s
            }
        })
        .filter(|s| !s.is_empty())
        .collect()
}

/// Whether changing `info` from `old` to `new` widens access (and so needs
/// the authenticator code when the AI asks for it).
pub fn widens(info: &KeyInfo, old: Option<&str>, new: Option<&str>) -> bool {
    if info.tier != Tier::Protected {
        return false;
    }
    match info.kind {
        Kind::Bool => is_true(new) && !is_true(old),
        Kind::Dirs => {
            let (o, n) = (dir_set(old), dir_set(new));
            // No folders means "anywhere".
            if n.is_empty() {
                return !o.is_empty();
            }
            if o.is_empty() {
                return false; // restricting "anywhere" to some folders narrows
            }
            n.iter().any(|d| !o.contains(d))
        }
        Kind::Text => true,
    }
}

/// Where a setting's value comes from.
#[derive(Debug, Clone, Serialize)]
pub struct Effective {
    pub name: &'static str,
    pub value: Option<String>,
    /// "environment" (set by the app; change it there), "file", or "default".
    pub source: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires: Option<String>,
    pub tier: Tier,
    pub help: &'static str,
}

fn iso(t: u64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp(i64::try_from(t).unwrap_or(i64::MAX), 0)
        .map_or_else(|| t.to_string(), |d| d.to_rfc3339())
}

/// Every setting's effective value and source.
pub fn effective(file: &SettingsFile) -> Vec<Effective> {
    let now = now_secs();
    let active = file.active(now);
    KEYS.iter()
        .map(|k| {
            let env = std::env::var_os(k.name).map(|v| v.to_string_lossy().into_owned());
            let (value, source, expires) = match (env, active.get(k.name)) {
                (Some(v), _) => (Some(v), "environment", None),
                (None, Some(v)) => (Some(v.clone()), "file", file.expires.get(k.name).map(|t| iso(*t))),
                (None, None) => (None, "default", None),
            };
            Effective {
                name: k.name,
                value,
                source,
                expires,
                tier: k.tier,
                help: k.help,
            }
        })
        .collect()
}

/// One requested change, resolved and checked.
#[derive(Debug, Clone, Serialize)]
pub struct Change {
    pub name: &'static str,
    pub old: Option<String>,
    pub new: Option<String>,
    pub widens: bool,
}

/// Resolve and check `requested` (name → value, `None` = remove from the
/// file) against `file`. `from_ai` refuses terminal-only settings.
///
/// # Errors
///
/// A message for the first problem: unknown name, terminal-only, set by
/// the app's environment, or an invalid resulting configuration.
pub fn plan_changes(
    file: &SettingsFile,
    requested: &[(String, Option<String>)],
    from_ai: bool,
) -> Result<(Vec<Change>, SettingsFile), String> {
    if requested.is_empty() {
        return Err("no changes given".into());
    }
    let now = now_secs();
    let active = file.active(now);
    let mut next = file.clone();
    let mut changes = Vec::new();
    for (name, value) in requested {
        let info = find_key(name).ok_or_else(|| {
            format!(
                "unknown setting {name:?}; known: {}",
                KEYS.iter()
                    .map(|k| k.aliases.first().copied().unwrap_or(k.name))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })?;
        if from_ai && info.tier == Tier::TerminalOnly {
            return Err(format!(
                "{} can only be changed from a terminal (ffdsl-mcp config set {} ...)",
                info.name,
                info.aliases.first().copied().unwrap_or(info.name)
            ));
        }
        if std::env::var_os(info.name).is_some() {
            return Err(format!(
                "{} is set by the app that starts ffdsl-mcp (its environment, e.g. .mcp.json \"env\"), which overrides \
                 the settings file; change or remove it there",
                info.name
            ));
        }
        let new = value.as_deref().map(|v| normalise(info, v));
        if let Some(v) = &new {
            if v.contains(['\n', '\r', '\0']) {
                return Err(format!("{}: the value must be a single line", info.name));
            }
        }
        let old = active.get(info.name).cloned();
        changes.push(Change {
            name: info.name,
            widens: widens(info, old.as_deref(), new.as_deref()),
            old,
            new: new.clone(),
        });
        next.set(info.name, new.as_deref(), None);
    }
    // The result must be a valid configuration.
    let check = lookup_with(next.active(now));
    Policy::from_lookup(&check)?;
    crate::jobs::JournalSettings::from_lookup(&check)?;
    Ok((changes, next))
}

/// Append one event to the audit log (best effort).
pub fn audit(event: &serde_json::Value) {
    let Some(path) = audit_path() else { return };
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let mut line = serde_json::json!({ "time": chrono::Utc::now().to_rfc3339() });
    if let (Some(obj), Some(ev)) = (line.as_object_mut(), event.as_object()) {
        obj.extend(ev.clone());
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{line}");
    }
}

/// Human-readable lines describing `changes`.
pub fn describe_changes(changes: &[Change]) -> Vec<String> {
    changes
        .iter()
        .map(|c| {
            let info = find_key(c.name);
            let what = info.map_or("", |k| k.help);
            let show = |v: &Option<String>| v.clone().unwrap_or_else(|| "(default)".into());
            let verb = match (info.map(|k| k.kind), c.new.as_deref()) {
                (Some(Kind::Bool), Some("1")) => "Turn ON".to_string(),
                (Some(Kind::Bool), Some("0")) => "Turn OFF".to_string(),
                _ => format!("Set to {} (was {})", show(&c.new), show(&c.old)),
            };
            format!(
                "{verb}: {} - {what}{}",
                c.name,
                if c.widens { "  [widens access]" } else { "" }
            )
        })
        .collect()
}

// ------------------------------------------------------- live reloading --

struct Loaded {
    policy: Arc<Policy>,
    stamp: Option<SystemTime>,
    next_expiry: Option<u64>,
}

/// The current policy, rebuilt when the settings file changes or a timed
/// grant expires.
pub struct LivePolicy {
    path: Option<PathBuf>,
    inner: Mutex<Loaded>,
}

fn file_state(path: Option<&Path>) -> (Option<SystemTime>, Option<u64>) {
    let Some(p) = path else { return (None, None) };
    let stamp = fs::metadata(p).and_then(|m| m.modified()).ok();
    let next = SettingsFile::load(p).ok().and_then(|f| f.next_expiry(now_secs()));
    (stamp, next)
}

impl LivePolicy {
    pub fn new(policy: Policy) -> Self {
        let path = settings_path();
        let (stamp, next_expiry) = file_state(path.as_deref());
        Self {
            path,
            inner: Mutex::new(Loaded {
                policy: Arc::new(policy),
                stamp,
                next_expiry,
            }),
        }
    }

    /// The policy in force now.
    pub fn get(&self) -> Arc<Policy> {
        let mut inner = self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let stamp = self
            .path
            .as_deref()
            .and_then(|p| fs::metadata(p).and_then(|m| m.modified()).ok());
        let expired = inner.next_expiry.is_some_and(|t| now_secs() >= t);
        if stamp != inner.stamp || expired {
            match Policy::from_lookup(lookup()) {
                Ok(p) => {
                    tracing::info!("settings reloaded: {}", p.describe());
                    for w in &p.warnings {
                        tracing::warn!("{w}");
                    }
                    inner.policy = Arc::new(p);
                }
                Err(e) => tracing::warn!("settings file has an invalid value, keeping the previous settings: {e}"),
            }
            let (s, n) = file_state(self.path.as_deref());
            inner.stamp = s;
            inner.next_expiry = n;
        }
        inner.policy.clone()
    }
}

// ----------------------------------------------- changes the AI asks for --

/// Parameters for `ffmpeg_settings` (none).
#[derive(Debug, Clone, Default, serde::Deserialize, Serialize, schemars::JsonSchema)]
pub struct SettingsRequest {}

/// Parameters for `ffmpeg_settings_change`.
#[derive(Debug, Clone, serde::Deserialize, Serialize, schemars::JsonSchema)]
pub struct SettingsChangeRequest {
    /// Settings to change: name or alias (e.g. "whisper", "stabilise",
    /// "filter_complex", "FFDSL_WHISPER_MODEL") → new value ("on"/"off",
    /// true/false, or text), or null to return it to the default.
    pub changes: BTreeMap<String, serde_json::Value>,
    /// Why, in a sentence. Shown to the user in the confirmation.
    pub reason: String,
    /// Make the change last this many minutes (1-1440). Default: protected
    /// changes 60 minutes, harmless changes permanent.
    #[serde(default)]
    pub minutes: Option<u32>,
    /// Keep a protected change until it is turned off (instead of 60
    /// minutes).
    #[serde(default)]
    pub permanent: bool,
    /// Only if no confirmation window can be shown: the 6-digit code from
    /// the user's authenticator app, which the user typed in the chat.
    #[serde(default)]
    pub code: Option<String>,
    /// Only if no confirmation window can be shown: true once the user said
    /// yes in the chat (harmless changes only).
    #[serde(default)]
    pub user_confirmed: bool,
}

fn value_text(v: &serde_json::Value) -> Result<Option<String>, String> {
    Ok(match v {
        serde_json::Value::Null => None,
        serde_json::Value::Bool(b) => Some(if *b { "1" } else { "0" }.into()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        serde_json::Value::String(s) => Some(s.clone()),
        _ => return Err("values must be text, true/false, a number, or null".into()),
    })
}

/// Handle `ffmpeg_settings_change` (blocking: shows a dialog and waits).
///
/// # Errors
///
/// Why nothing was changed, for the model to relay.
pub fn ai_change(req: &SettingsChangeRequest) -> Result<serde_json::Value, String> {
    let reason: String = req.reason.chars().filter(|c| !c.is_control()).take(300).collect();
    if reason.trim().is_empty() {
        return Err("give a short `reason`; it is shown to the user".into());
    }
    let requested = req
        .changes
        .iter()
        .map(|(k, v)| value_text(v).map(|v| (k.clone(), v)))
        .collect::<Result<Vec<_>, _>>()?;
    let path = settings_path().ok_or("no settings folder")?;
    let file = SettingsFile::load(&path)?;
    let (changes, mut next) = plan_changes(&file, &requested, true)?;
    let changes: Vec<Change> = changes.into_iter().filter(|c| c.old != c.new).collect();
    if changes.is_empty() {
        return Ok(
            serde_json::json!({ "applied": false, "note": "Those settings already have these values; nothing to change." }),
        );
    }
    let widens = changes.iter().any(|c| c.widens);
    if widens && !crate::totp::enrolled() {
        return Err(
            "this change widens what the AI can do, which needs approval with an authenticator code, but none is \
             set up. The user can make the change in a terminal (ffdsl-mcp config set ...), or enrol an \
             authenticator first (ffdsl-mcp config 2fa enroll)."
                .into(),
        );
    }
    if let Some(m) = req.minutes {
        if !(1..=1440).contains(&m) {
            return Err("minutes must be 1-1440".into());
        }
    }
    let now = now_secs();
    let lasts = match (req.minutes, widens && !req.permanent) {
        (Some(m), _) => Some(u64::from(m) * 60),
        (None, true) => Some(3600),
        (None, false) => None,
    };
    let lines = describe_changes(&changes);
    let how_long = match lasts {
        Some(s) => format!("For {} minutes, then it reverts automatically.", s / 60),
        None => "Until changed again.".into(),
    };
    let text = format!(
        "The AI using ffdsl asks to change these settings:\n\n{}\n\nReason given: \"{reason}\"\n{how_long}\n\n{}",
        lines.iter().map(|l| format!("•  {l}")).collect::<Vec<_>>().join("\n"),
        if widens {
            "This WIDENS what the AI can do. Approve only if you asked for it: type the 6-digit code from your authenticator app."
        } else {
            "Approve only if you asked for this."
        }
    );
    audit(
        &serde_json::json!({ "event": "requested", "by": "ai", "changes": changes, "reason": reason, "widens": widens }),
    );

    let via = match crate::dialog::ask("ffdsl: approve a settings change", &text, widens) {
        crate::dialog::Answer::Approved(code) => {
            if widens {
                crate::totp::check(code.as_deref().unwrap_or(""))?;
            }
            "confirmation window"
        }
        crate::dialog::Answer::Denied => {
            audit(&serde_json::json!({ "event": "denied", "by": "user", "changes": changes }));
            return Err("the user denied the change in the confirmation window; nothing was changed".into());
        }
        crate::dialog::Answer::TimedOut => {
            audit(&serde_json::json!({ "event": "timed_out", "changes": changes }));
            return Err("no answer in the confirmation window in time; nothing was changed".into());
        }
        crate::dialog::Answer::Unavailable(why) => {
            // Fall back to confirmation in the chat.
            if widens {
                let Some(code) = req.code.as_deref() else {
                    return Err(format!(
                        "No confirmation window could be shown ({why}). Show the user exactly this, then ask for the \
                         6-digit code from their authenticator app and repeat the call with `code`:\n\n{text}"
                    ));
                };
                crate::totp::check(code)?;
            } else if !req.user_confirmed {
                return Err(format!(
                    "No confirmation window could be shown ({why}). Show the user exactly this and ask for a yes; \
                     if they agree, repeat the call with `user_confirmed: true`:\n\n{text}"
                ));
            }
            "chat"
        }
    };

    let expires = lasts.map(|s| now + s);
    for c in &changes {
        next.set(c.name, c.new.as_deref(), expires);
    }
    next.save(&path)?;
    audit(&serde_json::json!({
        "event": "approved", "by": "user", "via": via, "changes": changes, "reason": reason,
        "expires": expires.map(iso),
    }));
    Ok(serde_json::json!({
        "applied": true,
        "changes": lines,
        "expires": expires.map(iso),
        "note": "In force from the next request; no restart needed.",
    }))
}

// --------------------------------------------------------- command line --

fn print_settings() {
    let path = settings_path();
    let file = path.as_deref().map(SettingsFile::load).transpose().unwrap_or_else(|e| {
        eprintln!("{e}");
        None
    });
    println!(
        "Settings file: {}",
        path.as_ref().map_or("(none)".into(), |p| p.display().to_string())
    );
    println!(
        "{:<28} {:<13} {:<12} {:<14} value",
        "setting", "tier", "source", "alias"
    );
    for e in effective(&file.unwrap_or_default()) {
        let alias = find_key(e.name).and_then(|k| k.aliases.first().copied()).unwrap_or("");
        let tier = match e.tier {
            Tier::Harmless => "harmless",
            Tier::Protected => "protected",
            Tier::TerminalOnly => "terminal",
        };
        println!(
            "{:<28} {:<13} {:<12} {:<14} {}{}",
            e.name,
            tier,
            e.source,
            alias,
            e.value.unwrap_or_else(|| "-".into()),
            e.expires.map(|t| format!("  (until {t})")).unwrap_or_default()
        );
    }
    println!(
        "\n2FA for AI-requested protected changes: {}",
        if crate::totp::enrolled() {
            "enrolled"
        } else {
            "not enrolled (ffdsl-mcp config 2fa enroll)"
        }
    );
}

fn terminal_change(requested: &[(String, Option<String>)]) -> Result<(), String> {
    let path = settings_path().ok_or("no settings folder: set FFDSL_SETTINGS")?;
    let file = SettingsFile::load(&path)?;
    let (changes, next) = plan_changes(&file, requested, false)?;
    next.save(&path)?;
    for line in describe_changes(&changes) {
        println!("{line}");
    }
    println!(
        "Saved to {}. A running server applies it on its next request.",
        path.display()
    );
    audit(&serde_json::json!({ "event": "changed", "by": "terminal", "changes": changes }));
    Ok(())
}

pub const CONFIG_HELP: &str = "ffdsl-mcp config:
  config                      show every setting, its value and where it comes from
  config set <name> <value>   change a setting (names or aliases, e.g. `config set whisper on`)
  config unset <name>         remove it from the file (back to the default)
  config path                 print the settings file's path
  config log                  show recent settings changes and AI requests
  config 2fa enroll           set up an authenticator app (needed for AI-requested protected changes)
  config 2fa status|disable";

/// `ffdsl-mcp config ...`.
pub fn cli(args: &[String]) -> i32 {
    let sub = args.first().map(String::as_str).unwrap_or("list");
    let result = match sub {
        "list" | "show" => {
            print_settings();
            Ok(())
        }
        "path" => {
            println!(
                "{}",
                settings_path().map_or("(none)".into(), |p| p.display().to_string())
            );
            Ok(())
        }
        "set" => match (args.get(1), args.get(2)) {
            (Some(k), Some(_)) => terminal_change(&[(k.clone(), Some(args[2..].join(" ")))]),
            _ => Err("usage: ffdsl-mcp config set <name> <value>".into()),
        },
        "unset" => match args.get(1) {
            Some(k) => terminal_change(&[(k.clone(), None)]),
            None => Err("usage: ffdsl-mcp config unset <name>".into()),
        },
        "log" => {
            match audit_path().map(fs::read_to_string) {
                Some(Ok(text)) => {
                    for line in text.lines().rev().take(30).collect::<Vec<_>>().into_iter().rev() {
                        println!("{line}");
                    }
                }
                _ => println!("(no settings changes recorded yet)"),
            }
            Ok(())
        }
        "2fa" => crate::totp::cli(&args[1..]),
        "help" | "--help" | "-h" => {
            println!("{CONFIG_HELP}");
            Ok(())
        }
        other => Err(format!("unknown config command {other:?}\n\n{CONFIG_HELP}")),
    };
    match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("ffdsl-mcp config: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_round_trip_and_expiry() {
        let text = "# comment\nFFDSL_ENABLE_WHISPER=1\nFFDSL_ALLOW_URLS=1\nFFDSL_ALLOW_URLS__EXPIRES=100\n\n";
        let f = SettingsFile::parse(text).unwrap();
        assert_eq!(f.values.len(), 2);
        assert_eq!(f.expires.get("FFDSL_ALLOW_URLS"), Some(&100));
        let active = f.active(99);
        assert!(active.contains_key("FFDSL_ALLOW_URLS"));
        let active = f.active(100);
        assert!(!active.contains_key("FFDSL_ALLOW_URLS") && active.contains_key("FFDSL_ENABLE_WHISPER"));
        assert_eq!(f.next_expiry(50), Some(100));
        assert_eq!(SettingsFile::parse(&f.render()).unwrap(), f);
        assert!(SettingsFile::parse("not a setting").is_err());
        assert!(SettingsFile::parse("lower=1").is_err());
    }

    #[test]
    fn set_clears_old_expiry() {
        let mut f = SettingsFile::default();
        f.set("FFDSL_ALLOW_URLS", Some("1"), Some(500));
        assert_eq!(f.expires.get("FFDSL_ALLOW_URLS"), Some(&500));
        f.set("FFDSL_ALLOW_URLS", Some("1"), None);
        assert!(f.expires.is_empty());
        f.set("FFDSL_ALLOW_URLS", None, None);
        assert!(f.values.is_empty());
    }

    #[test]
    fn names_aliases_and_values() {
        assert_eq!(find_key("whisper").unwrap().name, "FFDSL_ENABLE_WHISPER");
        assert_eq!(find_key("ffdsl_allow_urls").unwrap().name, "FFDSL_ALLOW_URLS");
        assert!(find_key("nope").is_none());
        let k = find_key("whisper").unwrap();
        assert_eq!(normalise(k, "On"), "1");
        assert_eq!(normalise(k, "disabled"), "0");
        // Every alias is unique.
        let mut all: Vec<&str> = KEYS.iter().flat_map(|k| k.aliases.iter().copied()).collect();
        let n = all.len();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), n);
    }

    #[test]
    fn widening_rules() {
        let urls = find_key("urls").unwrap();
        assert!(widens(urls, Some("0"), Some("1")));
        assert!(widens(urls, None, Some("1")));
        assert!(!widens(urls, Some("1"), Some("0")), "turning off is harmless");
        assert!(!widens(urls, Some("1"), None));
        let dirs = find_key("dirs").unwrap();
        let sep = if cfg!(windows) { ";" } else { ":" };
        let (a, b) = if cfg!(windows) {
            (r"C:\A", r"D:\B")
        } else {
            ("/a", "/b")
        };
        let both = format!("{a}{sep}{b}");
        assert!(!widens(dirs, Some(&both), Some(a)), "removing a folder narrows");
        assert!(widens(dirs, Some(a), Some(&both)), "adding a folder widens");
        assert!(widens(dirs, Some(&both), Some("")), "no folders = anywhere");
        assert!(widens(dirs, Some(&both), None));
        assert!(!widens(dirs, None, Some(a)), "restricting \"anywhere\" narrows");
        let whisper = find_key("whisper").unwrap();
        assert!(
            !widens(whisper, Some("0"), Some("1")),
            "harmless tier never needs the code"
        );
    }

    #[test]
    fn plans_check_tiers_and_validity() {
        let f = SettingsFile::default();
        let (changes, next) = plan_changes(&f, &[("whisper".into(), Some("on".into()))], true).unwrap();
        assert_eq!(changes[0].name, "FFDSL_ENABLE_WHISPER");
        assert!(!changes[0].widens);
        assert_eq!(next.values.get("FFDSL_ENABLE_WHISPER").map(String::as_str), Some("1"));
        let e = plan_changes(&f, &[("journal_dir".into(), Some("C:\\x".into()))], true).unwrap_err();
        assert!(e.contains("terminal"), "{e}");
        assert!(plan_changes(&f, &[("whisper_model".into(), Some("huge".into()))], true).is_err());
        assert!(plan_changes(&f, &[("bogus".into(), Some("1".into()))], true)
            .unwrap_err()
            .contains("known"));
        let (c, _) = plan_changes(&f, &[("urls".into(), Some("1".into()))], true).unwrap();
        assert!(c[0].widens);
        assert!(describe_changes(&c)[0].contains("Turn ON") && describe_changes(&c)[0].contains("widens"));
    }
}

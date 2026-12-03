//! Job records: a detailed, replayable account of every job that ran.
//!
//! Every executed job (`ffmpeg_run`, and a recipe with `execute: true`)
//! leaves a record, whether it succeeded or failed. Dry runs and refusals
//! that happen before ffmpeg starts (an existing output, a policy error)
//! leave none. The design borrows from reproducible-pipeline practice and
//! from C2PA / W3C PROV provenance:
//!
//! - **Replayable request.** The exact tool arguments are stored, so a job
//!   can be re-run as-is, or partly reused by applying an RFC 7396 JSON
//!   merge patch to them (`ffmpeg_replay_job`).
//! - **Exact execution.** The argv that ran (no shell), the ffmpeg and
//!   server versions, the host, and the policy in force.
//! - **Content-addressed files.** Every input and output is recorded with
//!   size, modification time, SHA-256 and a probe summary, so a later reader
//!   can tell whether a file is still the one this job used or made.
//! - **Lineage.** An input whose SHA-256 matches an earlier job's output is
//!   linked to that job (`derived_from_job`), like a C2PA ingredient or a
//!   PROV `wasDerivedFrom`. Following the links rebuilds a multi-step
//!   workflow such as "cut segments, then join them".
//! - **Append-only journal.** One JSON file per job plus an `index.jsonl`
//!   summary line per job, in the journal folder. A sidecar
//!   `<output>.ffdsl.json` next to the output keeps the account with the
//!   file when it is moved or shared.
//!
//! Recording never fails a job: if writing a record fails, the tool result
//! says so and the job's own result is unchanged.
//!
//! | Variable | Default | Effect |
//! |---|---|---|
//! | `FFDSL_JOURNAL` | on | `0` turns job records off entirely. |
//! | `FFDSL_JOURNAL_DIR` | `%LOCALAPPDATA%\ffdsl\jobs` (Windows), `$XDG_DATA_HOME/ffdsl/jobs` or `~/.local/share/ffdsl/jobs` | Where records and the index are kept. |
//! | `FFDSL_SIDECARS` | on | `0` stops writing `<output>.ffdsl.json` next to outputs. |
//! | `FFDSL_HASH_MAX_MB` | 4096 | Files larger than this are recorded without a SHA-256 (hashing costs time). `0` = never hash. |

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

use chrono::{DateTime, SecondsFormat, Utc};
use ffdsl::{MediaInfo, ProbeOptions, ProgressEvent};
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Identifies the record format. Bump on incompatible changes.
pub const SCHEMA: &str = "ffdsl.job/1";
/// The index file inside the journal folder.
const INDEX_FILE: &str = "index.jsonl";
/// Appended to an output path to name its sidecar.
pub const SIDECAR_SUFFIX: &str = ".ffdsl.json";
/// Most jobs a lineage walk collects.
const MAX_LINEAGE: usize = 200;
/// Longest `label` / `group`, and `notes`, in characters.
const MAX_LABEL: usize = 200;
const MAX_NOTES: usize = 4000;

/// Optional description of a job, supplied by the caller and stored in its
/// record. It never changes what ffmpeg does.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JobMeta {
    /// Short name for this step, e.g. "segment 3: slow motion".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Groups the jobs of one piece of work, e.g. "femba-showcase-v6", so
    /// they can be listed and reported together.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// Free-form notes: why this was done, what to change next time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

impl JobMeta {
    /// True if no field is set.
    pub fn is_empty(&self) -> bool {
        self.label.is_none() && self.group.is_none() && self.notes.is_none()
    }

    /// Check lengths and characters.
    ///
    /// # Errors
    ///
    /// A message naming the field.
    pub fn check(&self) -> Result<(), String> {
        for (field, value) in [("job.label", &self.label), ("job.group", &self.group)] {
            if let Some(v) = value {
                if v.chars().count() > MAX_LABEL || v.chars().any(char::is_control) {
                    return Err(format!("{field} must be one line of at most {MAX_LABEL} characters"));
                }
            }
        }
        if let Some(n) = &self.notes {
            if n.chars().count() > MAX_NOTES || n.chars().any(|c| c.is_control() && c != '\n' && c != '\t') {
                return Err(format!("job.notes must be at most {MAX_NOTES} characters of text"));
            }
        }
        Ok(())
    }
}

/// How a job ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    /// ffmpeg exited successfully.
    Succeeded,
    /// ffmpeg failed, timed out or could not start.
    Failed,
}

/// One input or output file as it was when the job finished.
#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
pub struct FileRecord {
    /// `main`, `append[0]`, `overlay`, `audio_track`, or `output`.
    pub role: String,
    /// The path (or URL) as given to ffmpeg.
    pub path: String,
    /// Whether the file existed when the record was written.
    pub exists: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    /// Last modification time (RFC 3339, UTC).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified: Option<String>,
    /// Lower-case hex SHA-256 of the contents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// Why there is no hash, if there isn't one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash_skipped: Option<String>,
    /// The earlier job whose output this input is (inputs only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub derived_from_job: Option<String>,
    /// ffprobe summary (container, duration, streams).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<MediaInfo>,
}

/// Software that ran the job.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct Software {
    /// `ffdsl-mcp` version.
    pub ffdsl_mcp: String,
    /// First line of `ffmpeg -version`, if it could be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ffmpeg: Option<String>,
    /// Operating system and architecture, e.g. "windows x86_64".
    pub platform: String,
}

/// The full account of one job.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct JobRecord {
    /// Always [`SCHEMA`].
    pub schema: String,
    /// Time-ordered unique id (UUID v7).
    pub id: String,
    /// The tool that ran, e.g. `ffmpeg_run`, `ffmpeg_gif`.
    pub tool: String,
    pub status: JobStatus,
    /// RFC 3339, UTC.
    pub started_at: String,
    pub finished_at: String,
    pub elapsed_secs: f64,
    /// Caller-supplied label, group and notes.
    #[serde(default, skip_serializing_if = "JobMeta::is_empty")]
    pub job: JobMeta,
    /// The job this one replayed, if it was started by `ffmpeg_replay_job`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replay_of: Option<String>,
    /// The tool arguments exactly as received (minus `job`). Pass them back
    /// to the same tool, or to `ffmpeg_replay_job`, to repeat the job.
    pub request: Value,
    /// The command, quoted for display.
    pub command: String,
    /// The exact argument vector, program first. No shell was involved.
    pub argv: Vec<String>,
    /// Output length the planner expected, in seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_output_duration_secs: Option<f64>,
    /// Planner notes and warnings shown at preview time.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    pub inputs: Vec<FileRecord>,
    pub outputs: Vec<FileRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    /// ffmpeg's final progress report.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_progress: Option<ProgressEvent>,
    /// The error, for a failed job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub software: Software,
    /// The server's path/URL/filter policy when the job ran.
    pub policy: String,
}

/// One line of `index.jsonl`: enough to list, search and link jobs
/// without opening every record.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct JobSummary {
    pub id: String,
    pub tool: String,
    pub status: JobStatus,
    pub finished_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replay_of: Option<String>,
    pub inputs: Vec<FileRef>,
    pub outputs: Vec<FileRef>,
}

/// A file in a [`JobSummary`].
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct FileRef {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

impl From<&FileRecord> for FileRef {
    fn from(f: &FileRecord) -> Self {
        Self {
            path: f.path.clone(),
            size_bytes: f.size_bytes,
            sha256: f.sha256.clone(),
        }
    }
}

impl JobRecord {
    /// The index line for this record.
    pub fn summary(&self) -> JobSummary {
        JobSummary {
            id: self.id.clone(),
            tool: self.tool.clone(),
            status: self.status,
            finished_at: self.finished_at.clone(),
            label: self.job.label.clone(),
            group: self.job.group.clone(),
            replay_of: self.replay_of.clone(),
            inputs: self.inputs.iter().map(FileRef::from).collect(),
            outputs: self.outputs.iter().map(FileRef::from).collect(),
        }
    }
}

/// Where a record was written; returned in tool results.
#[derive(Debug, Clone, Default, Serialize, JsonSchema)]
pub struct JobRef {
    /// The job id, for `ffmpeg_get_job` and `ffmpeg_replay_job`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The record file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub record: Option<String>,
    /// The sidecar next to the output.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sidecar: Option<String>,
    /// Inputs that came from earlier jobs, as "role <- job id".
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub derived_from: Vec<String>,
    /// Why recording failed or was partial, if it did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// What a finished job needs to be recorded. Built by the server before
/// the run; completed with the outcome.
#[derive(Debug, Clone)]
pub struct JobContext {
    pub tool: &'static str,
    pub request: Value,
    pub meta: JobMeta,
    pub replay_of: Option<String>,
    /// (role, path or URL, is local)
    pub inputs: Vec<(String, String, bool)>,
    pub outputs: Vec<PathBuf>,
    pub warnings: Vec<String>,
    pub expected_duration: Option<f64>,
    pub command: String,
    pub argv: Vec<String>,
}

/// How a run ended, as far as the record cares.
#[derive(Debug, Clone)]
pub struct Outcome {
    pub started: SystemTime,
    pub finished: SystemTime,
    pub elapsed_secs: f64,
    pub exit_code: Option<i32>,
    pub last_progress: Option<ProgressEvent>,
    pub error: Option<String>,
}

/// Journal settings, read once at startup.
#[derive(Debug, Clone, PartialEq)]
pub struct JournalSettings {
    /// `None` = recording off.
    pub dir: Option<PathBuf>,
    pub sidecars: bool,
    /// `None` = never hash.
    pub hash_max_bytes: Option<u64>,
}

fn parse_bool(name: &str, value: &OsString) -> Result<bool, String> {
    match value.to_string_lossy().trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" | "" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        other => Err(format!("{name}={other:?} is not a boolean (use 1/0, true/false)")),
    }
}

/// The platform's per-user data folder for ffdsl job records.
fn default_dir(get: &impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let nonempty = |k: &str| get(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = if cfg!(windows) {
        nonempty("LOCALAPPDATA").or_else(|| nonempty("USERPROFILE").map(|h| h.join("AppData").join("Local")))
    } else {
        nonempty("XDG_DATA_HOME").or_else(|| nonempty("HOME").map(|h| h.join(".local").join("share")))
    }?;
    Some(base.join("ffdsl").join("jobs"))
}

impl JournalSettings {
    /// Read from the process environment.
    ///
    /// # Errors
    ///
    /// A message naming the invalid variable.
    pub fn from_env() -> Result<Self, String> {
        Self::from_lookup(crate::settings::lookup())
    }

    /// Read from any variable lookup (used by tests).
    ///
    /// # Errors
    ///
    /// A message naming the invalid variable.
    pub fn from_lookup(get: impl Fn(&str) -> Option<OsString>) -> Result<Self, String> {
        let enabled = match get("FFDSL_JOURNAL") {
            Some(v) => parse_bool("FFDSL_JOURNAL", &v)?,
            None => true,
        };
        let dir =
            if !enabled {
                None
            } else if let Some(d) = get("FFDSL_JOURNAL_DIR").filter(|v| !v.is_empty()) {
                let d = PathBuf::from(d);
                if !d.is_absolute() {
                    return Err(format!("FFDSL_JOURNAL_DIR: {} is not an absolute path", d.display()));
                }
                Some(d)
            } else {
                Some(default_dir(&get).ok_or(
                    "FFDSL_JOURNAL_DIR is not set and no user data folder was found; set it or FFDSL_JOURNAL=0",
                )?)
            };
        let sidecars = match get("FFDSL_SIDECARS") {
            Some(v) => parse_bool("FFDSL_SIDECARS", &v)?,
            None => true,
        };
        let hash_max_bytes = match get("FFDSL_HASH_MAX_MB") {
            Some(v) => {
                let text = v.to_string_lossy();
                let mb: u64 = text
                    .trim()
                    .parse()
                    .map_err(|_| format!("FFDSL_HASH_MAX_MB={text:?} is not a whole number"))?;
                (mb > 0).then(|| mb.saturating_mul(1024 * 1024))
            }
            None => Some(4096 * 1024 * 1024),
        };
        Ok(Self {
            dir,
            sidecars,
            hash_max_bytes,
        })
    }

    /// Summary for the startup log and server instructions.
    pub fn describe(&self) -> String {
        match &self.dir {
            None => "job records: off".into(),
            Some(d) => format!(
                "job records: {} (sidecars {})",
                d.display(),
                if self.sidecars { "on" } else { "off" }
            ),
        }
    }
}

/// The job journal.
#[derive(Debug)]
pub struct Journal {
    pub settings: JournalSettings,
    /// Serialises index appends (jobs can finish concurrently).
    index_lock: Mutex<()>,
}

fn rfc3339(t: SystemTime) -> String {
    DateTime::<Utc>::from(t).to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// SHA-256 of a file, streamed.
///
/// # Errors
///
/// The I/O error.
pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// First line of `ffmpeg -version`, read once.
fn ffmpeg_version() -> Option<String> {
    static VERSION: OnceLock<Option<String>> = OnceLock::new();
    VERSION
        .get_or_init(|| {
            let mut command = std::process::Command::new(ffdsl::FFMPEG);
            command.arg("-version");
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                command.creation_flags(CREATE_NO_WINDOW);
            }
            let out = command.output().ok()?;
            String::from_utf8_lossy(&out.stdout).lines().next().map(str::to_string)
        })
        .clone()
}

/// Validate a job id (it becomes a file name).
///
/// # Errors
///
/// A message if it isn't a UUID.
pub fn check_id(id: &str) -> Result<String, String> {
    uuid::Uuid::parse_str(id.trim())
        .map(|u| u.hyphenated().to_string())
        .map_err(|_| format!("{id:?} is not a job id (expected a UUID like 01923f5e-...)"))
}

/// Drop unset fields from a serialized value: `null`, `[]` and `{}`, and
/// with `drop_false` also `false` (recursively).
pub fn compact(value: &mut Value, drop_false: bool) {
    let unset = |v: &Value| match v {
        Value::Null => true,
        Value::Bool(b) => drop_false && !b,
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.is_empty(),
        _ => false,
    };
    match value {
        Value::Object(map) => {
            for v in map.values_mut() {
                compact(v, drop_false);
            }
            map.retain(|_, v| !unset(v));
        }
        Value::Array(items) => items.iter_mut().for_each(|v| compact(v, drop_false)),
        _ => {}
    }
}

/// `req` as JSON showing only what was set. Unset fields are dropped only
/// if the result still deserializes to exactly the same request (a `false`
/// can be meaningful where the default is `true`, e.g. `text[].background`).
pub fn compact_request<T: Serialize + DeserializeOwned>(req: &T) -> Value {
    let Ok(full) = serde_json::to_value(req) else {
        return Value::Null;
    };
    let mut lean = full.clone();
    compact(&mut lean, true);
    let same = serde_json::from_value::<T>(lean.clone())
        .ok()
        .and_then(|back| serde_json::to_value(back).ok())
        .is_some_and(|back| back == full);
    if same {
        lean
    } else {
        let mut safe = full;
        compact(&mut safe, false);
        safe
    }
}

/// Apply an RFC 7396 JSON merge patch to `target`: objects merge key by
/// key, `null` deletes a key, anything else replaces.
pub fn merge_patch(target: &mut Value, patch: &Value) {
    let Value::Object(patch) = patch else {
        *target = patch.clone();
        return;
    };
    if !target.is_object() {
        *target = Value::Object(serde_json::Map::new());
    }
    let map = target.as_object_mut().expect("just made an object");
    for (key, value) in patch {
        if value.is_null() {
            map.remove(key);
        } else {
            merge_patch(map.entry(key.clone()).or_insert(Value::Null), value);
        }
    }
}

impl Journal {
    pub fn new(settings: JournalSettings) -> Self {
        Self {
            settings,
            index_lock: Mutex::new(()),
        }
    }

    /// True if jobs are recorded.
    pub fn enabled(&self) -> bool {
        self.settings.dir.is_some()
    }

    fn dir(&self) -> Result<&Path, String> {
        self.settings
            .dir
            .as_deref()
            .ok_or_else(|| "job records are off on this server (FFDSL_JOURNAL=0)".to_string())
    }

    fn record_path(&self, id: &str) -> Result<PathBuf, String> {
        Ok(self.dir()?.join(format!("{}.json", check_id(id)?)))
    }

    /// Describe one file. Blocking (hashes and probes).
    fn file_record(&self, role: &str, path: &str, local: bool, probe: &ProbeOptions) -> FileRecord {
        let mut rec = FileRecord {
            role: role.to_string(),
            path: path.to_string(),
            ..FileRecord::default()
        };
        if !local {
            rec.exists = true;
            rec.hash_skipped = Some("URL input".into());
            return rec;
        }
        let p = Path::new(path);
        let Ok(meta) = fs::metadata(p) else {
            return rec;
        };
        rec.exists = meta.is_file();
        rec.size_bytes = Some(meta.len());
        rec.modified = meta.modified().ok().map(rfc3339);
        match self.settings.hash_max_bytes {
            Some(max) if meta.len() <= max => match sha256_file(p) {
                Ok(h) => rec.sha256 = Some(h),
                Err(e) => rec.hash_skipped = Some(format!("could not read: {e}")),
            },
            Some(max) => {
                rec.hash_skipped = Some(format!("larger than FFDSL_HASH_MAX_MB ({} MB)", max / (1024 * 1024)));
            }
            None => rec.hash_skipped = Some("hashing disabled (FFDSL_HASH_MAX_MB=0)".into()),
        }
        rec.media = ffdsl::probe_blocking(p, probe).ok();
        rec
    }

    /// Every summary in the index, oldest first. Unreadable lines are
    /// skipped.
    pub fn summaries(&self) -> Result<Vec<JobSummary>, String> {
        let path = self.dir()?.join(INDEX_FILE);
        let file = match File::open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(format!("could not read {}: {e}", path.display())),
        };
        Ok(BufReader::new(file)
            .lines()
            .map_while(Result::ok)
            .filter_map(|line| serde_json::from_str(&line).ok())
            .collect())
    }

    /// The newest earlier job that produced `input` (matched by SHA-256, or
    /// by path and size when there is no hash).
    fn producer_of(summaries: &[JobSummary], input: &FileRecord) -> Option<String> {
        summaries.iter().rev().find_map(|s| {
            let hit = s.outputs.iter().any(|o| match (&input.sha256, &o.sha256) {
                (Some(a), Some(b)) => a == b,
                _ => o.path == input.path && o.size_bytes.is_some() && o.size_bytes == input.size_bytes,
            });
            (hit && s.status == JobStatus::Succeeded).then(|| s.id.clone())
        })
    }

    /// Write the record for a finished job. Blocking; call it from
    /// `spawn_blocking`. Never fails: problems are reported in the result.
    pub fn record(&self, ctx: JobContext, outcome: Outcome, policy: String, probe: &ProbeOptions) -> JobRef {
        let Some(dir) = self.settings.dir.clone() else {
            return JobRef::default();
        };
        let id = uuid::Uuid::now_v7().hyphenated().to_string();
        let summaries = self.summaries().unwrap_or_default();

        let inputs: Vec<FileRecord> = ctx
            .inputs
            .iter()
            .map(|(role, path, local)| {
                let mut rec = self.file_record(role, path, *local, probe);
                rec.derived_from_job = Self::producer_of(&summaries, &rec);
                rec
            })
            .collect();
        let outputs: Vec<FileRecord> = ctx
            .outputs
            .iter()
            .map(|p| self.file_record("output", &p.to_string_lossy(), true, probe))
            .collect();

        let mut request = ctx.request;
        if let Value::Object(map) = &mut request {
            map.remove("job");
        }
        let record = JobRecord {
            schema: SCHEMA.into(),
            id: id.clone(),
            tool: ctx.tool.into(),
            status: if outcome.error.is_none() {
                JobStatus::Succeeded
            } else {
                JobStatus::Failed
            },
            started_at: rfc3339(outcome.started),
            finished_at: rfc3339(outcome.finished),
            elapsed_secs: outcome.elapsed_secs,
            job: ctx.meta,
            replay_of: ctx.replay_of,
            request,
            command: ctx.command,
            argv: ctx.argv,
            expected_output_duration_secs: ctx.expected_duration,
            warnings: ctx.warnings,
            inputs,
            outputs,
            exit_code: outcome.exit_code,
            last_progress: outcome.last_progress,
            error: outcome.error,
            software: Software {
                ffdsl_mcp: env!("CARGO_PKG_VERSION").into(),
                ffmpeg: ffmpeg_version(),
                platform: format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
            },
            policy,
        };

        let mut result = JobRef {
            id: Some(id.clone()),
            derived_from: record
                .inputs
                .iter()
                .filter_map(|i| i.derived_from_job.as_ref().map(|j| format!("{} <- {j}", i.role)))
                .collect(),
            ..JobRef::default()
        };
        let mut problems = Vec::new();

        match self.write_record(&dir, &record) {
            Ok(path) => result.record = Some(path.display().to_string()),
            Err(e) => {
                // Without the record there is nothing to index or link to.
                result.error = Some(e);
                return result;
            }
        }
        if let Err(e) = self.append_index(&dir, &record.summary()) {
            problems.push(e);
        }
        if self.settings.sidecars && record.status == JobStatus::Succeeded {
            if let Some(out) = record.outputs.iter().find(|o| o.exists) {
                let sidecar = PathBuf::from(format!("{}{SIDECAR_SUFFIX}", out.path));
                match write_json(&sidecar, &record) {
                    Ok(()) => result.sidecar = Some(sidecar.display().to_string()),
                    Err(e) => problems.push(format!("sidecar {}: {e}", sidecar.display())),
                }
            }
        }
        if !problems.is_empty() {
            result.error = Some(problems.join("; "));
        }
        result
    }

    fn write_record(&self, dir: &Path, record: &JobRecord) -> Result<PathBuf, String> {
        fs::create_dir_all(dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
        let path = dir.join(format!("{}.json", record.id));
        write_json(&path, record).map_err(|e| format!("could not write {}: {e}", path.display()))?;
        Ok(path)
    }

    fn append_index(&self, dir: &Path, summary: &JobSummary) -> Result<(), String> {
        let mut line = serde_json::to_string(summary).map_err(|e| e.to_string())?;
        line.push('\n');
        let path = dir.join(INDEX_FILE);
        let _guard = self
            .index_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .and_then(|mut f| f.write_all(line.as_bytes()))
            .map_err(|e| format!("could not append to {}: {e}", path.display()))
    }

    /// Load one record.
    ///
    /// # Errors
    ///
    /// A message if the id is invalid or the record is missing/unreadable.
    pub fn load(&self, id: &str) -> Result<JobRecord, String> {
        let path = self.record_path(id)?;
        let text = fs::read_to_string(&path).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => format!(
                "no job {id} in {}",
                self.dir().map(|d| d.display().to_string()).unwrap_or_default()
            ),
            _ => format!("could not read {}: {e}", path.display()),
        })?;
        serde_json::from_str(&text).map_err(|e| format!("{} is not a valid job record: {e}", path.display()))
    }

    /// The newest job that wrote `output` (a path).
    ///
    /// # Errors
    ///
    /// A message if none did.
    pub fn find_by_output(&self, output: &str) -> Result<JobRecord, String> {
        let want = normalise(output);
        let found = self
            .summaries()?
            .into_iter()
            .rev()
            .find(|s| s.outputs.iter().any(|o| normalise(&o.path) == want))
            .ok_or_else(|| format!("no recorded job wrote {output}"))?;
        self.load(&found.id)
    }

    /// `record` and every job it derives from, oldest first.
    pub fn lineage(&self, record: JobRecord) -> Vec<JobRecord> {
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        let mut stack = vec![record];
        while let Some(rec) = stack.pop() {
            if !seen.insert(rec.id.clone()) || out.len() >= MAX_LINEAGE {
                continue;
            }
            for input in &rec.inputs {
                if let Some(parent) = &input.derived_from_job {
                    if !seen.contains(parent) {
                        if let Ok(p) = self.load(parent) {
                            stack.push(p);
                        }
                    }
                }
            }
            out.push(rec);
        }
        out.sort_by(|a, b| a.started_at.cmp(&b.started_at).then(a.id.cmp(&b.id)));
        out
    }
}

/// Compare paths case-insensitively on Windows, with one separator style.
fn normalise(path: &str) -> String {
    let p = path.replace('/', "\\");
    if cfg!(windows) {
        p.to_lowercase()
    } else {
        path.to_string()
    }
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    let text = serde_json::to_string_pretty(value).map_err(std::io::Error::other)?;
    // Write to a temporary name, then rename, so a reader never sees half
    // a record.
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, text)?;
    fs::rename(&tmp, path)
}

/// Filter summaries for `ffmpeg_list_jobs`, newest first.
pub fn filter_summaries(
    summaries: Vec<JobSummary>,
    query: Option<&str>,
    group: Option<&str>,
    status: Option<JobStatus>,
    limit: usize,
) -> Vec<JobSummary> {
    let query = query.map(str::to_lowercase);
    summaries
        .into_iter()
        .rev()
        .filter(|s| group.is_none_or(|g| s.group.as_deref() == Some(g)))
        .filter(|s| status.is_none_or(|st| s.status == st))
        .filter(|s| {
            query.as_deref().is_none_or(|q| {
                let hay = [
                    Some(s.id.as_str()),
                    Some(s.tool.as_str()),
                    s.label.as_deref(),
                    s.group.as_deref(),
                ]
                .into_iter()
                .flatten()
                .map(str::to_string)
                .chain(s.inputs.iter().chain(&s.outputs).map(|f| f.path.clone()))
                .collect::<Vec<_>>()
                .join("\n")
                .to_lowercase();
                hay.contains(q)
            })
        })
        .take(limit)
        .collect()
}

// ------------------------------------------------------------ markdown --

fn fmt_secs(s: f64) -> String {
    if s >= 60.0 {
        format!("{}:{:04.1}", (s / 60.0).floor() as u64, s % 60.0)
    } else {
        format!("{s:.1} s")
    }
}

fn fmt_size(bytes: u64) -> String {
    let mb = bytes as f64 / 1_000_000.0;
    if mb >= 1.0 {
        format!("{mb:.1} MB")
    } else {
        format!("{:.0} kB", bytes as f64 / 1000.0)
    }
}

/// "1920×1080 h264 24/1 · aac 44100 Hz 2 ch · 57.5 s"
fn fmt_media(m: &MediaInfo) -> String {
    let mut parts: Vec<String> = m
        .streams
        .iter()
        .map(|s| match s.codec_type.as_deref() {
            Some("video") => format!(
                "{}×{} {} {}",
                s.width.unwrap_or(0),
                s.height.unwrap_or(0),
                s.codec_name.as_deref().unwrap_or("?"),
                s.avg_frame_rate.as_deref().unwrap_or("")
            )
            .trim_end()
            .to_string(),
            Some("audio") => format!(
                "{} {} Hz {} ch",
                s.codec_name.as_deref().unwrap_or("?"),
                s.sample_rate.unwrap_or(0),
                s.channels.unwrap_or(0)
            ),
            other => other.unwrap_or("stream").to_string(),
        })
        .collect();
    if let Some(d) = m.duration_secs {
        parts.push(fmt_secs(d));
    }
    parts.join(" · ")
}

fn file_line(f: &FileRecord, ids: &std::collections::HashMap<&str, usize>) -> String {
    let mut line = format!("- **{}** `{}`", f.role, f.path);
    let mut facts = Vec::new();
    if let Some(m) = &f.media {
        facts.push(fmt_media(m));
    }
    if let Some(s) = f.size_bytes {
        facts.push(fmt_size(s));
    }
    if let Some(h) = &f.sha256 {
        facts.push(format!("sha256 `{}…`", &h[..h.len().min(12)]));
    }
    if !f.exists {
        facts.push("missing".into());
    }
    if !facts.is_empty() {
        line.push_str(&format!(" ({})", facts.join(", ")));
    }
    if let Some(parent) = &f.derived_from_job {
        match ids.get(parent.as_str()) {
            Some(step) => line.push_str(&format!(", made by step {step}")),
            None => line.push_str(&format!(", made by job `{parent}`")),
        }
    }
    line
}

/// A readable report of `records` (oldest first): what was done, to which
/// files, with which software, and the request to repeat each step.
pub fn render_markdown(records: &[JobRecord]) -> String {
    let ids: std::collections::HashMap<&str, usize> = records
        .iter()
        .enumerate()
        .map(|(i, r)| (r.id.as_str(), i + 1))
        .collect();
    let mut md = String::new();
    let last = records.last();
    let title = last
        .and_then(|r| r.job.group.clone().or_else(|| r.job.label.clone()))
        .unwrap_or_else(|| "ffdsl job report".into());
    md.push_str(&format!("# {title}\n\n"));
    if let Some(last) = last {
        md.push_str(&format!(
            "{} step{} · finished {} · ffdsl-mcp {}{}\n\n",
            records.len(),
            if records.len() == 1 { "" } else { "s" },
            last.finished_at,
            last.software.ffdsl_mcp,
            last.software
                .ffmpeg
                .as_deref()
                .map(|v| format!(" · {v}"))
                .unwrap_or_default()
        ));
    }

    if records.len() > 1 {
        md.push_str("| Step | Tool | Label | Status | Output | Time |\n|---|---|---|---|---|---|\n");
        for (i, r) in records.iter().enumerate() {
            let out = r.outputs.first().map(|o| o.path.as_str()).unwrap_or("");
            md.push_str(&format!(
                "| {} | `{}` | {} | {:?} | `{}` | {:.1} s |\n",
                i + 1,
                r.tool,
                r.job.label.as_deref().unwrap_or("").replace('|', "\\|"),
                r.status,
                out,
                r.elapsed_secs
            ));
        }
        md.push('\n');
    }

    for (i, r) in records.iter().enumerate() {
        md.push_str(&format!(
            "## Step {}: {}\n\n",
            i + 1,
            r.job.label.as_deref().unwrap_or(&r.tool)
        ));
        md.push_str(&format!(
            "Job `{}` · `{}` · {:?} · {} → {} ({:.1} s)\n\n",
            r.id, r.tool, r.status, r.started_at, r.finished_at, r.elapsed_secs
        ));
        if let Some(n) = &r.job.notes {
            md.push_str(&format!("> {}\n\n", n.replace('\n', "\n> ")));
        }
        if let Some(src) = &r.replay_of {
            md.push_str(&format!("Replay of job `{src}`.\n\n"));
        }
        md.push_str("**Inputs**\n\n");
        for f in &r.inputs {
            md.push_str(&file_line(f, &ids));
            md.push('\n');
        }
        md.push_str("\n**Outputs**\n\n");
        for f in &r.outputs {
            md.push_str(&file_line(f, &ids));
            md.push('\n');
        }
        md.push('\n');
        if let Some(effects) = r.request.get("effects").filter(|e| !e.is_null()) {
            md.push_str(&format!("**Effects**\n\n```json\n{}\n```\n\n", pretty(effects)));
        }
        if !r.warnings.is_empty() {
            md.push_str("**Notes from the planner**\n\n");
            for w in &r.warnings {
                md.push_str(&format!("- {w}\n"));
            }
            md.push('\n');
        }
        if let Some(e) = &r.error {
            md.push_str(&format!("**Error**\n\n```text\n{e}\n```\n\n"));
        }
        md.push_str(&format!("**Command**\n\n```text\n{}\n```\n\n", r.command));
        md.push_str(&format!(
            "**Repeat it:** call `{}` with these arguments, or `ffmpeg_replay_job` with `id: \"{}\"` and a `changes` patch.\n\n```json\n{}\n```\n\n",
            r.tool,
            r.id,
            pretty(&r.request)
        ));
    }
    md
}

fn pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn vars(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let owned: Vec<(String, OsString)> = pairs.iter().map(|(k, v)| (k.to_string(), OsString::from(v))).collect();
        move |key| owned.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ffdsl-jobs-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn journal(dir: &Path) -> Journal {
        Journal::new(JournalSettings {
            dir: Some(dir.join("jobs")),
            sidecars: true,
            hash_max_bytes: Some(1 << 20),
        })
    }

    fn outcome(error: Option<&str>) -> Outcome {
        let now = SystemTime::now();
        Outcome {
            started: now,
            finished: now,
            elapsed_secs: 0.5,
            exit_code: error.is_none().then_some(0),
            last_progress: None,
            error: error.map(str::to_string),
        }
    }

    fn ctx(input: &Path, output: &Path, label: &str) -> JobContext {
        JobContext {
            tool: "ffmpeg_run",
            request: json!({
                "input": input, "output": output,
                "effects": { "vignette": true },
                "job": { "label": label }
            }),
            meta: JobMeta {
                label: Some(label.into()),
                group: Some("g".into()),
                notes: None,
            },
            replay_of: None,
            inputs: vec![("main".into(), input.to_string_lossy().into(), true)],
            outputs: vec![output.to_path_buf()],
            warnings: vec![],
            expected_duration: Some(1.0),
            command: "ffmpeg ...".into(),
            argv: vec!["ffmpeg".into()],
        }
    }

    #[test]
    fn settings_parse() {
        let s = JournalSettings::from_lookup(vars(&[("LOCALAPPDATA", "C:\\x"), ("HOME", "/h")])).unwrap();
        assert!(s.dir.is_some() && s.sidecars);
        assert_eq!(s.hash_max_bytes, Some(4096 * 1024 * 1024));
        let off = JournalSettings::from_lookup(vars(&[("FFDSL_JOURNAL", "0")])).unwrap();
        assert_eq!(off.dir, None);
        let abs = if cfg!(windows) { "C:\\j" } else { "/j" };
        let s = JournalSettings::from_lookup(vars(&[
            ("FFDSL_JOURNAL_DIR", abs),
            ("FFDSL_SIDECARS", "off"),
            ("FFDSL_HASH_MAX_MB", "0"),
        ]))
        .unwrap();
        assert_eq!(s.dir, Some(PathBuf::from(abs)));
        assert!(!s.sidecars);
        assert_eq!(s.hash_max_bytes, None);
        assert!(JournalSettings::from_lookup(vars(&[("FFDSL_JOURNAL_DIR", "rel")])).is_err());
        assert!(JournalSettings::from_lookup(vars(&[("FFDSL_HASH_MAX_MB", "lots")])).is_err());
    }

    #[test]
    fn merge_patch_follows_rfc_7396() {
        let mut v = json!({ "a": 1, "effects": { "fit": { "width": 1920, "height": 1080 }, "vignette": true } });
        merge_patch(
            &mut v,
            &json!({ "a": null, "b": [1], "effects": { "fit": { "width": 1080 }, "vignette": null } }),
        );
        assert_eq!(
            v,
            json!({ "b": [1], "effects": { "fit": { "width": 1080, "height": 1080 } } })
        );
    }

    #[test]
    fn compact_keeps_the_request_equivalent() {
        use ffdsl::effects::Effects;
        #[derive(Serialize, Deserialize)]
        struct Req {
            input: String,
            #[serde(default)]
            crf: Option<u8>,
            #[serde(default)]
            overwrite: bool,
            #[serde(default)]
            append: Vec<String>,
            #[serde(default)]
            effects: Option<Effects>,
        }
        let parse = |v: Value| serde_json::from_value::<Req>(v).unwrap();
        let lean = compact_request(&parse(json!({
            "input": "a", "effects": { "look": "sepia", "text": [{ "text": "Hi" }] }
        })));
        assert_eq!(
            lean,
            json!({ "input": "a", "effects": { "look": "sepia", "text": [{ "text": "Hi", "position": "bottom" }] } })
        );

        // background=false differs from its default (true), so it must stay.
        let req = parse(json!({ "input": "a", "effects": { "text": [{ "text": "Hi", "background": false }] } }));
        let kept = compact_request(&req);
        assert_eq!(kept["effects"]["text"][0]["background"], json!(false));
        assert_eq!(
            serde_json::to_value(parse(kept)).unwrap(),
            serde_json::to_value(&req).unwrap()
        );
    }

    #[test]
    fn real_requests_are_compacted() {
        let req: crate::tools::PipelineRequest = serde_json::from_value(json!({
            "input": "/a.mp4", "output": "/b.mp4", "video_codec": "libx264",
            "effects": { "look": "sepia", "speed": 2 }
        }))
        .unwrap();
        assert_eq!(
            compact_request(&req),
            json!({
                "input": "/a.mp4", "output": "/b.mp4", "video_codec": "libx264",
                "effects": { "look": "sepia", "speed": 2.0 }
            })
        );
    }

    #[test]
    fn ids_are_validated() {
        assert!(check_id("../../etc/passwd").is_err());
        let id = uuid::Uuid::now_v7().to_string();
        assert_eq!(check_id(&id.to_uppercase()).unwrap(), id);
    }

    #[test]
    fn records_link_into_a_lineage_and_render() {
        let dir = temp("lineage");
        let j = journal(&dir);
        let src = dir.join("src.mp4");
        let mid = dir.join("mid.mp4");
        let fin = dir.join("final.mp4");
        fs::write(&src, b"source").unwrap();

        fs::write(&mid, b"middle").unwrap();
        let r1 = j.record(
            ctx(&src, &mid, "cut"),
            outcome(None),
            "policy".into(),
            &ProbeOptions::default(),
        );
        assert!(r1.error.is_none(), "{:?}", r1.error);
        assert!(r1.derived_from.is_empty());
        assert!(Path::new(r1.sidecar.as_ref().unwrap()).exists());

        fs::write(&fin, b"final").unwrap();
        let r2 = j.record(
            ctx(&mid, &fin, "join"),
            outcome(None),
            "policy".into(),
            &ProbeOptions::default(),
        );
        let id1 = r1.id.clone().unwrap();
        assert_eq!(r2.derived_from, vec![format!("main <- {id1}")]);

        // A failed job is recorded but gets no sidecar.
        let r3 = j.record(
            ctx(&src, &dir.join("x.mp4"), "bad"),
            outcome(Some("boom")),
            "p".into(),
            &ProbeOptions::default(),
        );
        assert!(r3.sidecar.is_none());
        let failed = j.load(r3.id.as_ref().unwrap()).unwrap();
        assert_eq!(failed.status, JobStatus::Failed);
        assert_eq!(failed.error.as_deref(), Some("boom"));

        let rec2 = j.find_by_output(&fin.to_string_lossy()).unwrap();
        assert_eq!(Some(rec2.id.clone()), r2.id);
        assert!(rec2.request.get("job").is_none(), "job meta is stored separately");
        assert_eq!(
            rec2.inputs[0].sha256.as_deref(),
            Some(sha256_file(&mid).unwrap().as_str())
        );

        let chain = j.lineage(rec2);
        assert_eq!(
            chain.iter().map(|r| r.job.label.clone().unwrap()).collect::<Vec<_>>(),
            ["cut", "join"]
        );
        let md = render_markdown(&chain);
        assert!(md.contains("## Step 2: join") && md.contains("made by step 1"), "{md}");
        assert!(md.contains("\"vignette\": true"));

        let all = j.summaries().unwrap();
        assert_eq!(all.len(), 3);
        let listed = filter_summaries(all.clone(), Some("JOIN"), None, None, 10);
        assert_eq!(listed.len(), 1);
        assert_eq!(
            filter_summaries(all.clone(), None, None, Some(JobStatus::Failed), 10).len(),
            1
        );
        assert_eq!(filter_summaries(all, None, Some("g"), None, 2).len(), 2);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn meta_is_checked() {
        assert!(JobMeta {
            label: Some("a\nb".into()),
            ..JobMeta::default()
        }
        .check()
        .is_err());
        assert!(JobMeta {
            notes: Some("line 1\nline 2".into()),
            ..JobMeta::default()
        }
        .check()
        .is_ok());
        assert!(JobMeta {
            group: Some("x".repeat(201)),
            ..JobMeta::default()
        }
        .check()
        .is_err());
    }
}

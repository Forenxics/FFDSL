//! The top-level [`Pipeline`] builder: inputs and outputs that lower to a
//! full ffmpeg argument vector.
//!
//! Dependency-free on purpose, so it can be tested without the rest of the
//! crate's dependencies.

use std::path::PathBuf;

use crate::input::Input;
use crate::output::Output;
use crate::quote::render_command;

/// The program name used to run pipelines (resolved via `PATH`).
pub const FFMPEG: &str = "ffmpeg";

/// Flags ffdsl always adds when it *runs* a pipeline, ahead of the
/// pipeline's own arguments:
///
/// - `-hide_banner`, `-loglevel warning`: keep stderr to warnings and errors,
///   so the error tail is useful.
/// - `-nostdin`: never read from stdin. Together with the runner's null
///   stdin, this makes the interactive prompts that used to hang runs
///   impossible (audit H1).
/// - `-nostats -progress pipe:1`: machine-readable progress on stdout
///   instead of the human stats line on stderr.
pub const RUNTIME_FLAGS: &[&str] = &[
    "-hide_banner",
    "-nostdin",
    "-nostats",
    "-loglevel",
    "warning",
    "-progress",
    "pipe:1",
];

/// True if ffmpeg would treat `path` as a plain local file, as opposed to
/// stdin/stdout (`-`) or a protocol (`https://…`, `pipe:1`, `concat:…`,
/// `file:…`, `subfile,…`).
///
/// This mirrors ffmpeg's own `url_find_protocol` (libavformat/avio.c): the
/// longest prefix of scheme characters (`[A-Za-z0-9+.-]`) followed by `:` is
/// a protocol, except for DOS drive letters (`C:`); `subfile,` is
/// special-cased.
pub fn is_local_path(path: &str) -> bool {
    if path == "-" || path.starts_with("subfile,") {
        return false;
    }
    let bytes = path.as_bytes();
    let scheme_len = bytes
        .iter()
        .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
        .count();
    let is_dos_drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    bytes.get(scheme_len) != Some(&b':') || is_dos_drive
}

/// The filesystem path ffmpeg would write for an output string, if any:
/// the path itself for plain local paths, or the remainder of a `file:`
/// URL. `None` for other protocols and `-`.
fn local_fs_path(path: &str) -> Option<PathBuf> {
    if is_local_path(path) {
        Some(PathBuf::from(path))
    } else {
        path.strip_prefix("file:").map(PathBuf::from)
    }
}

/// A complete ffmpeg invocation: global options, one or more inputs, and one
/// or more outputs.
///
/// `Pipeline` doesn't check whether codecs, filters or maps make sense;
/// ffmpeg does that at run time. What it does guarantee:
/// - The argument order is correct: per-input options before their `-i`,
///   and output options before their path.
/// - Existing files are never overwritten unless overwriting was requested
///   (checked before ffmpeg starts, not left to ffmpeg's prompt).
#[derive(Debug, Clone, Default)]
pub struct Pipeline {
    global_args: Vec<String>,
    inputs: Vec<Input>,
    outputs: Vec<Output>,
    overwrite: bool,
    env: Vec<(String, String)>,
}

impl Pipeline {
    /// Start an empty pipeline.
    pub fn new() -> Self {
        Self::default()
    }

    /// Add an input.
    #[must_use]
    pub fn input(mut self, input: Input) -> Self {
        self.inputs.push(input);
        self
    }

    /// Add an output.
    #[must_use]
    pub fn output(mut self, output: Output) -> Self {
        self.outputs.push(output);
        self
    }

    /// Allow overwriting **every** output that already exists. To allow it
    /// for a single output only, use [`Output::overwrite`].
    #[must_use]
    pub fn overwrite(mut self, overwrite: bool) -> Self {
        self.overwrite = overwrite;
        self
    }

    /// Escape hatch: append an arbitrary global flag (and optional value,
    /// pass `""` for none) before any input, e.g. `.global_arg("-threads", "4")`.
    #[must_use]
    pub fn global_arg(mut self, flag: impl Into<String>, value: impl Into<String>) -> Self {
        self.global_args.push(flag.into());
        let value = value.into();
        if !value.is_empty() {
            self.global_args.push(value);
        }
        self
    }

    /// Set an environment variable for the ffmpeg process, e.g.
    /// `FREI0R_PATH` so plugin filters load from a known folder. Setting the
    /// same name again replaces the earlier value.
    #[must_use]
    pub fn env(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        let name = name.into();
        self.env.retain(|(k, _)| *k != name);
        self.env.push((name, value.into()));
        self
    }

    /// Environment variables set with [`Pipeline::env`], in order.
    pub fn env_vars(&self) -> &[(String, String)] {
        &self.env
    }

    /// ffmpeg's `-y` is global, so it is emitted if *any* output allows
    /// overwriting. Outputs that didn't opt in are still protected by
    /// [`Pipeline::blocked_outputs`], which runs before ffmpeg starts.
    fn any_overwrite(&self) -> bool {
        self.overwrite || self.outputs.iter().any(Output::overwrite_requested)
    }

    /// The pipeline's own arguments (without [`RUNTIME_FLAGS`] or the
    /// program name). Always contains `-y` or `-n`, so ffmpeg never needs to
    /// ask whether to overwrite.
    pub fn to_args(&self) -> Vec<String> {
        let mut args = self.global_args.clone();
        args.push(if self.any_overwrite() { "-y" } else { "-n" }.to_string());
        for input in &self.inputs {
            args.extend(input.to_args());
        }
        for output in &self.outputs {
            args.extend(output.to_args());
        }
        args
    }

    /// The exact arguments passed to `ffmpeg` when this pipeline runs:
    /// [`RUNTIME_FLAGS`] followed by [`Pipeline::to_args`].
    pub fn exec_args(&self) -> Vec<String> {
        RUNTIME_FLAGS
            .iter()
            .map(ToString::to_string)
            .chain(self.to_args())
            .collect()
    }

    /// The exact argv that runs, including the program name.
    pub fn argv(&self) -> Vec<String> {
        std::iter::once(FFMPEG.to_string()).chain(self.exec_args()).collect()
    }

    /// The command that runs, as one display string, quoted for the current
    /// platform's shell (see [`crate::quote`]). For exact reproduction use
    /// [`Pipeline::argv`]. ffdsl itself never goes through a shell.
    pub fn to_command_string(&self) -> String {
        render_command(FFMPEG, &self.exec_args())
    }

    /// Local output files that already exist but whose overwrite wasn't
    /// allowed (neither [`Pipeline::overwrite`] nor that output's
    /// [`Output::overwrite`]). Running is refused while this is non-empty.
    ///
    /// This check exists because ffmpeg's own `-n` handling exits with
    /// status **0** after refusing to overwrite, which would otherwise look
    /// like success.
    pub fn blocked_outputs(&self) -> Vec<PathBuf> {
        self.outputs
            .iter()
            .filter(|o| !(self.overwrite || o.overwrite_requested()))
            .filter_map(|o| local_fs_path(&o.path().to_string_lossy()))
            .filter(|p| p.exists())
            .collect()
    }

    /// The configured inputs.
    pub fn inputs(&self) -> &[Input] {
        &self.inputs
    }

    /// The configured outputs.
    pub fn outputs(&self) -> &[Output] {
        &self.outputs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_overwrite_emits_dash_n() {
        let p = Pipeline::new()
            .input(Input::new("in.mp4"))
            .output(Output::new("out.mp4").video_codec("libx264").crf(23).audio_codec("aac"));
        assert_eq!(
            p.to_args(),
            ["-n", "-i", "in.mp4", "-c:v", "libx264", "-crf", "23", "-c:a", "aac", "out.mp4"]
        );
    }

    #[test]
    fn overwrite_emits_dash_y() {
        let p = Pipeline::new()
            .overwrite(true)
            .input(Input::new("in.mp4"))
            .output(Output::new("out.mp4"));
        assert_eq!(p.to_args(), ["-y", "-i", "in.mp4", "out.mp4"]);
    }

    #[test]
    fn per_output_overwrite_implies_global_y() {
        let p = Pipeline::new()
            .input(Input::new("in.mp4"))
            .output(Output::new("out.mp4").overwrite(true));
        assert_eq!(p.to_args(), ["-y", "-i", "in.mp4", "out.mp4"]);
    }

    #[test]
    fn multiple_inputs_and_outputs_preserve_order() {
        let p = Pipeline::new()
            .input(Input::new("a.mp4"))
            .input(Input::new("b.mp4"))
            .output(Output::new("a_out.mp4").map("0:v"))
            .output(Output::new("b_out.mp4").map("1:v"));
        assert_eq!(
            p.to_args(),
            [
                "-n",
                "-i",
                "a.mp4",
                "-i",
                "b.mp4",
                "-map",
                "0:v",
                "a_out.mp4",
                "-map",
                "1:v",
                "b_out.mp4"
            ]
        );
    }

    #[test]
    fn exec_args_prepend_runtime_flags_and_argv_adds_program() {
        let p = Pipeline::new()
            .input(Input::new("in.mp4"))
            .output(Output::new("out.mp4"));
        let exec = p.exec_args();
        assert_eq!(&exec[..RUNTIME_FLAGS.len()], RUNTIME_FLAGS);
        assert_eq!(&exec[RUNTIME_FLAGS.len()..], p.to_args().as_slice());
        assert_eq!(p.argv()[0], FFMPEG);
        assert!(exec.iter().any(|a| a == "-nostdin"));
    }

    #[test]
    fn command_string_quotes_paths_with_spaces() {
        let p = Pipeline::new()
            .input(Input::new("my in.mp4"))
            .output(Output::new("out.mp4"));
        let s = p.to_command_string();
        assert!(s.contains("'my in.mp4'") || s.contains("\"my in.mp4\""), "{s}");
    }

    #[test]
    fn blocked_outputs_respects_global_and_per_output_overwrite() {
        let dir = std::env::temp_dir().join(format!("ffdsl-blocked-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let existing = dir.join("exists.mp4");
        std::fs::write(&existing, b"x").unwrap();
        let fresh = dir.join("fresh.mp4");

        let base = || Pipeline::new().input(Input::new("in.mp4"));
        assert_eq!(
            base().output(Output::new(&existing)).blocked_outputs(),
            vec![existing.clone()]
        );
        assert!(base().output(Output::new(&fresh)).blocked_outputs().is_empty());
        assert!(base()
            .overwrite(true)
            .output(Output::new(&existing))
            .blocked_outputs()
            .is_empty());
        assert!(base()
            .output(Output::new(&existing).overwrite(true))
            .blocked_outputs()
            .is_empty());
        // -y is global, but an output that didn't opt in stays protected.
        let mixed = base()
            .output(Output::new(&fresh).overwrite(true))
            .output(Output::new(&existing));
        assert_eq!(mixed.blocked_outputs(), vec![existing.clone()]);

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn local_path_detection() {
        for local in [
            "out.mp4",
            "/tmp/a b.mp4",
            r"C:\Videos\x.mp4",
            "C:/x.mp4",
            "rel/dir/x.mp4",
        ] {
            assert!(is_local_path(local), "{local}");
        }
        for remote in [
            "-",
            "pipe:1",
            "https://x/y.mp4",
            "rtmp://h/app",
            "concat:a.mp4|b.mp4",
            "file:x.mp4",
            "subfile,,start,0,end,0,,:x",
            "data:x",
        ] {
            assert!(!is_local_path(remote), "{remote}");
        }
    }

    #[test]
    fn blocked_outputs_also_sees_file_urls() {
        let dir = std::env::temp_dir().join(format!("ffdsl-fileurl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let existing = dir.join("exists.mp4");
        std::fs::write(&existing, b"x").unwrap();
        let url = format!("file:{}", existing.display());
        let p = Pipeline::new().input(Input::new("in.mp4")).output(Output::new(url));
        assert_eq!(p.blocked_outputs(), vec![existing.clone()]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

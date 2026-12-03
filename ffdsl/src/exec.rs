//! A small, dependency-free process runner used for both `ffmpeg` and
//! `ffprobe`.
//!
//! It replaces the earlier `ffmpeg-sidecar` integration, which kept the
//! child's stdin as an open pipe that nothing ever wrote to. That caused
//! ffmpeg to block forever on its `Overwrite? [y/N]` prompt (audit H1) or when
//! given `-` as an input (audit M1). Guarantees here:
//!
//! - **stdin is `/dev/null` / `NUL`.** The child can never wait on input.
//! - **Timeout and cancellation.** The child is killed when the deadline passes
//!   or the cancel flag is set (audit M2).
//! - **The child is always reaped.** A drop guard kills and waits on the
//!   child on every exit path, including early returns and panics (audit H2
//!   follow-on: a panic used to leave ffmpeg running).
//! - **Output is read as bytes and decoded lossily**, line by line. Non-UTF-8
//!   or multi-byte text in logs can't cause a panic.
//! - **No console window on Windows.** When the parent is a GUI app (e.g.
//!   Claude Desktop launching the MCP server), no console window flashes up.

use std::ffi::OsStr;
use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use crate::tail::TailBuffer;

/// How much of the child's stderr to keep for error reports.
pub const STDERR_TAIL_BYTES: usize = 8 * 1024;

/// How often the runner checks for exit, timeout, and cancellation when
/// there is no stdout activity.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Options controlling a single process run.
#[derive(Debug, Clone, Default)]
pub struct ExecOptions {
    /// Kill the process if it hasn't exited after this long. `None` means no
    /// limit.
    pub timeout: Option<Duration>,
    /// Kill the process as soon as this flag becomes `true`.
    pub cancel: Option<Arc<AtomicBool>>,
    /// Extra environment variables for the child (added to, or replacing,
    /// the inherited environment).
    pub env: Vec<(String, String)>,
}

/// A process that ran to completion (successfully or not).
#[derive(Debug)]
pub struct ExecOutcome {
    /// The exit status. The caller decides what a non-zero status means.
    pub status: ExitStatus,
    /// The last [`STDERR_TAIL_BYTES`] of stderr, as whole lines.
    pub stderr_tail: String,
    /// Wall-clock time from spawn to exit.
    pub elapsed: Duration,
}

/// Why a run did not produce an [`ExecOutcome`].
#[derive(Debug)]
pub enum ExecError {
    /// The program could not be started (most often: not on `PATH`).
    Spawn(std::io::Error),
    /// An I/O error while supervising the process.
    Io(std::io::Error),
    /// The timeout elapsed; the process was killed.
    TimedOut {
        /// The timeout that was exceeded.
        after: Duration,
        /// stderr captured before the kill.
        stderr_tail: String,
    },
    /// The cancel flag was set; the process was killed.
    Cancelled,
}

impl std::fmt::Display for ExecError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ExecError::Spawn(e) => write!(f, "failed to start process: {e}"),
            ExecError::Io(e) => write!(f, "I/O error while running process: {e}"),
            ExecError::TimedOut { after, .. } => {
                write!(f, "process timed out after {}s", after.as_secs())
            }
            ExecError::Cancelled => write!(f, "process was cancelled"),
        }
    }
}

impl std::error::Error for ExecError {}

/// Sets its flag when dropped. Holding one across an `.await` turns
/// "the future was dropped" (e.g. an MCP client cancelled the request) into
/// "kill the child process".
#[derive(Debug)]
pub struct CancelOnDrop(pub Arc<AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// Owns the child until it has been waited on; kills and reaps it otherwise.
struct ChildGuard(Option<Child>);

impl ChildGuard {
    fn child(&mut self) -> &mut Child {
        self.0.as_mut().expect("child already reaped")
    }

    /// Kill (ignoring "already exited") and wait, returning the status.
    fn kill_and_wait(&mut self) -> std::io::Result<ExitStatus> {
        let child = self.child();
        let _ = child.kill();
        let status = child.wait()?;
        self.0 = None;
        Ok(status)
    }

    fn mark_reaped(&mut self) {
        self.0 = None;
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(child) = self.0.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Read `reader` to EOF, calling `on_line` for each line (without the
/// trailing `\n` / `\r\n`), decoding lossily so invalid UTF-8 can't panic.
fn for_each_line<R: Read>(reader: R, mut on_line: impl FnMut(String)) {
    let mut reader = BufReader::new(reader);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            // EOF, or a read error (on a pipe that means the child is gone).
            Ok(0) | Err(_) => break,
            Ok(_) => {
                while matches!(buf.last(), Some(b'\n' | b'\r')) {
                    buf.pop();
                }
                on_line(String::from_utf8_lossy(&buf).into_owned());
            }
        }
    }
}

/// Why the supervision loop stopped.
enum Stop {
    Exited,
    TimedOut,
    Cancelled,
}

fn is_cancelled(opts: &ExecOptions) -> bool {
    opts.cancel.as_ref().is_some_and(|flag| flag.load(Ordering::SeqCst))
}

/// Run `program` with `args` to completion, calling `on_stdout_line` for
/// every stdout line (on the calling thread) as it arrives.
///
/// # Errors
///
/// See [`ExecError`]. A non-zero exit is **not** an error here; it is
/// reported in [`ExecOutcome::status`].
///
/// # Panics
///
/// Does not panic in practice: the only `expect`s are on the stdout/stderr
/// handles, which are always present because this function pipes them.
pub fn run_process<S, F>(
    program: &str,
    args: &[S],
    opts: &ExecOptions,
    mut on_stdout_line: F,
) -> Result<ExecOutcome, ExecError>
where
    S: AsRef<OsStr>,
    F: FnMut(&str),
{
    if is_cancelled(opts) {
        return Err(ExecError::Cancelled);
    }

    let start = Instant::now();
    let mut command = Command::new(program);
    command
        .args(args)
        .envs(opts.env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }

    let mut guard = ChildGuard(Some(command.spawn().map_err(ExecError::Spawn)?));
    let stdout = guard.child().stdout.take().expect("stdout was piped");
    let stderr = guard.child().stderr.take().expect("stderr was piped");

    // stdout lines go through a channel so the callback runs on this thread.
    // The reader keeps draining even if the receiver is gone, so the child
    // can never block on a full pipe.
    let (tx, rx) = mpsc::channel::<String>();
    let stdout_reader = thread::spawn(move || {
        for_each_line(stdout, |line| {
            let _ = tx.send(line);
        });
    });
    let stderr_reader = thread::spawn(move || {
        let mut tail = TailBuffer::new(STDERR_TAIL_BYTES);
        for_each_line(stderr, |line| tail.push_line(&line));
        tail
    });

    let deadline = opts.timeout.map(|t| start + t);
    let (status, stop) = loop {
        match rx.recv_timeout(POLL_INTERVAL) {
            Ok(line) => on_stdout_line(&line),
            Err(RecvTimeoutError::Timeout) => {}
            // stdout closed but the process may still be running.
            Err(RecvTimeoutError::Disconnected) => thread::sleep(POLL_INTERVAL),
        }

        if let Some(status) = guard.child().try_wait().map_err(ExecError::Io)? {
            guard.mark_reaped();
            break (status, Stop::Exited);
        }
        if is_cancelled(opts) {
            break (guard.kill_and_wait().map_err(ExecError::Io)?, Stop::Cancelled);
        }
        if deadline.is_some_and(|d| Instant::now() >= d) {
            break (guard.kill_and_wait().map_err(ExecError::Io)?, Stop::TimedOut);
        }
    };

    // The child is gone, so both pipes reach EOF and the readers finish.
    stdout_reader
        .join()
        .map_err(|_| ExecError::Io(std::io::Error::other("stdout reader thread panicked")))?;
    for line in rx.try_iter() {
        on_stdout_line(&line);
    }
    let stderr_tail = stderr_reader
        .join()
        .map_err(|_| ExecError::Io(std::io::Error::other("stderr reader thread panicked")))?
        .render();

    match stop {
        Stop::Exited => Ok(ExecOutcome {
            status,
            stderr_tail,
            elapsed: start.elapsed(),
        }),
        Stop::TimedOut => Err(ExecError::TimedOut {
            after: opts.timeout.unwrap_or_default(),
            stderr_tail,
        }),
        Stop::Cancelled => Err(ExecError::Cancelled),
    }
}

#[cfg(test)]
mod tests {
    //! These tests drive the real `ffmpeg` binary. They are skipped (pass
    //! trivially) if ffmpeg isn't on `PATH`.
    use super::*;

    fn ffmpeg_available() -> bool {
        Command::new("ffmpeg")
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn missing_program_is_a_spawn_error() {
        let err = run_process(
            "definitely-not-a-real-program-ffdsl",
            &args(&[]),
            &ExecOptions::default(),
            |_| {},
        )
        .unwrap_err();
        assert!(matches!(err, ExecError::Spawn(e) if e.kind() == std::io::ErrorKind::NotFound));
    }

    #[test]
    fn collects_stdout_lines_and_exit_status() {
        if !ffmpeg_available() {
            return;
        }
        let mut lines = Vec::new();
        let outcome = run_process(
            "ffmpeg",
            &args(&[
                "-hide_banner",
                "-nostdin",
                "-progress",
                "pipe:1",
                "-f",
                "lavfi",
                "-i",
                "testsrc=d=0.2",
                "-f",
                "null",
                "-",
            ]),
            &ExecOptions::default(),
            |l| lines.push(l.to_string()),
        )
        .unwrap();
        assert!(outcome.status.success());
        assert!(lines.iter().any(|l| l == "progress=end"), "lines: {lines:?}");
    }

    #[test]
    fn timeout_kills_a_process_that_would_run_forever() {
        if !ffmpeg_available() {
            return;
        }
        // An infinite test source never finishes on its own.
        let opts = ExecOptions {
            timeout: Some(Duration::from_millis(700)),
            cancel: None,
            env: Vec::new(),
        };
        let started = Instant::now();
        let err = run_process(
            "ffmpeg",
            &args(&[
                "-hide_banner",
                "-nostdin",
                "-f",
                "lavfi",
                "-i",
                "testsrc",
                "-f",
                "null",
                "-",
            ]),
            &opts,
            |_| {},
        )
        .unwrap_err();
        assert!(matches!(err, ExecError::TimedOut { .. }), "{err:?}");
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn cancel_flag_kills_the_process() {
        if !ffmpeg_available() {
            return;
        }
        let flag = Arc::new(AtomicBool::new(false));
        let setter = {
            let flag = flag.clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(500));
                flag.store(true, Ordering::SeqCst);
            })
        };
        let opts = ExecOptions {
            timeout: Some(Duration::from_secs(30)),
            cancel: Some(flag),
            env: Vec::new(),
        };
        let err = run_process(
            "ffmpeg",
            &args(&[
                "-hide_banner",
                "-nostdin",
                "-f",
                "lavfi",
                "-i",
                "testsrc",
                "-f",
                "null",
                "-",
            ]),
            &opts,
            |_| {},
        )
        .unwrap_err();
        setter.join().unwrap();
        assert!(matches!(err, ExecError::Cancelled), "{err:?}");
    }

    #[test]
    fn stdin_is_never_waited_on() {
        // Regression test for audit H1/M1: reading from stdin ("-") used to
        // hang forever on an open, never-written pipe. With stdin = null,
        // ffmpeg sees EOF immediately and exits.
        if !ffmpeg_available() {
            return;
        }
        let opts = ExecOptions {
            timeout: Some(Duration::from_secs(20)),
            cancel: None,
            env: Vec::new(),
        };
        let outcome = run_process(
            "ffmpeg",
            &args(&["-hide_banner", "-f", "s16le", "-i", "-", "-f", "null", "-"]),
            &opts,
            |_| {},
        )
        .expect("must not time out");
        let _ = outcome.status; // exit code is irrelevant; returning is the point
    }

    #[test]
    fn non_ascii_stderr_is_captured_without_panicking() {
        if !ffmpeg_available() {
            return;
        }
        let name = format!(
            "{}/Zürich_日本_ß_{}.mp4",
            std::env::temp_dir().display(),
            "x".repeat(300)
        );
        let outcome = run_process(
            "ffmpeg",
            &args(&["-hide_banner", "-nostdin", "-i", &name, "-f", "null", "-"]),
            &ExecOptions::default(),
            |_| {},
        )
        .unwrap();
        assert!(!outcome.status.success());
        assert!(outcome.stderr_tail.contains("Zürich"), "{}", outcome.stderr_tail);
    }
}

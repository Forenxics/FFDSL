//! A confirmation dialog on the user's desktop, written by the server.
//!
//! Settings changes the AI asks for are confirmed here rather than in the
//! chat: the text is the server's own description of the change (the AI
//! can't reword it), and the answer (Yes/No, or an authenticator code)
//! goes straight to the server without passing through the model.
//!
//! Windows: a small always-on-top WinForms window via PowerShell. macOS:
//! `osascript` (`display dialog`). Linux: `zenity`. When none is available
//! (no desktop session), the caller falls back to confirmation in the
//! chat.

use std::process::{Command, Stdio};
use std::time::Duration;

/// The user's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// Approved; with the typed code when one was asked for.
    Approved(Option<String>),
    Denied,
    TimedOut,
    /// No dialog could be shown (the reason).
    Unavailable(String),
}

/// How long the dialog waits. Kept under a minute, as some MCP clients
/// time a tool call out after 60 s.
pub const TIMEOUT: Duration = Duration::from_secs(55);

#[cfg(windows)]
const PS_SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
[System.Windows.Forms.Application]::EnableVisualStyles()
$code = $env:FFDSL_DLG_CODE -eq '1'
$f = New-Object System.Windows.Forms.Form
$f.Text = $env:FFDSL_DLG_TITLE
$f.TopMost = $true
$f.StartPosition = 'CenterScreen'
$f.FormBorderStyle = 'FixedDialog'
$f.MaximizeBox = $false
$f.MinimizeBox = $false
$f.ClientSize = New-Object System.Drawing.Size(560, $(if ($code) { 330 } else { 280 }))
$l = New-Object System.Windows.Forms.Label
$l.Text = $env:FFDSL_DLG_TEXT
$l.SetBounds(16, 16, 528, 200)
$l.Font = New-Object System.Drawing.Font('Segoe UI', 10)
$f.Controls.Add($l)
$t = $null
if ($code) {
  $c = New-Object System.Windows.Forms.Label
  $c.Text = 'Authenticator code:'
  $c.SetBounds(16, 232, 160, 24)
  $c.Font = $l.Font
  $f.Controls.Add($c)
  $t = New-Object System.Windows.Forms.TextBox
  $t.SetBounds(180, 228, 120, 28)
  $t.MaxLength = 8
  $t.Font = New-Object System.Drawing.Font('Consolas', 14)
  $f.Controls.Add($t)
}
$y = $(if ($code) { 280 } else { 230 })
$ok = New-Object System.Windows.Forms.Button
$ok.Text = 'Approve'
$ok.SetBounds(340, $y, 100, 34)
$ok.DialogResult = 'OK'
$f.Controls.Add($ok)
$no = New-Object System.Windows.Forms.Button
$no.Text = 'Deny'
$no.SetBounds(448, $y, 96, 34)
$no.DialogResult = 'Cancel'
$f.Controls.Add($no)
$f.AcceptButton = $ok
$f.CancelButton = $no
$timer = New-Object System.Windows.Forms.Timer
$timer.Interval = [int]$env:FFDSL_DLG_MS
$timer.Add_Tick({ $script:timedout = $true; $f.Close() })
$timer.Start()
$f.Add_Shown({ $f.Activate(); if ($t) { $t.Focus() } else { $no.Focus() } })
$r = $f.ShowDialog()
if ($script:timedout) { 'TIMEOUT' }
elseif ($r -eq [System.Windows.Forms.DialogResult]::OK) { if ($t) { 'OK:' + $t.Text } else { 'OK' } }
else { 'CANCEL' }
"#;

/// Show `text` and ask for approval (and a code if `want_code`).
pub fn ask(title: &str, text: &str, want_code: bool) -> Answer {
    // Keep the text a sensible size for the window.
    let text: String = text.chars().take(1200).collect();
    run(title, &text, want_code)
}

fn parse(out: &str, want_code: bool) -> Answer {
    let line = out.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or("");
    if line == "TIMEOUT" {
        Answer::TimedOut
    } else if line == "OK" && !want_code {
        Answer::Approved(None)
    } else if let Some(code) = line.strip_prefix("OK:") {
        Answer::Approved(Some(code.trim().to_string()))
    } else {
        Answer::Denied
    }
}

/// Base64 (standard alphabet, padded).
#[cfg_attr(not(windows), allow(dead_code))]
fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(T[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// PowerShell's `-EncodedCommand`: base64 of the UTF-16LE script, so no
/// command-line quoting is involved.
#[cfg_attr(not(windows), allow(dead_code))]
fn encoded_command(script: &str) -> String {
    let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    base64(&bytes)
}

#[cfg(windows)]
fn run(title: &str, text: &str, want_code: bool) -> Answer {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let output = Command::new("powershell")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-STA",
            "-ExecutionPolicy",
            "Bypass",
            "-EncodedCommand",
        ])
        .arg(encoded_command(PS_SCRIPT))
        .env("FFDSL_DLG_TITLE", title)
        .env("FFDSL_DLG_TEXT", text)
        .env("FFDSL_DLG_CODE", if want_code { "1" } else { "0" })
        .env("FFDSL_DLG_MS", TIMEOUT.as_millis().to_string())
        .stdin(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    match output {
        Ok(o) if o.status.success() => parse(&String::from_utf8_lossy(&o.stdout), want_code),
        Ok(o) => Answer::Unavailable(format!(
            "the confirmation window failed: {}",
            String::from_utf8_lossy(&o.stderr).lines().next().unwrap_or("").trim()
        )),
        Err(e) => Answer::Unavailable(format!("could not start PowerShell: {e}")),
    }
}

#[cfg(target_os = "macos")]
fn run(title: &str, text: &str, want_code: bool) -> Answer {
    // Text passed through the environment, so nothing needs quoting.
    let script = format!(
        "set t to system attribute \"FFDSL_DLG_TEXT\"\nset n to system attribute \"FFDSL_DLG_TITLE\"\n\
         try\nset r to display dialog t with title n buttons {{\"Deny\", \"Approve\"}} default button \"Deny\"{} giving up after {}\n\
         if gave up of r then return \"TIMEOUT\"\nif button returned of r is \"Approve\" then\n{}\nend if\nreturn \"CANCEL\"\n\
         on error\nreturn \"CANCEL\"\nend try",
        if want_code { " default answer \"\"" } else { "" },
        TIMEOUT.as_secs(),
        if want_code { "return \"OK:\" & (text returned of r)" } else { "return \"OK\"" }
    );
    match Command::new("osascript")
        .arg("-e")
        .arg(script)
        .env("FFDSL_DLG_TITLE", title)
        .env("FFDSL_DLG_TEXT", text)
        .stdin(Stdio::null())
        .output()
    {
        Ok(o) => parse(&String::from_utf8_lossy(&o.stdout), want_code),
        Err(e) => Answer::Unavailable(format!("could not run osascript: {e}")),
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn run(title: &str, text: &str, want_code: bool) -> Answer {
    if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
        return Answer::Unavailable("no desktop session".into());
    }
    let mut cmd = Command::new("zenity");
    cmd.arg(format!("--title={title}"))
        .arg(format!("--timeout={}", TIMEOUT.as_secs()))
        .arg("--ok-label=Approve")
        .arg("--cancel-label=Deny");
    if want_code {
        cmd.arg("--entry").arg(format!("--text={text}\n\nAuthenticator code:"));
    } else {
        cmd.arg("--question").arg("--no-markup").arg(format!("--text={text}"));
    }
    match cmd.stdin(Stdio::null()).output() {
        Ok(o) => match o.status.code() {
            Some(0) if want_code => Answer::Approved(Some(String::from_utf8_lossy(&o.stdout).trim().to_string())),
            Some(0) => Answer::Approved(None),
            Some(5) => Answer::TimedOut,
            _ => Answer::Denied,
        },
        Err(e) => Answer::Unavailable(format!("could not run zenity: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_rfc4648() {
        for (input, want) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(input.as_bytes()), want);
        }
        // "A" in UTF-16LE is 41 00.
        assert_eq!(encoded_command("A"), "QQA=");
    }

    #[test]
    fn parses_dialog_output() {
        assert_eq!(parse("OK\r\n", false), Answer::Approved(None));
        assert_eq!(parse("OK:123456\n", true), Answer::Approved(Some("123456".into())));
        assert_eq!(parse("CANCEL", true), Answer::Denied);
        assert_eq!(parse("TIMEOUT", false), Answer::TimedOut);
        // A bare OK when a code was required is not an approval.
        assert_eq!(parse("OK", true), Answer::Denied);
        assert_eq!(parse("", false), Answer::Denied);
    }
}

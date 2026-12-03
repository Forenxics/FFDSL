//! Two-factor approval for settings changes the AI asks for, with a code
//! from an authenticator app (TOTP, RFC 6238: HMAC-SHA1, 6 digits, 30 s).
//!
//! - Enrolment happens only in a terminal (`ffdsl-mcp config 2fa enroll`):
//!   it shows a QR code for the app and asks for a first code before
//!   saving, so the secret never passes through a chat.
//! - Each code is accepted once: the last used time step is remembered,
//!   and codes from that step or earlier are refused (RFC 6238 §5.2).
//! - Codes from the previous, current and next 30 s step are accepted
//!   (clock drift).
//! - After 5 wrong codes, all codes are refused for 15 minutes.
//!
//! The secret is kept in `2fa.json` in ffdsl's data folder, readable only
//! by you (on Unix, mode 0600; on Windows the per-user AppData folder).

use std::fs;
use std::io::{BufRead, IsTerminal, Write};
use std::path::PathBuf;

use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha1::Sha1;

use crate::settings::{self, now_secs};

const STEP: u64 = 30;
const DIGITS: u32 = 6;
const MAX_FAILURES: u32 = 5;
const LOCKOUT_SECS: u64 = 15 * 60;

// ----------------------------------------------------------- algorithm --

const B32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// RFC 4648 base32 without padding (what authenticator apps expect).
pub fn base32_encode(data: &[u8]) -> String {
    let mut out = String::new();
    let (mut buf, mut bits) = (0u32, 0u32);
    for &b in data {
        buf = (buf << 8) | u32::from(b);
        bits += 8;
        while bits >= 5 {
            out.push(B32[((buf >> (bits - 5)) & 31) as usize] as char);
            bits -= 5;
        }
    }
    if bits > 0 {
        out.push(B32[((buf << (5 - bits)) & 31) as usize] as char);
    }
    out
}

pub fn base32_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut buf, mut bits) = (0u32, 0u32);
    for c in s.chars().filter(|c| !c.is_whitespace() && *c != '=') {
        let v = B32.iter().position(|&x| x == c.to_ascii_uppercase() as u8)?;
        buf = (buf << 5) | u32::try_from(v).ok()?;
        bits += 5;
        if bits >= 8 {
            out.push(((buf >> (bits - 8)) & 0xff) as u8);
            bits -= 8;
        }
    }
    Some(out)
}

/// HOTP (RFC 4226) value for `counter`, `DIGITS` digits.
pub fn hotp(secret: &[u8], counter: u64) -> u32 {
    let mut mac = Hmac::<Sha1>::new_from_slice(secret).expect("HMAC takes any key length");
    mac.update(&counter.to_be_bytes());
    let h = mac.finalize().into_bytes();
    let offset = (h[19] & 0x0f) as usize;
    let bin = (u32::from(h[offset]) & 0x7f) << 24
        | u32::from(h[offset + 1]) << 16
        | u32::from(h[offset + 2]) << 8
        | u32::from(h[offset + 3]);
    bin % 10u32.pow(DIGITS)
}

/// The time step a code at `now` belongs to, if `code` matches one of the
/// steps around `now` that is newer than `last_step`.
pub fn verify(secret: &[u8], code: &str, now: u64, last_step: Option<u64>) -> Option<u64> {
    let code = code.trim().replace(' ', "");
    if code.len() != DIGITS as usize || !code.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let want: u32 = code.parse().ok()?;
    let step = now / STEP;
    [step.saturating_sub(1), step, step + 1]
        .into_iter()
        .filter(|s| last_step.is_none_or(|l| *s > l))
        .find(|s| hotp(secret, *s) == want)
}

// --------------------------------------------------------------- state --

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct State {
    /// base32 secret.
    secret: String,
    enrolled: String,
    #[serde(default)]
    last_step: Option<u64>,
    #[serde(default)]
    failures: u32,
    #[serde(default)]
    locked_until: u64,
}

fn state_path() -> Option<PathBuf> {
    settings::data_dir(&|k: &str| std::env::var_os(k)).map(|d| d.join("2fa.json"))
}

fn load() -> Option<State> {
    let text = fs::read_to_string(state_path()?).ok()?;
    serde_json::from_str(&text).ok()
}

fn save(state: &State) -> Result<(), String> {
    let path = state_path().ok_or("no data folder for ffdsl")?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let text = serde_json::to_string_pretty(state).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&tmp, &path).map_err(|e| format!("{}: {e}", path.display()))
}

/// Whether an authenticator app is enrolled.
pub fn enrolled() -> bool {
    load().is_some_and(|s| !s.secret.is_empty())
}

/// Check a code for an AI-requested change, with replay protection and
/// lockout. On success the code is used up.
///
/// # Errors
///
/// Why the code wasn't accepted.
pub fn check(code: &str) -> Result<(), String> {
    let mut state = load()
        .filter(|s| !s.secret.is_empty())
        .ok_or("no authenticator app is enrolled; set one up in a terminal with: ffdsl-mcp config 2fa enroll")?;
    let now = now_secs();
    if state.locked_until > now {
        return Err(format!(
            "too many wrong codes; codes are refused for another {} minutes",
            (state.locked_until - now).div_ceil(60)
        ));
    }
    let secret = base32_decode(&state.secret).ok_or("the stored 2FA secret is damaged; enrol again")?;
    if let Some(step) = verify(&secret, code, now, state.last_step) {
        state.last_step = Some(step);
        state.failures = 0;
        save(&state)?;
        return Ok(());
    }
    state.failures += 1;
    let message = if state.failures >= MAX_FAILURES {
        state.failures = 0;
        state.locked_until = now + LOCKOUT_SECS;
        format!("wrong code; {MAX_FAILURES} wrong codes in a row, so codes are refused for 15 minutes")
    } else {
        format!(
            "wrong or already-used code ({} of {MAX_FAILURES} attempts before a 15-minute lockout)",
            state.failures
        )
    };
    save(&state)?;
    settings::audit(&serde_json::json!({ "event": "2fa_failed", "failures": state.failures }));
    Err(message)
}

// -------------------------------------------------------- command line --

fn prompt_code(prompt: &str) -> Result<String, String> {
    print!("{prompt}");
    std::io::stdout().flush().map_err(|e| e.to_string())?;
    let mut line = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    Ok(line.trim().to_string())
}

fn qr(text: &str) -> Option<String> {
    let code = qrcode::QrCode::new(text.as_bytes()).ok()?;
    Some(
        code.render::<qrcode::render::unicode::Dense1x2>()
            .dark_color(qrcode::render::unicode::Dense1x2::Light)
            .light_color(qrcode::render::unicode::Dense1x2::Dark)
            .quiet_zone(true)
            .build(),
    )
}

fn enroll(replace: bool) -> Result<(), String> {
    if !std::io::stdin().is_terminal() {
        return Err("enrolment must be done interactively in a terminal".into());
    }
    if enrolled() && !replace {
        return Err(
            "an authenticator is already enrolled; use `ffdsl-mcp config 2fa enroll --replace` to start over".into(),
        );
    }
    let mut secret = [0u8; 20];
    getrandom::fill(&mut secret).map_err(|e| format!("no secure random numbers: {e}"))?;
    let b32 = base32_encode(&secret);
    let user = std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_else(|_| "user".into());
    let host = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_default();
    let label = if host.is_empty() {
        user
    } else {
        format!("{user}@{host}")
    };
    let uri = format!("otpauth://totp/ffdsl:{label}?secret={b32}&issuer=ffdsl&algorithm=SHA1&digits=6&period=30");
    println!("Scan this with your authenticator app (Microsoft/Google Authenticator, Aegis, 1Password, ...):\n");
    match qr(&uri) {
        Some(q) => println!("{q}"),
        None => println!("(the QR code could not be drawn)"),
    }
    let grouped: Vec<String> = b32
        .as_bytes()
        .chunks(4)
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect();
    println!(
        "Or enter this key manually (time-based, 6 digits, 30 s): {}\n",
        grouped.join(" ")
    );
    for _ in 0..3 {
        let code = prompt_code("Enter the 6-digit code the app now shows: ")?;
        if let Some(step) = verify(&secret, &code, now_secs(), None) {
            save(&State {
                secret: b32,
                enrolled: chrono::Utc::now().to_rfc3339(),
                last_step: Some(step),
                failures: 0,
                locked_until: 0,
            })?;
            settings::audit(&serde_json::json!({ "event": "2fa_enrolled", "by": "terminal" }));
            println!("Enrolled. The AI can now ask for protected settings changes; you approve each with a code.");
            return Ok(());
        }
        println!("That code doesn't match; check the app shows ffdsl and the computer's clock is right.");
    }
    Err("enrolment not completed".into())
}

fn disable() -> Result<(), String> {
    if !enrolled() {
        println!("No authenticator is enrolled.");
        return Ok(());
    }
    if !std::io::stdin().is_terminal() {
        return Err("disabling must be done interactively in a terminal".into());
    }
    let code = prompt_code("Enter a current code to confirm disabling 2FA: ")?;
    check(&code)?;
    let path = state_path().ok_or("no data folder")?;
    fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    settings::audit(&serde_json::json!({ "event": "2fa_disabled", "by": "terminal" }));
    println!("2FA disabled. The AI can no longer make protected changes.");
    Ok(())
}

/// `ffdsl-mcp config 2fa ...`.
///
/// # Errors
///
/// A message for the terminal.
pub fn cli(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("enroll" | "enrol") => enroll(args.iter().any(|a| a == "--replace")),
        Some("disable") => disable(),
        Some("status") | None => {
            match load().filter(|s| !s.secret.is_empty()) {
                Some(s) => {
                    println!("Enrolled since {}.", s.enrolled);
                    if s.locked_until > now_secs() {
                        println!(
                            "Locked after wrong codes for another {} s.",
                            s.locked_until - now_secs()
                        );
                    }
                }
                None => println!("Not enrolled. Set up with: ffdsl-mcp config 2fa enroll"),
            }
            Ok(())
        }
        Some(other) => Err(format!("unknown 2fa command {other:?} (enroll, status, disable)")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc6238_test_vectors() {
        // RFC 6238 appendix B, SHA-1, secret "12345678901234567890"; the
        // 8-digit values' last 6 digits.
        let secret = b"12345678901234567890";
        for (t, want) in [
            (59u64, 287_082u32),
            (1_111_111_109, 81_804),
            (1_111_111_111, 50_471),
            (1_234_567_890, 5_924),
            (2_000_000_000, 279_037),
        ] {
            assert_eq!(hotp(secret, t / STEP), want, "t={t}");
        }
    }

    #[test]
    fn base32_round_trip() {
        assert_eq!(
            base32_encode(b"12345678901234567890"),
            "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ"
        );
        let data = [0u8, 1, 2, 250, 255, 7, 9];
        assert_eq!(base32_decode(&base32_encode(&data)).unwrap(), data);
        assert!(base32_decode("not base32!").is_none());
    }

    #[test]
    fn codes_are_single_use_with_drift_window() {
        let secret = b"12345678901234567890";
        let now = 1_111_111_111;
        let code = format!("{:06}", hotp(secret, now / STEP));
        let step = verify(secret, &code, now, None).unwrap();
        assert_eq!(step, now / STEP);
        assert_eq!(verify(secret, &code, now, Some(step)), None, "replay refused");
        let prev = format!("{:06}", hotp(secret, now / STEP - 1));
        assert!(verify(secret, &prev, now, None).is_some(), "previous step accepted");
        let old = format!("{:06}", hotp(secret, now / STEP - 3));
        assert!(verify(secret, &old, now, None).is_none(), "too old");
        assert!(verify(secret, "12345", now, None).is_none());
        assert!(verify(secret, "abcdef", now, None).is_none());
    }
}

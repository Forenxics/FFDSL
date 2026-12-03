//! Shell-style quoting for *displaying* a command line.
//!
//! ffdsl never runs anything through a shell: the exact argument vector is
//! passed straight to the OS. This module only makes the human-readable
//! preview match that argument vector, so that a path with a space shows up
//! as one argument and a `;` inside a filter graph can't read as a command
//! separator if someone copy-pastes it (audit M4). Tools that need exactness
//! should use the argument vector, not this string.
//!
//! Dependency-free on purpose, so it can be tested without the rest of the
//! crate's dependencies.

/// Quote one argument for a POSIX shell (sh, bash, zsh).
pub fn quote_posix(arg: &str) -> String {
    let safe = !arg.is_empty()
        && arg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c));
    if safe {
        return arg.to_owned();
    }
    format!("'{}'", arg.replace('\'', r"'\''"))
}

/// Quote one argument using the rules Windows programs use to split their
/// command line (`CommandLineToArgvW` / the MSVC runtime), which is what
/// ffmpeg.exe itself uses. Arguments that contain `cmd.exe` or PowerShell
/// metacharacters are also wrapped in quotes, so they aren't treated as
/// operators when pasted. (Inside double quotes, `%VAR%` in cmd.exe and
/// `$var` in PowerShell can still expand. For exact reproduction, use the
/// argument vector.)
pub fn quote_windows(arg: &str) -> String {
    let needs_quotes = arg.is_empty()
        || arg
            .chars()
            .any(|c| c.is_whitespace() || "\"&|<>^();,'`$@{}".contains(c));
    if !needs_quotes {
        return arg.to_owned();
    }

    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                // Backslashes before a quote must be doubled, plus one more
                // to escape the quote itself.
                out.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            _ => {
                out.extend(std::iter::repeat_n('\\', backslashes));
                out.push(c);
                backslashes = 0;
            }
        }
    }
    // Backslashes before the closing quote must be doubled.
    out.extend(std::iter::repeat_n('\\', backslashes * 2));
    out.push('"');
    out
}

/// Render `program` and `args` as one display string, quoted for the
/// platform this code was compiled for.
pub fn render_command<S: AsRef<str>>(program: &str, args: &[S]) -> String {
    let quote: fn(&str) -> String = if cfg!(windows) { quote_windows } else { quote_posix };
    std::iter::once(program)
        .chain(args.iter().map(AsRef::as_ref))
        .map(quote)
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posix_leaves_plain_args_alone() {
        assert_eq!(quote_posix("-c:v"), "-c:v");
        assert_eq!(quote_posix("/tmp/in.mp4"), "/tmp/in.mp4");
    }

    #[test]
    fn posix_quotes_spaces_semicolons_and_quotes() {
        assert_eq!(quote_posix("my file.mp4"), "'my file.mp4'");
        assert_eq!(
            quote_posix("[0:v]scale=1280:-1[a];[a]crop"),
            "'[0:v]scale=1280:-1[a];[a]crop'"
        );
        assert_eq!(quote_posix("it's"), r"'it'\''s'");
        assert_eq!(quote_posix(""), "''");
    }

    #[test]
    fn windows_leaves_plain_args_alone() {
        assert_eq!(quote_windows(r"C:\Videos\in.mp4"), r"C:\Videos\in.mp4");
    }

    #[test]
    fn windows_quotes_spaces_and_metacharacters() {
        assert_eq!(quote_windows(r"C:\My Videos\in.mp4"), r#""C:\My Videos\in.mp4""#);
        assert_eq!(quote_windows("a;b"), r#""a;b""#);
        assert_eq!(quote_windows(""), r#""""#);
    }

    #[test]
    fn windows_backslash_and_quote_rules() {
        // Trailing backslashes are doubled before the closing quote.
        assert_eq!(quote_windows(r"C:\My Dir\"), r#""C:\My Dir\\""#);
        // An embedded quote is escaped, and preceding backslashes doubled.
        assert_eq!(quote_windows(r#"a\"b"#), r#""a\\\"b""#);
    }

    #[test]
    fn posix_round_trips_through_sh() {
        // Prove the quoting is faithful: have a real shell split it again.
        let Ok(out) = std::process::Command::new("sh")
            .arg("-c")
            .arg(format!(
                "printf '%s\\n' {}",
                ["my file.mp4", "a;b", "it's", "$HOME", ""].map(quote_posix).join(" ")
            ))
            .output()
        else {
            return; // no sh (e.g. Windows) — skip
        };
        let got = String::from_utf8_lossy(&out.stdout);
        assert_eq!(got, "my file.mp4\na;b\nit's\n$HOME\n\n");
    }
}

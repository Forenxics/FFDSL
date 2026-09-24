//! A bounded, UTF-8-safe buffer of the most recent log lines.
//!
//! Used to keep the tail of ffmpeg's stderr for error reports. The previous
//! implementation sliced a `String` at a raw byte offset, which panics when
//! the offset lands inside a multi-byte character (audit finding H2 — a
//! single `ü` in a filename was enough). This keeps whole lines instead and
//! only ever cuts at a character boundary.
//!
//! Dependency-free on purpose, so it can be tested without the rest of the
//! crate's dependencies.

use std::collections::VecDeque;

/// Keeps the most recent lines whose combined size stays within a byte
/// budget. Older lines are dropped first.
#[derive(Debug, Clone)]
pub struct TailBuffer {
    lines: VecDeque<String>,
    bytes: usize,
    max_bytes: usize,
}

impl TailBuffer {
    /// Create an empty buffer that holds at most `max_bytes` of text
    /// (excluding the newlines added by [`TailBuffer::render`]).
    pub fn new(max_bytes: usize) -> Self {
        Self {
            lines: VecDeque::new(),
            bytes: 0,
            max_bytes,
        }
    }

    /// Append one line (without its trailing newline).
    ///
    /// A single line longer than the whole budget is truncated from the
    /// front, at a character boundary, so its end (usually the useful part
    /// of an error message) is kept.
    pub fn push_line(&mut self, line: &str) {
        if self.max_bytes == 0 {
            return;
        }
        let line = if line.len() > self.max_bytes {
            let mut start = line.len() - self.max_bytes;
            while !line.is_char_boundary(start) {
                start += 1;
            }
            &line[start..]
        } else {
            line
        };

        self.bytes += line.len();
        self.lines.push_back(line.to_owned());

        while self.bytes > self.max_bytes {
            match self.lines.pop_front() {
                Some(old) => self.bytes -= old.len(),
                None => break,
            }
        }
    }

    /// The buffered lines joined with `\n`.
    pub fn render(&self) -> String {
        let mut out = String::with_capacity(self.bytes + self.lines.len());
        for (i, line) in self.lines.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            out.push_str(line);
        }
        out
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_panics_on_multibyte_text_at_any_alignment() {
        // Regression test for audit H2: the old byte-offset slice panicked
        // for some line lengths when a line contained a multi-byte char.
        for pad in 0..64 {
            let mut buf = TailBuffer::new(100);
            let line = format!("{}Zürich_Flughafen_ß_日本.mp4", "x".repeat(pad));
            for _ in 0..50 {
                buf.push_line(&line);
            }
            assert!(buf.render().len() <= 100 + 50);
        }
    }

    #[test]
    fn oversized_single_line_keeps_its_end_at_a_char_boundary() {
        let mut buf = TailBuffer::new(5);
        buf.push_line("aaaaäbcd");
        let s = buf.render();
        assert!(s.len() <= 5);
        assert!(s.ends_with("bcd"));
    }

    #[test]
    fn drops_oldest_lines_first() {
        let mut buf = TailBuffer::new(10);
        buf.push_line("first");
        buf.push_line("second");
        buf.push_line("third");
        assert_eq!(buf.render(), "third");
    }

    #[test]
    fn zero_budget_keeps_nothing() {
        let mut buf = TailBuffer::new(0);
        buf.push_line("anything");
        assert!(buf.render().is_empty());
    }
}

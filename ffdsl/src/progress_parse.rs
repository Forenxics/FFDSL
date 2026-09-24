//! Parser for ffmpeg's machine-readable `-progress` output.
//!
//! With `-progress pipe:1`, ffmpeg writes blocks of `key=value` lines to
//! stdout, each block ending in `progress=continue` (or `progress=end` for
//! the last one). This is a documented, stable interface, which is why the
//! runner uses it instead of scraping the human-readable `frame= ... speed=`
//! stats line on stderr. Values are `N/A` until the first frame is encoded.
//!
//! Example block (captured from ffmpeg 6.1):
//!
//! ```text
//! frame=50
//! fps=0.00
//! bitrate=  56.5kbits/s
//! total_size=13277
//! out_time_us=1880000
//! out_time=00:00:01.880000
//! speed=13.1x
//! progress=end
//! ```
//!
//! Dependency-free on purpose, so it can be tested without the rest of the
//! crate's dependencies.

/// One parsed progress block. Every field is optional because ffmpeg
/// reports `N/A` for values it doesn't know yet (e.g. before the first
/// frame) and omits some keys for audio-only outputs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParsedProgress {
    /// Output frames written so far.
    pub frame: Option<u64>,
    /// Current encoding frames per second.
    pub fps: Option<f64>,
    /// Current output bitrate in kbit/s.
    pub bitrate_kbps: Option<f64>,
    /// Bytes written to the output so far.
    pub total_size_bytes: Option<u64>,
    /// Output timestamp reached so far, in seconds.
    pub out_time_secs: Option<f64>,
    /// Encoding speed relative to real time (`2.0` = twice real time).
    pub speed: Option<f64>,
    /// True for the final block (`progress=end`).
    pub is_end: bool,
}

/// Incremental parser: feed it stdout lines one at a time and it returns a
/// [`ParsedProgress`] each time a block completes.
#[derive(Debug, Default)]
pub struct ProgressParser {
    current: ParsedProgress,
}

impl ProgressParser {
    /// Create a parser with no partial block.
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed one line. Returns `Some` when the line closes a block.
    pub fn feed(&mut self, line: &str) -> Option<ParsedProgress> {
        let (key, value) = line.trim().split_once('=')?;
        let value = value.trim();
        match key.trim() {
            "frame" => self.current.frame = value.parse().ok(),
            "fps" => self.current.fps = parse_f64(value),
            "bitrate" => {
                self.current.bitrate_kbps = value
                    .strip_suffix("kbits/s")
                    .and_then(|v| parse_f64(v.trim()));
            }
            "total_size" => self.current.total_size_bytes = value.parse().ok(),
            // `out_time_us` is microseconds. (`out_time_ms` is *also*
            // microseconds, due to a long-standing ffmpeg quirk, so it is
            // deliberately ignored.) Negative values appear briefly at the
            // start of some encodes and are treated as unknown.
            "out_time_us" => {
                self.current.out_time_secs = value
                    .parse::<i64>()
                    .ok()
                    .filter(|us| *us >= 0)
                    .map(|us| us as f64 / 1_000_000.0);
            }
            "speed" => {
                self.current.speed = value.strip_suffix('x').and_then(|v| parse_f64(v.trim()));
            }
            "progress" => {
                let mut done = std::mem::take(&mut self.current);
                done.is_end = value == "end";
                return Some(done);
            }
            _ => {}
        }
        None
    }
}

fn parse_f64(s: &str) -> Option<f64> {
    s.parse::<f64>().ok().filter(|v| v.is_finite())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed_all(p: &mut ProgressParser, text: &str) -> Vec<ParsedProgress> {
        text.lines().filter_map(|l| p.feed(l)).collect()
    }

    #[test]
    fn parses_a_real_final_block() {
        let block = "frame=50\nfps=0.00\nstream_0_0_q=-1.0\nbitrate=  56.5kbits/s\n\
                     total_size=13277\nout_time_us=1880000\nout_time_ms=1880000\n\
                     out_time=00:00:01.880000\ndup_frames=0\ndrop_frames=0\nspeed=13.1x\n\
                     progress=end\n";
        let events = feed_all(&mut ProgressParser::new(), block);
        assert_eq!(events.len(), 1);
        let e = &events[0];
        assert_eq!(e.frame, Some(50));
        assert_eq!(e.bitrate_kbps, Some(56.5));
        assert_eq!(e.total_size_bytes, Some(13277));
        assert_eq!(e.out_time_secs, Some(1.88));
        assert_eq!(e.speed, Some(13.1));
        assert!(e.is_end);
    }

    #[test]
    fn na_values_become_none() {
        let block = "frame=0\nfps=0.00\nbitrate=N/A\ntotal_size=0\nout_time_us=N/A\n\
                     speed=N/A\nprogress=continue\n";
        let e = &feed_all(&mut ProgressParser::new(), block)[0];
        assert_eq!(e.bitrate_kbps, None);
        assert_eq!(e.out_time_secs, None);
        assert_eq!(e.speed, None);
        assert!(!e.is_end);
    }

    #[test]
    fn negative_out_time_is_unknown() {
        let e = &feed_all(&mut ProgressParser::new(), "out_time_us=-23220\nprogress=continue\n")[0];
        assert_eq!(e.out_time_secs, None);
    }

    #[test]
    fn blocks_do_not_leak_values_into_each_other() {
        let events = feed_all(
            &mut ProgressParser::new(),
            "frame=10\nspeed=2.0x\nprogress=continue\nframe=20\nprogress=end\n",
        );
        assert_eq!(events.len(), 2);
        assert_eq!(events[1].frame, Some(20));
        assert_eq!(events[1].speed, None);
    }

    #[test]
    fn ignores_garbage_lines() {
        let mut p = ProgressParser::new();
        assert_eq!(p.feed("not a key value line"), None);
        assert_eq!(p.feed(""), None);
    }
}

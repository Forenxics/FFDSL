//! Inspect a media file with ffprobe: container, duration and streams.
//!
//! ```text
//! cargo run -p ffdsl --example probe_info -- <media-file>
//! ```

use std::time::Duration;

use ffdsl::ProbeOptions;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args().nth(1).ok_or("usage: probe_info <media-file>")?;

    // `probe_blocking` needs no async runtime; `probe` / `probe_with` are the
    // async forms. Always give probes a timeout: a broken file or network
    // path must not hang your program.
    let options = ProbeOptions {
        timeout: Some(Duration::from_secs(30)),
    };
    let info = ffdsl::probe_blocking(&path, &options)?;

    println!("file     : {path}");
    println!("format   : {}", info.format_name.as_deref().unwrap_or("?"));
    println!("duration : {}", opt(info.duration_secs.map(|d| format!("{d:.3} s"))));
    println!(
        "size     : {}",
        opt(info.size_bytes.map(|b| format!("{:.1} MB", b as f64 / 1e6)))
    );
    for s in &info.streams {
        let codec = s.codec_name.as_deref().unwrap_or("?");
        match s.codec_type.as_deref() {
            Some("video") => println!(
                "stream #{} video {codec} {}x{} @ {} fps, {}",
                s.index,
                opt(s.width),
                opt(s.height),
                s.avg_frame_rate.as_deref().unwrap_or("?"),
                s.pix_fmt.as_deref().unwrap_or("?"),
            ),
            Some("audio") => println!(
                "stream #{} audio {codec} {} Hz, {} ch",
                s.index,
                opt(s.sample_rate),
                opt(s.channels)
            ),
            other => println!("stream #{} {} {codec}", s.index, other.unwrap_or("other")),
        }
    }

    // The summary the effects planner needs (see the `social_cut` example).
    println!("\nplanner view: {:?}", info.stream_info());
    Ok(())
}

fn opt<T: std::fmt::Display>(v: Option<T>) -> String {
    v.map_or_else(|| "?".into(), |v| v.to_string())
}

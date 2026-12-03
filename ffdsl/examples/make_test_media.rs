//! Generate sample media with ffmpeg's built-in test sources (`lavfi`), so the
//! other examples can run without your own files.
//!
//! ```text
//! cargo run -p ffdsl --example make_test_media -- <output-folder>
//! ```
//!
//! Creates `clip_a.mp4` (1280x720, 6 s, tone), `clip_b.mp4` (720x1280
//! vertical, 4 s, tone), `music.m4a` (20 s) and `logo.png` (an orange badge).
//! Existing files are left alone.

use std::path::PathBuf;

use ffdsl::{FfmpegError, Input, Output, Pipeline, RunOptions};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = PathBuf::from(
        std::env::args()
            .nth(1)
            .ok_or("usage: make_test_media <output-folder>")?,
    );
    std::fs::create_dir_all(&dir)?;

    // A lavfi "input" is a filter description instead of a file: `.format("lavfi")`.
    let video = |spec: &str| Input::new(spec).format("lavfi");
    let h264 = |out: PathBuf, secs: &str| {
        Output::new(out)
            .duration(secs)
            .video_codec("libx264")
            .pixel_format("yuv420p")
            .audio_codec("aac")
    };

    let jobs = [
        Pipeline::new()
            .input(video("testsrc2=size=1280x720:rate=25"))
            .input(video("sine=frequency=440:sample_rate=48000"))
            .output(h264(dir.join("clip_a.mp4"), "6")),
        Pipeline::new()
            .input(video("testsrc2=size=720x1280:rate=30"))
            .input(video("sine=frequency=660:sample_rate=48000"))
            .output(h264(dir.join("clip_b.mp4"), "4")),
        Pipeline::new()
            .input(video("sine=frequency=220:sample_rate=48000"))
            .output(Output::new(dir.join("music.m4a")).duration("20").audio_codec("aac")),
        Pipeline::new()
            .input(video("color=c=0xff8800:size=240x120"))
            .output(Output::new(dir.join("logo.png")).raw_arg("-frames:v", "1")),
    ];

    for job in &jobs {
        let out = job.outputs()[0].path().display().to_string();
        // Existing outputs are refused before ffmpeg starts, so re-running is safe.
        match job.run_blocking(&RunOptions::default(), |_| {}) {
            Ok(_) => println!("created {out}"),
            Err(FfmpegError::OutputExists { .. }) => println!("kept    {out} (already exists)"),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

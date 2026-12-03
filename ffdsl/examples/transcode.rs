//! Re-encode a video to a widely playable MP4, with a progress line, a
//! timeout, and clear handling of the errors you should expect.
//!
//! ```text
//! cargo run -p ffdsl --example transcode -- <input> <output.mp4>
//! ```

use std::process::ExitCode;
use std::time::Duration;

use ffdsl::{FfmpegError, Input, Output, Pipeline, ProbeOptions, RunOptions};

fn main() -> Result<ExitCode, Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let (Some(input), Some(output)) = (args.next(), args.next()) else {
        return Err("usage: transcode <input> <output.mp4>".into());
    };

    // Probe first: the duration turns progress into a percentage.
    let total = ffdsl::probe_blocking(&input, &ProbeOptions::default())?.duration_secs;

    let pipeline = Pipeline::new()
        // Read the input as a local file only (no network, no playlists of URLs).
        .input(Input::new(&input).protocol_whitelist("file"))
        .output(
            Output::new(&output)
                .video_codec("libx264")
                .crf(23)
                .preset("medium")
                .pixel_format("yuv420p") // plays everywhere
                .audio_codec("aac")
                .audio_bitrate("160k"),
        );
    println!("running: {}", pipeline.to_command_string());

    let options = RunOptions::with_timeout(Duration::from_secs(60 * 60));
    let result = pipeline.run_blocking(&options, |p| {
        if let Some(t) = p.time_secs {
            match total {
                Some(d) if d > 0.0 => eprint!(
                    "\r{:5.1}%  {t:7.1}s  {:.2}x ",
                    (100.0 * t / d).min(100.0),
                    p.speed.unwrap_or(0.0)
                ),
                _ => eprint!("\r{t:7.1}s "),
            }
        }
    });
    eprintln!();

    match result {
        Ok(report) => {
            println!("done in {:.1}s: {:?}", report.elapsed_secs, report.output_paths);
            Ok(ExitCode::SUCCESS)
        }
        // Checked before ffmpeg starts: nothing was changed.
        Err(FfmpegError::OutputExists { paths }) => {
            eprintln!("{paths:?} already exists; choose another name or build with .overwrite(true)");
            Ok(ExitCode::from(2))
        }
        // ffmpeg ran and failed: the end of its log says why.
        Err(FfmpegError::NonZeroExit {
            status, stderr_tail, ..
        }) => {
            eprintln!("ffmpeg exited with {status}:\n{stderr_tail}");
            Ok(ExitCode::FAILURE)
        }
        Err(FfmpegError::TimedOut { secs, .. }) => {
            eprintln!("stopped after {secs}s (timeout)");
            Ok(ExitCode::FAILURE)
        }
        Err(e) => Err(e.into()),
    }
}

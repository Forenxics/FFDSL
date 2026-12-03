//! Async use: run ffmpeg inside a tokio program with live progress, a
//! timeout, and cancellation by dropping the future.
//!
//! ```text
//! cargo run -p ffdsl --example async_progress -- <input> <output.mp4> [give-up-after-secs]
//! ```
//!
//! Dropping a running `run_with` future kills ffmpeg and reaps it, so any
//! cancellation tool (`tokio::time::timeout`, `select!`, an aborted task)
//! stops the work cleanly. Here a deadline cancels it.

use std::time::Duration;

use ffdsl::{FfmpegError, Input, Output, Pipeline, RunOptions};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [input, output, rest @ ..] = args.as_slice() else {
        return Err("usage: async_progress <input> <output.mp4> [give-up-after-secs]".into());
    };
    let give_up: u64 = rest.first().map(|s| s.parse()).transpose()?.unwrap_or(3600);

    let total = ffdsl::probe(input).await?.duration_secs;
    let pipeline = Pipeline::new().input(Input::new(input)).output(
        Output::new(output)
            .video_codec("libx264")
            .crf(23)
            .preset("slow")
            .audio_codec("aac"),
    );

    // The callback runs for every progress update (about twice a second).
    let run = pipeline.run_with(RunOptions::with_timeout(Duration::from_secs(4 * 3600)), move |p| {
        if let (Some(t), Some(d)) = (p.time_secs, total) {
            eprint!("\r{:5.1}%  speed {:.2}x ", 100.0 * t / d, p.speed.unwrap_or(0.0));
        }
    });

    match tokio::time::timeout(Duration::from_secs(give_up), run).await {
        Ok(Ok(report)) => println!("\ndone in {:.1}s", report.elapsed_secs),
        Ok(Err(FfmpegError::OutputExists { paths })) => println!("{paths:?} exists; nothing was changed"),
        Ok(Err(e)) => return Err(e.into()),
        Err(_) => {
            // The run future was dropped here, which stopped ffmpeg.
            println!("\ngave up after {give_up}s; ffmpeg was stopped");
            remove_partial(output).await;
        }
    }
    Ok(())
}

/// Delete the partial output of a cancelled run. The process is killed just
/// after the future is dropped, and Windows keeps the file locked until it
/// has exited, so retry briefly.
async fn remove_partial(path: &str) {
    for _ in 0..20 {
        match std::fs::remove_file(path) {
            Ok(()) => return,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
        }
    }
    eprintln!("could not delete the partial file {path}");
}

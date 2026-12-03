//! Convert every video in a folder to H.264 MP4: skip what is already done,
//! keep going after a failure, clean up partial files, report at the end.
//!
//! ```text
//! cargo run -p ffdsl --example batch_folder -- <input-folder> <output-folder> [crf]
//! ```

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use ffdsl::{Input, Output, Pipeline, RunOptions};

const VIDEO_EXTENSIONS: &[&str] = &["mp4", "mov", "mkv", "avi", "m4v", "webm", "mts"];

fn main() -> Result<ExitCode, Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [in_dir, out_dir, rest @ ..] = args.as_slice() else {
        return Err("usage: batch_folder <input-folder> <output-folder> [crf]".into());
    };
    let crf: u8 = rest.first().map(|c| c.parse()).transpose()?.unwrap_or(23);
    let out_dir = PathBuf::from(out_dir);
    std::fs::create_dir_all(&out_dir)?;

    let mut sources: Vec<PathBuf> = std::fs::read_dir(in_dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file() && is_video(p))
        .collect();
    sources.sort();

    let options = RunOptions::with_timeout(Duration::from_secs(2 * 60 * 60));
    let (mut done, mut skipped, mut failed) = (0, 0, Vec::new());
    for src in &sources {
        let stem = src.file_stem().unwrap_or_default().to_string_lossy();
        let dst = out_dir.join(format!("{stem}.mp4"));
        if dst.exists() {
            skipped += 1;
            println!("skip {} (exists)", dst.display());
            continue;
        }
        let pipeline = Pipeline::new()
            .input(Input::new(src).protocol_whitelist("file"))
            .output(
                Output::new(&dst)
                    .video_codec("libx264")
                    .crf(crf)
                    .preset("medium")
                    .pixel_format("yuv420p")
                    .audio_codec("aac")
                    .audio_bitrate("160k"),
            );
        match pipeline.run_blocking(&options, |_| {}) {
            Ok(r) => {
                done += 1;
                println!("ok   {} ({:.1}s)", dst.display(), r.elapsed_secs);
            }
            Err(e) => {
                // The output didn't exist before this run, so a leftover file
                // is a partial result of the failure: remove it.
                let _ = std::fs::remove_file(&dst);
                println!(
                    "FAIL {}: {}",
                    src.display(),
                    e.to_string().lines().next().unwrap_or_default()
                );
                failed.push(src.clone());
            }
        }
    }

    println!("\n{done} converted, {skipped} skipped, {} failed", failed.len());
    Ok(if failed.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn is_video(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| VIDEO_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

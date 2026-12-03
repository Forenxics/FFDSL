//! One-call recipes: a thumbnail, a contact sheet, a GIF and the audio
//! track of one video, each run independently so one failure doesn't stop
//! the rest.
//!
//! ```text
//! cargo run -p ffdsl --example recipes -- <video> <output-folder>
//! ```

use std::path::PathBuf;

use ffdsl::{recipes, Input, Pipeline, ProbeOptions, RunOptions};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let (Some(input), Some(dir)) = (args.next(), args.next().map(PathBuf::from)) else {
        return Err("usage: recipes <video> <output-folder>".into());
    };
    std::fs::create_dir_all(&dir)?;

    let info = ffdsl::probe_blocking(&input, &ProbeOptions::default())?;
    let duration = info.duration_secs.ok_or("the video's duration is unknown")?;
    let src = || Input::new(&input);

    // Each recipe validates its parameters and returns an ordinary Pipeline.
    let jobs: Vec<(&str, Result<Pipeline, recipes::RecipeError>)> = vec![
        (
            "thumbnail",
            recipes::thumbnail(src(), dir.join("thumb.jpg"), duration * 0.1, Some(640)),
        ),
        (
            "contact sheet",
            recipes::contact_sheet(src(), dir.join("sheet.png"), duration, 4, 3, 320),
        ),
        (
            "gif",
            recipes::gif(src(), dir.join("preview.gif"), 0.0, duration.min(4.0), 480, 12),
        ),
        // `true`: copy AAC audio into .m4a without re-encoding.
        (
            "audio",
            recipes::extract_audio(src(), dir.join("audio.m4a"), true, None),
        ),
    ];

    let mut failures = 0;
    for (name, job) in jobs {
        let outcome = job.map_err(|e| e.to_string()).and_then(|p| {
            p.run_blocking(&RunOptions::default(), |_| {})
                .map_err(|e| e.to_string())
        });
        match outcome {
            Ok(report) => println!("{name:14} ok   {:?}", report.output_paths),
            Err(e) => {
                failures += 1;
                println!("{name:14} FAIL {}", e.lines().next().unwrap_or_default());
            }
        }
    }
    if failures > 0 {
        return Err(format!("{failures} recipe(s) failed").into());
    }
    Ok(())
}

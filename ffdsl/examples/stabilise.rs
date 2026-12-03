//! Effects that need optional components, using `plan_with` and
//! `Resources`. Stabilising runs two passes: an analysis pre-pass, then the
//! real encode. Needs an ffmpeg built with vid.stab (e.g. the gyan.dev
//! "full" build on Windows).
//!
//! ```text
//! cargo run -p ffdsl --example stabilise -- <shaky-input> <output.mp4>
//! ```

use ffdsl::effects::{self, Composition, Effects, Resources, Strength};
use ffdsl::{Input, Output, Pipeline, ProbeOptions, RunOptions};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [input, output] = args.as_slice() else {
        return Err("usage: stabilise <shaky-input> <output.mp4>".into());
    };

    // The analysis writes motion data to a work file that *you* choose.
    let work = std::env::temp_dir().join(format!("ffdsl-stabilise-{}.trf", std::process::id()));
    let resources = Resources {
        stabilise_file: Some(work.clone()),
        ..Resources::default()
    };

    let info = ffdsl::probe_blocking(input, &ProbeOptions::default())?;
    let fx = Effects {
        stabilise: Some(Strength::Medium),
        ..Effects::default()
    };
    // `plan()` would refuse this effect; `plan_with` gets what it needs.
    let plan = effects::plan_with(&fx, &Composition::single(info.stream_info()), &resources)?;

    // 1. Pre-passes: same input, a graph that only analyses, output discarded.
    for pass in &plan.pre_passes {
        println!("pre-pass: {}", pass.description);
        let mut out = Output::new("-")
            .filter_complex(pass.filter_complex.clone())
            .map(pass.map.clone())
            .raw_arg("-f", "null");
        if let Some(secs) = pass.source_duration {
            out = out.duration(format!("{secs:.3}"));
        }
        Pipeline::new()
            .input(Input::new(input))
            .output(out)
            .run_blocking(&RunOptions::default(), |_| {})?;
    }

    // 2. The real run reads the work file through the planned graph.
    let result = Pipeline::new()
        .input(Input::new(input))
        .output(
            plan.apply(Output::new(output))
                .video_codec("libx264")
                .crf(20)
                .pixel_format("yuv420p")
                .audio_codec("aac"),
        )
        .run_blocking(&RunOptions::default(), |_| {});
    let _ = std::fs::remove_file(&work);
    let report = result?;
    println!("wrote {:?} in {:.1}s", report.output_paths, report.elapsed_secs);
    Ok(())
}

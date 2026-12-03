//! Named effects: make a vertical 1080x1920 social video with a blurred
//! fill, a title, fades and standard loudness, capped at 60 seconds.
//!
//! ```text
//! cargo run -p ffdsl --example social_cut -- <input> <output.mp4> ["Title"]
//! ```
//!
//! The pattern for every effects job: probe -> describe `Effects` ->
//! `effects::plan` -> `plan.apply(output)` -> run.

use ffdsl::effects::{self, AudioEffects, Composition, Effects, Fit, FitMode, Position, TextOverlay};
use ffdsl::{Input, Output, Pipeline, ProbeOptions, RunOptions};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [input, output, rest @ ..] = args.as_slice() else {
        return Err("usage: social_cut <input> <output.mp4> [title]".into());
    };
    let title = rest.first().cloned().unwrap_or_else(|| "My clip".into());

    // 1. The planner needs sizes, durations and which streams exist.
    let info = ffdsl::probe_blocking(input, &ProbeOptions::default())?;

    // 2. Describe the result. Unset fields mean "leave as is".
    let fx = Effects {
        fit: Some(Fit {
            width: 1080,
            height: 1920,
            mode: FitMode::Blur,
            bar_color: None,
        }),
        text: vec![TextOverlay {
            text: title,
            position: Position::Top,
            size: Some(72),
            end: Some(4.0), // seconds into the output
            ..Default::default()
        }],
        fade_in: Some(0.5),
        fade_out: Some(1.0),
        audio: AudioEffects {
            loudness_lufs: Some(-14.0),
            ..Default::default()
        },
        ..Effects::default()
    };

    // 3. Plan. `max_duration` must match the output's `-t`, so fades and
    //    timings are computed for the real output length.
    let mut comp = Composition::single(info.stream_info());
    comp.max_duration = Some(60.0);
    let plan = effects::plan(&fx, &comp)?;
    for note in &plan.notes {
        println!("note: {note}");
    }
    println!("expected length: {:?} s", plan.output_duration);

    // 4. Attach the graph and maps, then choose the encoding.
    let pipeline = Pipeline::new().input(Input::new(input)).output(
        plan.apply(Output::new(output))
            .duration("60")
            .video_codec("libx264")
            .crf(21)
            .preset("medium")
            .pixel_format("yuv420p")
            .audio_codec("aac")
            .audio_bitrate("160k"),
    );
    println!("running: {}", pipeline.to_command_string());
    let report = pipeline.run_blocking(&RunOptions::default(), |_| {})?;
    println!("wrote {:?} in {:.1}s", report.output_paths, report.elapsed_secs);
    Ok(())
}

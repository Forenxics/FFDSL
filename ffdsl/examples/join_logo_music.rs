//! A composition: join clips, put a logo in the corner and mix music under
//! the original sound.
//!
//! ```text
//! cargo run -p ffdsl --example join_logo_music -- <out.mp4> <logo.png> <music> <clip1> <clip2> [more clips...]
//! ```
//!
//! The one rule to remember: add the pipeline's inputs in `Composition`
//! order (main clip, appended clips, overlay image, audio track), because
//! the planned graph refers to them by index.

use ffdsl::effects::{
    self, AudioTrack, AudioTrackMode, Composition, Effects, Fit, FitMode, ImageOverlay, Position, StreamInfo,
};
use ffdsl::{Input, Output, Pipeline, ProbeOptions, RunOptions};

fn probe(path: &str) -> Result<StreamInfo, ffdsl::FfmpegError> {
    Ok(ffdsl::probe_blocking(path, &ProbeOptions::default())?.stream_info())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [out, logo, music, clips @ ..] = args.as_slice() else {
        return Err("usage: join_logo_music <out.mp4> <logo.png> <music> <clip1> <clip2> [...]".into());
    };
    if clips.len() < 2 {
        return Err("give at least two clips to join".into());
    }

    let comp = Composition {
        main: probe(&clips[0])?,
        append: clips[1..].iter().map(|c| probe(c)).collect::<Result<_, _>>()?,
        overlay: Some((
            ImageOverlay {
                path: logo.clone(),
                position: Some(Position::BottomRight),
                width_fraction: Some(0.12),
                opacity: Some(0.85),
                margin: None,
            },
            probe(logo)?,
        )),
        audio_track: Some((
            AudioTrack {
                path: music.clone(),
                mode: AudioTrackMode::Mix,
                volume_db: Some(-14.0),
            },
            probe(music)?,
        )),
        ..Composition::default()
    };

    // Every clip is fitted to the same frame with the same mode before the join.
    let fx = Effects {
        fit: Some(Fit {
            width: 1280,
            height: 720,
            mode: FitMode::Blur,
            bar_color: None,
        }),
        fade_in: Some(0.5),
        fade_out: Some(1.0),
        ..Effects::default()
    };
    let plan = effects::plan(&fx, &comp)?;
    for note in &plan.notes {
        println!("note: {note}");
    }

    // Inputs in Composition order: clips, then the logo, then the music.
    let mut pipeline = Pipeline::new();
    for clip in clips {
        pipeline = pipeline.input(Input::new(clip));
    }
    pipeline = pipeline.input(Input::new(logo)).input(Input::new(music));
    let pipeline = pipeline.output(
        plan.apply(Output::new(out))
            .video_codec("libx264")
            .crf(22)
            .pixel_format("yuv420p")
            .audio_codec("aac"),
    );

    println!("expected length: {:?} s", plan.output_duration);
    let report = pipeline.run_blocking(&RunOptions::default(), |_| {})?;
    println!("wrote {:?} in {:.1}s", report.output_paths, report.elapsed_secs);
    Ok(())
}

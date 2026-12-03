//! Build ffmpeg commands without running anything, and print exactly what
//! would run. Needs no ffmpeg and no files.
//!
//! ```text
//! cargo run -p ffdsl --example build_and_preview
//! ```
//!
//! Building is pure: a `Pipeline` is a value you can inspect, test and
//! print. Nothing touches the disk until you call one of the `run` methods.

use ffdsl::{Input, Output, Pipeline};

fn main() {
    // Re-encode to H.264 + AAC at constant quality.
    show(
        "transcode",
        &Pipeline::new().input(Input::new("in.mov")).output(
            Output::new("out.mp4")
                .video_codec("libx264")
                .crf(23)
                .preset("medium")
                .audio_codec("aac")
                .audio_bitrate("160k"),
        ),
    );

    // Cut 30 s starting at 1:15 without re-encoding. A seek on the *input*
    // is fast; with stream copy the cut snaps to the nearest keyframe.
    show(
        "cut",
        &Pipeline::new().input(Input::new("talk.mp4").seek("00:01:15")).output(
            Output::new("talk_clip.mp4")
                .duration("30")
                .video_codec("copy")
                .audio_codec("copy"),
        ),
    );

    // Overwriting is opt-in: the default is `-n`, and the runner refuses an
    // existing output before ffmpeg starts. `.overwrite(true)` gives `-y`.
    show(
        "replace",
        &Pipeline::new()
            .input(Input::new("in.mp4"))
            .output(Output::new("out.mp4").video_codec("libx264"))
            .overwrite(true),
    );

    // Flags the builder doesn't model: `global_arg` (before all inputs),
    // `Input::raw_arg` (before that input's -i), `Output::raw_arg` (before the
    // output path). Values are separate argv items, so nothing needs quoting.
    show(
        "escape hatches",
        &Pipeline::new()
            .global_arg("-threads", "4")
            .input(Input::new("in.mp4"))
            .output(
                Output::new("out.mkv")
                    .video_codec("copy")
                    .audio_codec("copy")
                    .raw_arg("-metadata", "title=Holiday 2026 \"final\""),
            ),
    );
}

fn show(name: &str, p: &Pipeline) {
    println!("== {name}");
    // The pipeline's own arguments.
    println!("args : {:?}", p.to_args());
    // Exactly what runs: program, fixed runtime flags, then the arguments.
    println!("argv : {:?}", p.argv());
    // The same, quoted for this platform's shell (for display only; the
    // runner never uses a shell).
    println!("shell: {}\n", p.to_command_string());
}

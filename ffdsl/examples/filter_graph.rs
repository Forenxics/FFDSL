//! Build a raw filter graph with typed nodes: picture-in-picture plus a
//! caption. Shows label wiring, automatic escaping and validation.
//!
//! ```text
//! cargo run -p ffdsl --example filter_graph                      # print only
//! cargo run -p ffdsl --example filter_graph -- <main> <inset> <out.mp4>
//! ```
//!
//! Prefer the named effects (`social_cut` example) for common jobs; use a
//! `FilterGraph` when you need a filter they don't cover.

use ffdsl::{FilterGraph, FilterNode, Input, Output, Pipeline, RunOptions};

/// `drawtext`'s font: a system font file on Windows, a fontconfig name
/// elsewhere (the same choice the named `text` effect makes).
const FONT: (&str, &str) = if cfg!(windows) {
    ("fontfile", "C:/Windows/Fonts/arial.ttf")
} else {
    ("font", "Sans")
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Inputs are referred to as `<input index>:<stream type>`; each node's
    // output gets a label that a later node consumes exactly once.
    let graph = FilterGraph::new()
        .node(
            FilterNode::new("scale")
                .input("1:v")
                .arg("w", "iw/3")
                .arg("h", "-2")
                .output("inset"),
        )
        .node(
            FilterNode::new("overlay")
                .input("0:v")
                .input("inset")
                .arg("x", "W-w-24")
                .arg("y", "24")
                .output("pip"),
        )
        .node(
            FilterNode::new("drawtext")
                .input("pip")
                // Name the font explicitly: Windows ffmpeg builds often lack a
                // fontconfig setup, and drawtext then crashes looking for one.
                .arg(FONT.0, FONT.1)
                // Any text is fine: quotes, colons, brackets, backslashes and
                // Unicode are escaped for both of ffmpeg's parsing levels.
                .arg("text", "Live: Zürich 10:00 [cam 2], it's \"on\"")
                .arg("fontsize", "36")
                .arg("fontcolor", "white")
                .arg("box", "1")
                .arg("boxcolor", "black@0.5")
                .arg("x", "24")
                .arg("y", "h-th-24")
                .output("v"),
        );
    println!("filter_complex: {}\n", graph.to_filter_complex()?);

    // Validation happens before anything runs: an input label nobody
    // produced is an error, not a confusing ffmpeg failure later.
    let broken = FilterGraph::new().node(FilterNode::new("scale").input("typo").arg("w", "640").output("v"));
    match broken.to_filter_complex() {
        Err(e) => println!("rejected as expected: {e}\n"),
        Ok(g) => println!("unexpectedly accepted: {g}\n"),
    }

    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [main, inset, out] = args.as_slice() {
        let pipeline = Pipeline::new().input(Input::new(main)).input(Input::new(inset)).output(
            Output::new(out)
                .filter_graph(&graph)? // validated again when attached
                .map("[v]") // the graph's output
                .map("0:a") // audio of the main input, untouched
                .video_codec("libx264")
                .pixel_format("yuv420p")
                .audio_codec("aac"),
        );
        let report = pipeline.run_blocking(&RunOptions::default(), |_| {})?;
        println!("wrote {:?} in {:.1}s", report.output_paths, report.elapsed_secs);
    }
    Ok(())
}

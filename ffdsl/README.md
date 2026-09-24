# ffdsl

A typed Rust DSL for building and running [ffmpeg](https://ffmpeg.org)
pipelines.

`ffdsl` doesn't reimplement ffmpeg. It gives you a typed builder over the
command-line grammar (inputs, outputs, filter graphs) that lowers to an exact
argument vector. A runner then executes the real `ffmpeg`/`ffprobe` binaries.
Nothing ever goes through a shell.

## Requirements

- `ffmpeg` and `ffprobe` on `PATH` (not bundled).
- Rust 1.82+.

## What the runner guarantees

- **No hangs on prompts.** The child's stdin is null and `-nostdin` is always
  passed, so ffmpeg can't wait for input.
- **No accidental overwrites.** If an output file exists and overwriting
  wasn't allowed, the run fails with `FfmpegError::OutputExists` *before*
  ffmpeg starts. (ffmpeg's own `-n` exits with status 0 after refusing,
  which would look like success.)
- **Timeouts and cancellation.** `RunOptions::timeout` / `ProbeOptions::timeout`
  kill a run that overruns. Dropping the future (e.g. a cancelled request)
  kills the process too.
- **No orphans.** The child is always killed and reaped, on every exit path.
- **Useful, safe errors.** The last 8 KB of stderr, cut at whole lines, is
  included in errors. Non-UTF-8 or multi-byte log text can't cause a panic.
- **Structured progress** from ffmpeg's machine-readable `-progress` output.

## Building a command

```rust
use ffdsl::{Input, Output, Pipeline};

let pipeline = Pipeline::new()
    .input(Input::new("in.mp4"))
    .output(Output::new("out.mp4").video_codec("libx264").crf(23).audio_codec("aac"));

// The pipeline's own arguments. `-n` = never overwrite (`.overwrite(true)` gives `-y`).
assert_eq!(
    pipeline.to_args(),
    ["-n", "-i", "in.mp4", "-c:v", "libx264", "-crf", "23", "-c:a", "aac", "out.mp4"]
);

// Exactly what runs: program, fixed runtime flags, then the arguments above.
println!("{:?}", pipeline.argv());
// ["ffmpeg", "-hide_banner", "-nostdin", "-nostats", "-loglevel", "warning",
//  "-progress", "pipe:1", "-n", "-i", "in.mp4", ...]

// The same, quoted for display in the current platform's shell.
println!("{}", pipeline.to_command_string());
```

`to_args()` contains the pipeline's own arguments. `argv()` is what actually
runs; use it wherever exactness matters.

## Trimming and resizing

```rust
use ffdsl::{Input, Output, Pipeline};

let pipeline = Pipeline::new()
    .input(Input::new("in.mp4").seek("00:00:10"))
    .output(
        Output::new("clip.mp4")
            .duration("5")
            .resolution("1280x720")
            .video_codec("libx264")
            .overwrite(true),
    );
assert_eq!(
    pipeline.to_args(),
    ["-y", "-ss", "00:00:10", "-i", "in.mp4", "-t", "5", "-s", "1280x720", "-c:v", "libx264", "clip.mp4"]
);
```

## Filter graphs

```rust
use ffdsl::{FilterGraph, FilterNode, Input, Output, Pipeline};

let graph = FilterGraph::new()
    .node(FilterNode::new("scale").input("0:v").arg("w", "1280").arg("h", "-2").output("scaled"))
    .node(
        FilterNode::new("drawtext")
            .input("scaled")
            .arg("text", "Zürich: 10:00, day 1") // escaped for you
            .output("v"),
    );

let pipeline = Pipeline::new().input(Input::new("in.mp4")).output(
    Output::new("out.mp4")
        .filter_graph(&graph)? // validated before it's attached
        .map("[v]")
        .map("0:a"),
);
# Ok::<(), ffdsl::FilterGraphError>(())
```

Before rendering, the graph is checked:
- filter names and option keys are identifiers;
- every input label was produced by an earlier node (stream specifiers like
  `0:v` are always fine);
- no label is produced twice or consumed twice (use `split` to fan out).

Option values may contain anything. They are escaped for both of ffmpeg's
parsing levels, and the tests round-trip awkward values through real ffmpeg:
quotes, backslashes, Windows paths, `:,;[]`, Unicode, and the empty string.

## Running

```rust,no_run
# async fn example() -> Result<(), ffdsl::FfmpegError> {
use std::time::Duration;
use ffdsl::{Input, Output, Pipeline, RunOptions};

let pipeline = Pipeline::new()
    .input(Input::new("in.mp4"))
    .output(Output::new("out.mp4").video_codec("libx264").crf(23));

let report = pipeline
    .run_with(RunOptions::with_timeout(Duration::from_secs(600)), |p| {
        if let Some(t) = p.time_secs {
            eprintln!("at {t:.1}s, speed {:?}", p.speed);
        }
    })
    .await?;
println!("done in {:.1}s: {:?}", report.elapsed_secs, report.output_paths);
# Ok(())
# }
```

`run()` is the no-options form. `run_blocking()` is for code without an
async runtime.

## Probing

```rust,no_run
# async fn example() -> Result<(), ffdsl::FfmpegError> {
use std::time::Duration;
use ffdsl::ProbeOptions;

let info = ffdsl::probe_with("in.mp4", ProbeOptions { timeout: Some(Duration::from_secs(30)) }).await?;
println!("{:?}, {:?}s", info.format_name, info.duration_secs);
for s in &info.streams {
    println!("  #{} {:?} {:?} {:?}x{:?}", s.index, s.codec_type, s.codec_name, s.width, s.height);
}
# Ok(())
# }
```

## Escape hatches

For flags the builder doesn't model yet:
- `Input::raw_arg(flag, value)` adds a flag before the input's `-i`;
- `Output::raw_arg(flag, value)` adds a flag before the output path;
- `Pipeline::global_arg(flag, value)` adds a flag before all inputs.

`Input::protocol_whitelist("file")` restricts an input to local-file reads.

## Tests

`cargo test` runs the unit tests plus end-to-end tests (`tests/ffmpeg.rs`)
against the real binaries, using ffmpeg's generated `lavfi` test sources, so
no fixture files are needed. If ffmpeg isn't installed, the end-to-end tests
pass without running.

## Out of scope

- Filter-graph presets (denoise, watermark, …) as library entries: planned
  for v2.
- In-process decoding: this wraps the ffmpeg binary rather than linking
  libav.
- Sandboxing untrusted callers: this crate trusts its caller. See
  `ffdsl-mcp` for the policy layer used when an LLM is the caller.

# Using the ffdsl library

`ffdsl` is the Rust library at the core of FFDSL: a typed DSL that builds
ffmpeg commands as values, checks them, and runs the real `ffmpeg` with
timeouts, cancellation, overwrite protection and live progress. This guide
is for people and AI models writing programs with it. The
[examples](../ffdsl/examples) are complete, runnable programs to start from;
the [API reference](../ffdsl/README.md) has more detail on each part.

- [Can an AI model use the library directly?](#can-an-ai-model-use-the-library-directly)
- [Set up a project](#set-up-a-project)
- [How it fits together](#how-it-fits-together)
- [The examples](#the-examples)
- [API map](#api-map)
- [Errors](#errors)
- [Rules for programs that run ffmpeg](#rules-for-programs-that-run-ffmpeg)
- [Instructions for a coding agent](#instructions-for-a-coding-agent)
- [Troubleshooting](#troubleshooting)

## Can an AI model use the library directly?

**Yes, by writing a Rust program that uses it.** A model can't call a Rust
library the way it calls a tool; it writes code against the library, then
compiles and runs it. So it needs an environment that can run `cargo`: a
coding agent such as Claude Code, Cursor or Codex, working in a project
on your computer.

|  | The library (`ffdsl`) | The MCP server (`ffdsl-mcp`) |
|---|---|---|
| How the model uses it | Writes and runs a Rust program | Calls 16 tools from a chat |
| Needs | Rust, `cargo` and a coding agent | Any MCP app (Claude Desktop, Clobster, …) |
| Good for | Batch jobs, repeatable scripts, custom tools and apps, anything the tools don't offer | Interactive editing, one-off jobs |
| Safety rules | **None of its own:** the program runs with your permissions | Allowed folders, media-only files, approvals and 2FA for settings |

The MCP server is this library plus a security layer. When a model *writes*
an ffdsl program you are trusting that program the way you trust any code:
read what it will do (every pipeline can print its exact command first),
and run it on copies or in a scratch folder until you are happy with it.

## Set up a project

```sh
cargo new media-tool
cd media-tool
```

Add the library to `Cargo.toml`, pinned to a release tag:

```toml
[dependencies]
ffdsl = { git = "https://github.com/Forenxics/FFDSL", tag = "ffdsl-v0.4.1" }
# Only for async programs (see examples/async_progress.rs):
tokio = { version = "1", features = ["rt-multi-thread", "macros", "time"] }
```

With a local clone, use `ffdsl = { path = "../FFDSL/ffdsl" }` instead. You
also need `ffmpeg` and `ffprobe` on `PATH` (see
[Getting started](GETTING_STARTED.md#1-install-the-prerequisites)).

To try the examples in the repository itself:

```sh
cargo run -p ffdsl --example make_test_media -- samples    # sample clips, music and a logo
cargo run -p ffdsl --example social_cut -- samples/clip_a.mp4 samples/social.mp4 "Hello"
```

## How it fits together

```text
 Input("in.mov").seek("10")  ─┐
 Input("logo.png")           ─┼─▶ Pipeline ──▶ argv (exact) ──▶ run_blocking / run_with ──▶ RunReport
 Output("out.mp4").crf(23)   ─┘      │                              │ progress callbacks
                                     └─ to_command_string() (display)  └ timeout, cancel, no overwrite

 probe("in.mov") ─▶ MediaInfo ─▶ .stream_info() ─▶ Composition ─┐
 Effects { fit, text, fades, audio, … } ────────────────────────┼─▶ effects::plan ─▶ Plan ─▶ plan.apply(Output)
                                                                 └ (plan_with + Resources for optional components)
```

1. **Build:** `Input`s and `Output`s go into a `Pipeline`. Building is pure:
   nothing runs and nothing touches the disk.
2. **Check:** `argv()` is exactly what will run (no shell is ever involved);
   `to_command_string()` is the same, quoted for display. Print it before
   running anything new.
3. **Run:** `run_blocking` (no async runtime needed) or `run`/`run_with`
   (async). Both refuse to overwrite existing outputs unless you allowed
   it, enforce the timeout you give, and report progress.
4. **Higher level:** `effects::plan` turns named effects (fit, fades, text,
   loudness, …) and extra inputs (joined clips, logo, music) into a filter
   graph and stream maps; `recipes` builds whole pipelines for thumbnails,
   contact sheets, GIFs and audio.

## The examples

All in [`ffdsl/examples`](../ffdsl/examples); run with
`cargo run -p ffdsl --example <name> -- <arguments>`. Each one prints its
usage when run without arguments. `cargo test` builds them all, so they
stay in step with the library.

| Example | Shows | Arguments |
|---|---|---|
| [`make_test_media`](../ffdsl/examples/make_test_media.rs) | Generating media from ffmpeg's `lavfi` test sources; re-runs are safe | `<folder>` |
| [`build_and_preview`](../ffdsl/examples/build_and_preview.rs) | Building commands and printing `to_args`, `argv`, `to_command_string`; overwrite; `raw_arg`/`global_arg` | none (needs no ffmpeg) |
| [`probe_info`](../ffdsl/examples/probe_info.rs) | `probe_blocking` with a timeout; reading streams; `stream_info()` | `<file>` |
| [`transcode`](../ffdsl/examples/transcode.rs) | A blocking run with a percentage progress line, a timeout and matching on `FfmpegError` | `<in> <out.mp4>` |
| [`filter_graph`](../ffdsl/examples/filter_graph.rs) | A typed `FilterGraph` (picture-in-picture + caption), automatic escaping, validation errors | `[<main> <inset> <out.mp4>]` |
| [`social_cut`](../ffdsl/examples/social_cut.rs) | Named effects: vertical 1080×1920 with blurred fill, title, fades, loudness; `max_duration` | `<in> <out.mp4> [title]` |
| [`join_logo_music`](../ffdsl/examples/join_logo_music.rs) | A `Composition`: joined clips, logo overlay, music mix; input order | `<out.mp4> <logo.png> <music> <clip1> <clip2> …` |
| [`recipes`](../ffdsl/examples/recipes.rs) | Thumbnail, contact sheet, GIF and audio; carrying on after a failure | `<video> <folder>` |
| [`batch_folder`](../ffdsl/examples/batch_folder.rs) | Converting a folder: skip done files, continue after errors, delete partial outputs, exit code | `<in-folder> <out-folder> [crf]` |
| [`async_progress`](../ffdsl/examples/async_progress.rs) | Async run with tokio; cancelling by dropping the future (`tokio::time::timeout`); cleaning up | `<in> <out.mp4> [give-up-secs]` |
| [`stabilise`](../ffdsl/examples/stabilise.rs) | Optional-component effects with `plan_with` + `Resources`; running a plan's pre-passes | `<in> <out.mp4>` (needs vid.stab) |

## API map

| You want to | Use |
|---|---|
| Describe an input file | `Input::new(path)`, then `.seek("10.5")`, `.format("lavfi")`, `.frame_rate("30")`, `.stream_loop(n)`, `.protocol_whitelist("file")`, `.raw_arg(flag, value)` |
| Describe an output file | `Output::new(path)`, then `.video_codec`, `.audio_codec`, `.crf`, `.preset`, `.video_bitrate`, `.audio_bitrate`, `.resolution`, `.frame_rate`, `.pixel_format`, `.duration`, `.map`, `.filter_complex`, `.filter_graph(&graph)?`, `.overwrite`, `.raw_arg` |
| Put them together | `Pipeline::new().input(…).output(…)`; `.overwrite(true)` for all outputs; `.global_arg(flag, value)`; `.env(name, value)` for the ffmpeg process |
| See the command | `pipeline.argv()` (exact), `pipeline.to_args()` (without the fixed flags), `pipeline.to_command_string()` (display) |
| Run it | `run_blocking(&RunOptions, \|p\| …)`; async: `run()`, `run_with_progress(cb)`, `run_with(RunOptions, cb)` |
| Limit run time | `RunOptions::with_timeout(Duration)`; `ProbeOptions { timeout: Some(…) }` |
| Follow progress | the callback's `ProgressEvent`: `time_secs`, `speed`, `frame`, `fps`, `bitrate_kbps`, `total_size_bytes`, `is_end` |
| Inspect a file | `probe_blocking(path, &ProbeOptions)`; async `probe(path)`, `probe_with(path, options)` → `MediaInfo` (`format_name`, `duration_secs`, `streams`, …) |
| Apply named effects | `effects::plan(&Effects, &Composition)` → `Plan`; then `plan.apply(Output)`. Read `plan.notes`, `plan.output_duration` |
| Join clips, add a logo or music | `Composition { main, append, overlay, audio_track, max_duration, main_start }`; add inputs in that order |
| Use optional components | `effects::plan_with(&fx, &comp, &Resources { … })`; run `plan.pre_passes` first; `plan.needs_vulkan` |
| Write a raw filter graph | `FilterGraph::new().node(FilterNode::new("scale").input("0:v").arg("w", "1280").output("v"))`; `to_filter_complex()?` validates |
| Common one-call jobs | `recipes::thumbnail`, `contact_sheet`, `gif`, `extract_audio` → `Pipeline` |

`Effects` fields: `fit` (`Fit { width, height, mode: Bars|Blur|Crop|Stretch, bar_color }`),
`rotate`, `speed`, `reverse`, `color`, `look`, `denoise`, `sharpen`,
`vignette`, `grain`, `text` (`TextOverlay { text, position, size, color,
background, start, end }`), `fade_in`, `fade_out`, `audio`
(`AudioEffects { volume_db, loudness_lufs, denoise, bass_db, treble_db,
mute, pitch_semitones, plugins }`), and, with `plan_with`, `stabilise`,
`lens_correction`, `hdr_to_sdr` and `video_plugins`. Every field is optional;
start from `Effects::default()` and set what you need. The allowed ranges are
in the field docs (`cargo doc -p ffdsl --open`).

## Errors

| Error | From | Meaning and what to do |
|---|---|---|
| `FfmpegError::OutputExists { paths }` | running | An output already exists. **Checked before ffmpeg starts, so nothing changed.** Pick another name or use `.overwrite(true)` deliberately. |
| `FfmpegError::NonZeroExit { status, stderr_tail, .. }` | running, probing | ffmpeg failed; `stderr_tail` is the end of its log and says why (missing codec, bad file, invalid option…). |
| `FfmpegError::TimedOut { secs, .. }` | running, probing | The timeout was reached; the process was killed. |
| `FfmpegError::Cancelled` | running | The run was cancelled; the process was killed. |
| `FfmpegError::Spawn { .. }` | running, probing | `ffmpeg`/`ffprobe` couldn't start: usually not installed or not on `PATH`. |
| `FfmpegError::ProbeParse` | probing | ffprobe's output couldn't be read (rare; a damaged file). |
| `effects::EffectsError` | planning | An effect value is out of range or can't apply (e.g. `stabilise` with `plan`, odd frame sizes, `reverse` over 60 s). The message says which field. |
| `recipes::RecipeError` | recipes | A recipe parameter is invalid (wrong output extension, zero size…). |
| `FilterGraphError` | `to_filter_complex`, `filter_graph` | The graph is wired wrong: an undefined or reused label, an invalid filter name. |

All implement `std::error::Error`, so `Box<dyn std::error::Error>` and `?`
work everywhere, as in the examples.

## Rules for programs that run ffmpeg

These apply to programs written by people and by models. Each is shown in
an example.

1. **Probe before you plan.** Effects and joins need real sizes, durations
   and audio presence; take them from `probe` and `stream_info()`, never
   guess. *(social_cut, join_logo_music)*
2. **Print the command before the first real run.** `to_command_string()`
   shows exactly what will happen. *(build_and_preview)*
3. **Never overwrite by default.** Leave `overwrite` off unless the user
   asked to replace a file; handle `OutputExists` as "nothing changed".
   *(transcode)*
4. **Always set timeouts** on runs and probes. *(transcode, probe_info)*
5. **Add inputs in `Composition` order:** main, appended clips, overlay
   image, audio track. The plan refers to inputs by position.
   *(join_logo_music)*
6. **Keep `Composition::max_duration` equal to the output's `.duration()`**,
   so fades and timings are computed for the real length. *(social_cut)*
7. **Prefer named effects to raw filter graphs**; use a `FilterGraph` for
   what effects don't cover, never a hand-written string. *(filter_graph)*
8. **Encode for playback:** with filters, set `.pixel_format("yuv420p")`;
   `"copy"` codecs can't be combined with filters on that stream.
9. **Never build shell commands.** The runner passes `argv` directly;
   unusual flags go through `raw_arg`/`global_arg` as separate items.
10. **Clean up after failures:** delete a partial output you created, and
    the work files of pre-passes. *(batch_folder, async_progress, stabilise)*
11. **Use `protocol_whitelist("file")` for files you didn't make**, so a
    crafted file can't make ffmpeg fetch from the network. *(transcode,
    batch_folder)*
12. **Read `plan.notes`** and tell the user, e.g. "not every clip has audio".

## Instructions for a coding agent

Paste this into the project's `CLAUDE.md` / `AGENTS.md` (or your prompt) when
you want a model to write ffdsl programs:

```markdown
## Media processing with ffdsl

- Use the `ffdsl` crate (https://github.com/Forenxics/FFDSL, docs/LIBRARY_GUIDE.md) for
  anything involving ffmpeg. Never call ffmpeg through a shell or build command strings.
- Start from the closest program in ffdsl/examples/ and keep its structure.
- Probe inputs with ffdsl::probe_blocking (30 s timeout) before planning effects.
- Prefer ffdsl::effects (Effects + effects::plan + plan.apply) over raw filter graphs.
- Before running a new pipeline, print pipeline.to_command_string() and show it to me.
- Never set overwrite(true) unless I asked to replace that file. Treat
  FfmpegError::OutputExists as "nothing changed".
- Always use RunOptions::with_timeout; delete partial outputs after a failure.
- Write outputs to a new file or folder; never modify the original media.
- Test on short clips first (examples/make_test_media.rs creates some).
```

## Troubleshooting

| Problem | Fix |
|---|---|
| `drawtext` crashes on Windows with *Fontconfig error: Cannot load default config file* | Name the font: `.arg("fontfile", "C:/Windows/Fonts/arial.ttf")` (the named `text` effect does this for you). *(filter_graph)* |
| `Spawn` error, *is it installed and on PATH?* | Install ffmpeg and open a new terminal; `ffmpeg -version` must work in the same environment that runs your program. |
| `effects::plan` refuses `stabilise`, `lens_correction`, `hdr_to_sdr`, `video_plugins`, `pitch_semitones` | They need `plan_with` and a `Resources` value saying what is available. *(stabilise)* |
| `NonZeroExit` with *Unknown encoder* or *No such filter* | Your ffmpeg build lacks it; `ffmpeg -encoders` / `ffmpeg -filters` list what you have. The gyan.dev *full* build has everything the examples use. |
| The output exists after a cancelled run | Cancelling stops ffmpeg but doesn't delete what it wrote; remove it (on Windows, retry briefly while the process exits). *(async_progress)* |
| A cut with `"copy"` starts early | Stream copy can only cut at keyframes; re-encode for an exact cut. |

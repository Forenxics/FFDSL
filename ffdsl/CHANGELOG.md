# Changelog

All notable changes to `ffdsl` are documented here. Format loosely follows
[Keep a Changelog](https://keepachangelog.com/); versioning follows
[SemVer](https://semver.org/), independent of `ffdsl-mcp`'s version.

## [Unreleased]

### Added
- Eleven runnable examples in `examples/` (`cargo run -p ffdsl --example
  <name>`): building and previewing commands, probing, transcoding with
  progress and error handling, typed filter graphs, named effects,
  compositions (join + logo + music), recipes, batch conversion of a folder,
  async runs with cancellation, optional-component effects with pre-passes,
  and generating test media. All were run against ffmpeg 9.1.
- `docs/LIBRARY_GUIDE.md`: how to use the crate, including from programs
  written by AI models.

## [0.4.1] - 2026-12-03

### Fixed
- `append` ignored `fit.mode` and `fit.bar_color`: every joined clip was
  scaled with plain black bars, so `blur`, `crop` and `stretch` (and a bar
  colour) silently had no effect on joined videos. Each clip is now fitted
  with the requested mode before the join; without a `fit`, clips still get
  black bars at the main input's size. The fit code is shared
  (`fit_into`) by single inputs and joined clips.

## [0.4.0] - 2026-12-01

### Added
- `effects::plan_with(&Effects, &Composition, &Resources)`: effects that
  need optional components, each refused with a clear message when its
  `Resources` entry is missing (`plan()` is `plan_with()` without any):
  - `stabilise` (vid.stab): adds a `PrePass` (analysis) to the plan and
    corrects first in the chain; not with `append`.
  - `lens_correction` (lensfun) with a caller-supplied database folder.
  - `hdr_to_sdr` (libplacebo tone mapping); `Plan::needs_vulkan` tells the
    caller to create a Vulkan device.
  - `video_plugins` (frei0r) and `audio.plugins` (LADSPA): plain names
    only, checked against the installed list.
  - `audio.pitch_semitones` (rubberband); with rubberband available,
    `speed` uses it instead of `atempo`.
- `Plan::pre_passes`, `Plan::needs_vulkan`, `Resources`, `PrePass`,
  `LensCorrection`, `VideoPlugin`, `AudioPlugin`.
- `Pipeline::env(name, value)` / `env_vars()`: environment variables for the
  ffmpeg process (the runner's `ExecOptions` gained `env`).
- `TextOverlay` derives `Default`.
- Real-ffmpeg tests: two-pass stabilise, rubberband speed+pitch,
  libplacebo HDR10 → SDR (skipped where the filter or Vulkan is missing).

### Changed
- `Plan` has two new fields (`pre_passes`, `needs_vulkan`); code that builds
  a `Plan` with a struct literal must set them.

## [0.3.0] - 2026-09-24

### Added
- `effects` module: named, validated effect presets compiled into a filter
  graph by `effects::plan(&Effects, &Composition) -> Plan`.
  - Fit & frame: `fit` (bars, blur fill, crop, stretch), `rotate`/flip.
  - Fades & speed: `fade_in`, `fade_out`, `speed` (0.25–4, `atempo` keeps
    pitch), `reverse` (sources ≤ 60 s).
  - Look & clean-up: `color`, `look` (black & white, sepia), `denoise`,
    `sharpen`, `vignette`, `grain`.
  - Text & audio: timed/positioned `text` overlays (`drawtext` with
    `expansion=none`), audio volume, loudness (`loudnorm`), denoise, bass,
    treble, mute.
  - Multi-input `Composition`: appended clips (`concat`, each scaled to
    one frame), an image overlay, and an audio track (mix or replace).
  - `Plan` carries the graph, maps, expected output duration and notes;
    `Plan::apply(Output)` attaches it.
- `recipes` module: `thumbnail`, `contact_sheet`, `gif` (palettegen +
  paletteuse) and `extract_audio`.
- `MediaInfo::stream_info()` (probe → planner input) and
  `MediaInfo::audio_codec()`.
- `schema` feature (default on): serde + JSON Schema derives on the effect
  types.
- Real-ffmpeg tests for every effect group and recipe.

## [0.2.0] - 2026-09-22

Fixes every finding in `../AUDIT.md` that concerns this crate. Breaking
changes are marked **(breaking)**.

### Fixed
- **H1**: a run no longer hangs when an output exists and overwrite is off.
  The child's stdin is null, and `-nostdin` plus `-n` are always passed.
  Existing outputs are refused with `FfmpegError::OutputExists` before
  ffmpeg starts, because ffmpeg's `-n` exits 0.
- **H2**: collecting stderr can no longer panic on multi-byte text, and
  the ffmpeg child is always killed and reaped, even on error paths.
- **M1**: stdin inputs (`-`) can no longer hang a run.
- **M2**: added timeouts (`RunOptions`, `ProbeOptions`). Dropping a run or
  probe future now kills the process.
- **M4**: `to_command_string()` now quotes arguments for the current
  platform's shell. `argv()` returns the exact vector that runs.
- **M5**: filter option values are escaped for both of ffmpeg's parsing
  levels. Filter names, option keys and labels are validated. Tests verify
  the escaping against real ffmpeg.
- **L6**: a label consumed twice is now rejected. Docs no longer claim nodes
  are chained with `,`.
- **L7**: progress fields are real `Option`s (`None` when ffmpeg reports
  `N/A`).

### Changed
- **(breaking)** Replaced `ffmpeg-sidecar` and the `ffprobe` crate with a
  small built-in runner using `std::process` (fixes L3/L4 too). The
  `download_ffmpeg` feature no longer exists.
- **(breaking)** `Pipeline::to_args()` now always contains `-y` or `-n`.
- **(breaking)** `FfmpegError` redone: `Spawn { program, source }`,
  `NonZeroExit { program, .. }`, `OutputExists`, `TimedOut`, `Cancelled`,
  `ProbeParse`, `Internal`. The never-produced `InvalidPath` and
  `FilterGraph` variants are gone (L2).
- **(breaking)** `ProgressEvent`: `frame`/`total_size_bytes` are `u64`,
  `fps`/`bitrate_kbps`/`speed` are `f64`; added `total_size_bytes`, `is_end`.
- **(breaking)** `RunReport`: added `argv` and `elapsed_secs`.
- **(breaking)** `FilterGraphError` has new variants (`LabelConsumedTwice`,
  `InvalidName`).
- Progress is read from ffmpeg's machine-readable `-progress pipe:1`
  output instead of scraped from stderr.
- `StreamInfo` gained `pix_fmt`, `avg_frame_rate`, `duration_secs`,
  `bit_rate_bps`. `sample_rate` is now a number.
- `tokio` features trimmed to `rt` (L4). MSRV declared: 1.82.

### Added
- `Pipeline::exec_args()`, `argv()`, `blocked_outputs()`; `is_local_path()`.
- `Pipeline::run_with()` and `run_blocking()`; `probe_with()` and
  `probe_blocking()`.
- `Output::filter_graph(&FilterGraph)` (validated) and
  `Input::protocol_whitelist()`.
- End-to-end tests against real ffmpeg (`tests/ffmpeg.rs`), no fixture files
  needed (L8).

## [0.1.0] - 2026-09-22

- Initial version: `Input`/`Output`/`Pipeline` builders, `FilterGraph`,
  execution via `ffmpeg-sidecar`, and probing via the `ffprobe` crate.

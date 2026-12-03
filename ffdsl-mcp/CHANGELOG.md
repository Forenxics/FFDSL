# Changelog

All notable changes to `ffdsl-mcp` are documented here. Format loosely
follows [Keep a Changelog](https://keepachangelog.com/); versioning follows
[SemVer](https://semver.org/), independent of `ffdsl`'s version.

## [0.7.1] - 2026-12-03

### Fixed
- Joining clips (`append`) with `effects.fit` now uses the requested mode
  (`blur`, `crop`, `stretch`) and `bar_color` for every clip, instead of
  plain black bars (ffdsl 0.4.1).

## [0.7.0] - 2026-12-03

### Added
- `settings.env` in ffdsl's data folder (`%LOCALAPPDATA%\ffdsl`; `FFDSL_SETTINGS`
  overrides the path): every setting can be kept there and is shared by all
  apps that run ffdsl. Lookup order: the app's environment, the file, the
  default. A running server reloads it when it changes (and when a timed
  grant expires); an invalid edit is logged and ignored.
- `ffdsl-mcp config` (list), `config set <name|alias> <value>`, `config unset`,
  `config path`, `config log`, `config 2fa enroll|status|disable`.
- Tools `ffmpeg_settings` (every setting, its source and tier) and
  `ffmpeg_settings_change`: the AI asks, the user approves in a window on
  their desktop that shows the server's own description. Harmless changes
  (optional components that only use what the user installed, whisper
  model, GPU filters, timeouts, sidecars, and turning anything off) need
  Approve; changes that widen access (URL inputs, raw `filter_complex`,
  scripts, adding folders) need a TOTP code from an authenticator app
  (RFC 6238; enrolment by QR code in the terminal only; single-use codes;
  5 wrong codes lock for 15 minutes) and last 60 minutes unless `permanent`.
  Terminal-only settings can't be changed by the AI. Chat fallback when no
  window can be shown. Audit log `settings-audit.jsonl`.
- New dependencies: `hmac`, `sha1` (TOTP), `qrcode` (enrolment QR in the
  terminal), `getrandom` (the secret).

### Fixed
- An allowed folder that doesn't exist (e.g. an unplugged drive) no longer
  stops the server from starting, which made all ffdsl tools disappear. It
  is kept (still restricting) and works again once it exists.
- The server now identifies itself as `ffdsl-mcp` with its version (it
  reported the SDK's name, `rmcp`).
- The GPU test runs for every GPU type, so a changed `FFDSL_HW_FILTERS`
  applies without a restart.

## [0.6.0] - 2026-12-01

### Added
- Optional components, off by default, each with an `FFDSL_ENABLE_*`
  setting: `stabilise`, `rubberband`, `libplacebo`, `vmaf` (built into
  ffmpeg), `lensfun`, `whisper`, `frei0r`, `ladspa`, `avisynth`,
  `vapoursynth`. A component is usable only when enabled, compiled into
  ffmpeg and installed (`components.rs`).
- Command line: `ffdsl-mcp install <component> [model]` downloads over
  HTTPS and checks SHA-256 hashes pinned in the code (frei0r 3.7.1, whisper
  models + Silero voice-activity model); lensfun's nightly database has no
  published hash, so its hash is recorded. AviSynth+/VapourSynth install via
  winget. `ffdsl-mcp components` shows each component's state;
  `ffdsl-mcp help`.
- Settings `FFDSL_COMPONENTS_DIR` (default `%LOCALAPPDATA%\ffdsl\components`)
  and `FFDSL_WHISPER_MODEL` (default `base`).
- Effects `stabilise`, `lens_correction`, `hdr_to_sdr`, `video_plugins`,
  `audio.pitch_semitones`, `audio.plugins` (see ffdsl 0.4.0); the server
  supplies the database, plugin folders (`FREI0R_PATH`/`LADSPA_PATH` for the
  ffmpeg process), Vulkan device and work files, and runs the stabilise
  analysis pass first (shown as `pre_commands` in previews).
- Tools `ffmpeg_components` (read-only status), `ffmpeg_transcribe`
  (whisper → `.srt`/`.txt`/`.json`, dry run unless `execute`, replayable)
  and `ffmpeg_compare_quality` (VMAF, PSNR, SSIM via libvmaf).
- `.avs`/`.vpy` script inputs when their component is enabled and the
  runtime opens a test script.
- End-to-end test of every installed component on the real machine
  (stabilise, rubberband, libplacebo, lensfun, frei0r, VMAF, whisper with a
  synthesised sentence).

### Changed
- Depends on ffdsl 0.4.0. Previews gain `pre_commands` and `env`.

## [0.5.0] - 2026-12-01

### Added
- GPU filters in `filter_complex`, allowed per GPU type when that type
  passes a test run on this computer (instead of being blocked as "not
  reviewed"). Each type (Vulkan, OpenCL, QSV, D3D11, D3D12, CUDA, AMF,
  VA-API, VideoToolbox) is tested once, in the background at startup, by
  running `hwupload` → one of its filters → `hwdownload` with the same
  device setup used for requests. Graphs using a GPU type get
  `-init_hw_device <type>=ffdsl_hw -filter_hw_device ffdsl_hw` added; one
  GPU type per graph; `hwupload`/`hwdownload`/`hwmap` are allowed alongside
  a GPU filter. `ffmpeg_list_filters` marks GPU filters accordingly and
  reports each type's test result (`hardware`). New setting
  `FFDSL_HW_FILTERS` (`auto` default, `off`, or a list like `vulkan,qsv`).
  Never allowed: `program_opencl`, `openclsrc`, `xfade_opencl`,
  `libplacebo` (load GPU code from files) and GPU source filters.
- `latticepal` (per-frame palette for RGB→PAL8, useful for GIFs) and
  `gainmap` (HDR gain map from a base/alternate pair; both inputs need a
  tagged transfer, e.g. bt709 and smpte2084) on the software allowlist
  (ffmpeg 9.1+; 99 filters now). Both checked in real 9.1 graphs.

### Changed
- Verified against ffmpeg 9.1 "Gauss" (gyan.dev full build, Windows): every
  test passes, every allowlisted and planner filter is still present, and
  nothing was removed. Of 9.1's other new filters, the GPU ones follow the
  rule above, `lcevc` stays unreviewed, and `ocio` is reported as "reads or
  writes files" because its `config`/`filetransform` options name files.
- `ffmpeg_list_filters`' blocked reasons are now strings (GPU reasons name
  the GPU type).

## [0.4.0] - 2026-09-24

Installed and used from 2026-09-24 but first committed together with 0.5.0
(no separate tag).

### Added
- Job records: every executed job (successful or failed) is recorded
  with its replayable request, argv, ffmpeg/server versions, platform,
  policy, timings, planner warnings, and each input/output's size,
  modification time, SHA-256 and ffprobe summary. An input whose hash
  matches an earlier job's output links to it (`derived_from_job`), so a
  multi-step workflow can be rebuilt. Stored as `<id>.json` (UUID v7) plus
  an append-only `index.jsonl` in the journal folder, and a
  `<output>.ffdsl.json` sidecar next to each successful output. Run
  results gain a `job` object. Settings: `FFDSL_JOURNAL`,
  `FFDSL_JOURNAL_DIR`, `FFDSL_SIDECARS`, `FFDSL_HASH_MAX_MB`.
- Optional `job: {label, group, notes}` on `ffmpeg_build_command`,
  `ffmpeg_run` and the recipe tools, stored in the record.
- `ffmpeg_list_jobs` (read-only): recorded jobs, filtered by text, group
  or status.
- `ffmpeg_get_job`: one record by id or output path; `lineage` adds its
  ancestors; `format: "markdown"` renders a step-by-step report that
  `save_to` can save as a new `.md` inside the allowed folders.
- `ffmpeg_replay_job`: repeat a recorded job, changed by an RFC 7396
  merge patch; dry run unless `execute: true`; `overwrite` resets to
  false; the new record links back with `replay_of`.
- `ffmpeg_list_filters` (read-only): runs `ffmpeg -filters` and marks each
  filter allowed or blocked for `filter_complex`, with the reason for blocked
  ones (reads/writes files, loads native plugins, network, source/sink, or
  not reviewed yet). Defaults to the allowed list; `query` searches names and
  descriptions across the whole build; `status` picks allowed/blocked/all.

### Changed
- New dependencies: `chrono`, `uuid` (v7) and `sha2`.

## [0.3.0] - 2026-09-24

### Added
- `ffmpeg_build_command` / `ffmpeg_run` accept `effects` (all four preset
  groups), `append` (up to 20 clips), `overlay` (image) and `audio_track`.
  The server probes every input first so the planner knows sizes and
  durations; the preview reports `output_duration_secs` and the planner's
  notes in `warnings`.
- Live progress: with a client `progressToken`, runs send
  `notifications/progress` (seconds written / expected total, speed) at
  most once a second.
- Recipe tools `ffmpeg_thumbnail`, `ffmpeg_contact_sheet`, `ffmpeg_gif`,
  `ffmpeg_extract_audio`. They are dry runs unless `execute: true`.
- Every extra input goes through the same policy checks as `input`
  (absolute, allowed folder, media extension, not the output); overlays
  must be images; local inputs get `-protocol_whitelist file`.

### Changed
- `ffmpeg_build_command` result gained `output_duration_secs`.
- `pixel_format` defaults to `yuv420p` when video is filtered.
- `filter_complex` can't be combined with effects or extra inputs; `map`
  now requires `filter_complex`; `resolution` can't be combined with
  effects (use `effects.fit`); `copy` codecs are refused for filtered
  streams.
- Depends on `ffdsl` 0.3; tokio gains the `sync` feature.

## [0.2.0] - 2026-09-22

Fixes every finding in `../AUDIT.md` that concerns the server. Breaking
changes are marked **(breaking)**.

### Security
- **H3**: new policy layer (`src/policy.rs`, replacing `paths.rs`):
  - absolute paths only;
  - inputs and outputs must have a media extension;
  - output can't be the input;
  - `-`, `pipe:`, option-like paths and control characters are rejected;
  - local inputs get `-protocol_whitelist file`;
  - URL inputs are opt-in (`FFDSL_ALLOW_URLS`);
  - optional folder restriction (`FFDSL_ALLOWED_DIRS`).
- **H3**: `filter_complex` is opt-in (`FFDSL_ALLOW_FILTER_COMPLEX`) and
  limited to an allowlist of 97 stream-only filters. The filter-name parser
  mirrors ffmpeg's tokenizer and is differentially tested against it,
  including a quote/backslash case that would otherwise hide a filter.
- **M1**: stdin/pipes are rejected. **M7**: `ffmpeg_probe` applies the same
  input checks.
- **M2**: timeouts (`FFDSL_RUN_TIMEOUT_SECS`, default 3600;
  `FFDSL_PROBE_TIMEOUT_SECS`, default 30). A cancelled request kills its
  ffmpeg process.

### Fixed
- **M3**: every failure, including invalid arguments, is returned as a tool
  result with `isError: true` instead of a protocol error.
- **M6**: tool annotations: probe and build are read-only; run is
  destructive.
- **L1**: the README example had options before `-i`, and the CRF range was
  wrong. CRF is now validated (0–63).
- **L9**: `get_info` sets `instructions`, including the active policy.

### Changed
- **(breaking)** `ffmpeg_build_command` returns `{ command, argv, executed,
  warnings }`. `argv` is the exact vector `ffmpeg_run` executes.
- **(breaking)** `ffmpeg_run` returns the new `RunReport` (adds `argv` and
  `elapsed_secs`).
- **(breaking)** Paths must be absolute and have a media extension.
- Requests gained `pixel_format` and `map`. Codec, preset, bitrate and
  similar values are validated as short tokens.
- The server refuses to start on invalid configuration. The policy is
  logged at startup (info level by default).
- Depends on `ffdsl` 0.2 and `rmcp` 3.4.

## [0.1.0] - 2026-09-22

- Initial version: stdio server with `ffmpeg_probe`,
  `ffmpeg_build_command` and `ffmpeg_run` on `rmcp` 3.4.

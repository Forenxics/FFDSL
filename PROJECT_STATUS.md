# ffdsl / ffdsl-mcp — Project Status

Last updated: 2026-12-03 (session 5: settings file, AI-requested changes with confirmation/2FA; published to GitHub; public-repo docs; append fit fix 0.4.1/0.7.1; rustfmt; library examples + guide)

## Summary

A Rust DSL (`ffdsl`) for building and running ffmpeg pipelines, plus an MCP
server (`ffdsl-mcp`) that exposes it as tools over stdio for local,
single-user use (e.g. from Claude Desktop). The project lives at
`C:\Users\patri\source\ffdsl`.

**Current version: ffdsl 0.4.0, ffdsl-mcp 0.7.0, plugin 0.7.0** (tags `ffdsl-v0.4.0`, `ffdsl-mcp-v0.7.0`). Settings now live in `%LOCALAPPDATA%\\ffdsl\\settings.env` (shared by Claude Desktop and Clobster).
ffmpeg on the user's machine: **9.1 "Gauss"** (gyan.dev full build via
winget `Gyan.FFmpeg`, upgraded 2026-12-01 from 8.1.1). All 103 tests and
clippy are clean on Windows against 9.1. GPU filters are now allowed per
GPU type that passes a test run (task 28).

**v2 (0.3.0) summary: ffdsl 0.3.0, ffdsl-mcp 0.3.0, plugin 0.3.0 (v2).**
v2 adds effect presets (4 groups), multi-input compositions (append,
overlay, audio track), live MCP progress, and four recipe tools. All
dependency-free logic is tested against real ffmpeg in the sandbox; the
rmcp glue (`server.rs`) needs the user's Windows build to confirm.

Scope decisions (2026-09-22):

| Decision | Choice |
|---|---|
| Language | Rust (MSRV 1.82) |
| ffprobe | Included (`ffmpeg_probe` tool) |
| MCP execution model | Dry-run default (`ffmpeg_build_command`); explicit `ffmpeg_run` executes |
| Deployment | Local single-user; policy layer because the caller is an LLM (updated after audit H3) |
| Progress reporting | Final result only over MCP (v1); progress callbacks in the library |
| Filter presets | v2: named `effects` (fit & frame, fades & speed, look & clean-up, text & audio) |
| Multiple inputs | v2: `append`, `overlay`, `audio_track` |
| Progress over MCP | v2: `notifications/progress` when the client sends a token |
| Extra tools | v2: thumbnail, contact sheet, GIF, extract audio (dry run unless `execute`) |
| Versioning | Independent SemVer per crate; Git + conventional commits; tags `<crate>-v<version>`; hand-written CHANGELOGs (decided 2026-09-24) |
| Process execution | Built-in std runner (replaced `ffmpeg-sidecar` + `ffprobe` crates in 0.2.0) |

## Task list

Stages: waiting → started → in progress → testing → completed

| # | Task | Status |
|---|---|---|
| 1 | Scaffold Cargo workspace (ffdsl + ffdsl-mcp) | completed |
| 2 | ffdsl: core types (Input/Output/Pipeline) | completed |
| 3 | ffdsl: FilterGraph builder | completed |
| 4 | ffdsl: execution layer | completed (rewritten in task 11) |
| 5 | ffdsl: ffprobe wrapper | completed (rewritten in task 11) |
| 6 | ffdsl-mcp: server scaffold (rmcp stdio) | completed |
| 7 | ffdsl-mcp: tool implementations | completed |
| 8 | Documentation pass (README, CHANGELOG per crate) | completed |
| 9 | Testing pass (build/test/clippy clean) | completed (v0.1.0) |
| 10 | Code audit (see `AUDIT.md`) | completed: 3 High, 7 Medium, 9 Low |
| 11 | Fix H1/M1/H2/M2: std-only runner (null stdin, `-nostdin`/`-n`, exists pre-check, UTF-8-safe tail, timeout, cancel-on-drop, always reap) | testing: 30+ sandbox tests vs real ffmpeg pass; awaiting Windows build |
| 12 | Fix M5/L6: filter-graph escaping + validation + double-consumption check | testing: 16 values round-trip exactly through real ffmpeg; awaiting Windows build |
| 13 | Fix M4: exact `argv()` + platform-quoted preview | testing: POSIX quoting round-trips via `sh`; awaiting Windows build |
| 14 | Fix H3/M3/M6/M7/L1/L9: policy layer, `isError` results, annotations, probe validation, instructions, README | testing: policy + tools logic verified (16 tests, differential vs ffmpeg parser); rmcp glue unverified until Windows build |
| 15 | Low-severity cleanups (L2–L8) + integration tests | testing: awaiting Windows build |
| 16 | User compiles 0.2.0 on Windows; fix any rmcp API mismatches | waiting |
| 17 | Wire into Claude Desktop and try the tools live | completed: plugin 0.2.2 live; probed `D:\FINAL3FEMBA.mp4`, previewed a 1080p fit |
| 18 | v2 scoping (features, preset groups, versioning) | completed |
| 19 | ffdsl 0.3: `effects` planner (4 preset groups + compositions) | testing: 9 unit + 12 real-ffmpeg tests pass, outputs checked visually; awaiting Windows build |
| 20 | ffdsl 0.3: `recipes` (thumbnail, contact sheet, GIF, audio) | testing: 3 unit + 4 real tests pass; awaiting Windows build |
| 21 | ffdsl-mcp 0.3: tools.rs two-step validate → probe → build; recipe requests | testing: 5 end-to-end tests pass (full composition runs in ffmpeg); awaiting Windows build |
| 22 | ffdsl-mcp 0.3: server.rs recipe tools + live progress | testing: API checked against rmcp-v3.4.0 source and its progress test; compiles only on Windows |
| 23 | Docs: READMEs, CHANGELOGs 0.3.0, plugin skill | completed |
| 24 | Git repo, conventional commits, tags | completed: tags `ffdsl-v0.3.0`, `ffdsl-mcp-v0.3.0` (on the v2 commits) and `ffdsl-mcp-v0.5.0` |
| 25 | User: `cargo test`/`clippy`, `cargo install --path ffdsl-mcp`, install plugin 0.3.0, try an effect live | completed: Windows build, tests and clippy clean; server installed and live |
| 26 | ffdsl-mcp 0.4.0: job records, `ffmpeg_list_jobs`/`get_job`/`replay_job`, `ffmpeg_list_filters` | completed: live since 2026-09-24; committed with 0.5.0 (no separate tag) |
| 27 | Upgrade ffmpeg 8.1.1 → 9.1 and verify ffdsl against it | completed: 103 tests + clippy clean on 9.1; all 97 allowlisted and planner filters present, none removed; 9 new filters stay blocked; `ocio` classed as file access |
| 28 | ffdsl-mcp 0.5.0: GPU filters allowed per GPU type that passes a test run (`hw.rs`, `FFDSL_HW_FILTERS`) | testing: 113 tests + clippy clean on Windows; real GPU graphs ran on Vulkan, OpenCL, QSV, D3D12 (Intel Arc 140V); CUDA/AMF/VA-API/VideoToolbox untested on real hardware; live check after Claude Desktop restart pending |
| 29 | Allowlist `latticepal`, `gainmap` (ffmpeg 9.1) | completed: both run in real 9.1 graphs |
| 30 | Optional components: scoping (install command + settings; scripts opt-in with warning; built-ins as named effects) | completed |
| 31 | Research sources/hashes: frei0r 3.7.1, whisper models + Silero VAD (pinned SHA-256), lensfun DB v2 (unhashed nightly), AviSynth+/VapourSynth (winget) | completed |
| 32 | ffdsl 0.4.0: `plan_with` + `Resources`; stabilise (pre-pass), lens_correction, hdr_to_sdr, video_plugins, pitch_semitones, audio.plugins; `Pipeline::env` | completed: 69 unit + 3 real-ffmpeg tests pass |
| 33 | ffdsl-mcp 0.6.0: `components.rs` (settings, status, `install`/`components` CLI), script inputs, `ffmpeg_components`/`ffmpeg_transcribe`/`ffmpeg_compare_quality` | testing: 130 tests + clippy clean; frei0r, lensfun DB, whisper base installed and verified; every installed component ran end to end; live check after Claude Desktop restart pending |
| 34 | LADSPA plugins and AviSynth+/VapourSynth runtimes | waiting: not installed (user chose to install later); code paths tested for refusal only |
| 35 | Settings design: settings file + `config` CLI; AI changes via `ffmpeg_settings_change` with desktop confirmation; harmless = Approve, widening = TOTP code; terminal-only tier | completed (user decisions 2026-12-03) |
| 36 | ffdsl-mcp 0.7.0: `settings.rs` (file, tiers, live reload, audit), `totp.rs` (RFC 6238, enrol, replay/lockout), `dialog.rs` (WinForms/osascript/zenity), tools `ffmpeg_settings`/`ffmpeg_settings_change` | testing: 141 tests + clippy clean; MCP session test (16 tools, live reload, refusals) passes; dialog renders on Windows; approval by a real click and 2FA enrolment need the user |
| 37 | Fix: missing allowed folder (unplugged D:) stopped the server (tools vanished) | completed: kept as restricting, works when present |
| 38 | Migrate `.mcp.json` env into `settings.env`; plugin 0.7.0 with command only | completed |
| 39 | User: enrol authenticator (`ffdsl-mcp config 2fa enroll`), try an AI-requested change | in progress: enrolled 2026-12-03; AI-requested change not yet tried |
| 40 | Publish to GitHub: `origin` = https://github.com/Forenxics/FFDSL (public), `main` + all `<crate>-vX.Y.Z` tags pushed | completed 2026-12-03 |
| 41 | Docs for the public repo: `docs/GETTING_STARTED.md`, `docs/HOWTO.md` (recipes checked with `ffmpeg_build_command`), root README rewritten, `SECURITY.md`, `CONTRIBUTING.md`, `LICENSE-MIT`/`LICENSE-APACHE`; Cargo `repository` fixed, author email ps@forenxics.com | completed 2026-12-03 |
| 42 | Bug found while checking docs: `fit` `mode: blur` (and possibly `crop`) is silently replaced by bars when `append` is used; should apply or warn | completed 2026-12-03: shared ``fit_into`` per clip; 3 regression tests; end-to-end join to 540x960 with blurred fill verified; ffdsl 0.4.1 / ffdsl-mcp 0.7.1 |
| 43 | Code isn't rustfmt-clean; one-off `cargo fmt` commit, then add fmt to the checks | completed 2026-12-03: ``rustfmt.toml`` max_width 120, commit e87ca1f in ``.git-blame-ignore-revs``, fmt check in CONTRIBUTING |
| 44 | Rewrite history so old commits/tags use ps@forenxics.com (git filter-repo + force push) | waiting: user runs it (blocked for the assistant) |
| 45 | Turn on GitHub private vulnerability reporting (referenced in SECURITY.md) | waiting: user |
| 48 | ffdsl library: 11 runnable examples (`ffdsl/examples`), each run against ffmpeg 9.1 (outputs and frames checked); `docs/LIBRARY_GUIDE.md` (can a model use it, setup, API map, errors, rules, agent instructions, troubleshooting); git+tag dependency verified from a fresh project | completed 2026-12-03 |
| 46 | With `append`, `rotate` is applied after the join (to the joined frame), although the docs say rotate comes before fit; decide: rotate every clip before fitting, or document it | waiting: user decision |
| 47 | Install ffdsl-mcp 0.7.1 (`cargo install --path ffdsl-mcp` with Claude Desktop/Clobster quit) and repackage the plugin | waiting: user |

## Notes / known risks

- **Crates.io can't be reached from Claude's environments.** Both the cloud
  sandbox and the linked device's shell sit behind an org network policy
  that blocks `index.crates.io`. Only the user's own `cargo build` can
  verify crate-dependent code.
  - **Mitigation adopted in session 2:** keep logic in dependency-free
    modules (`exec`, `tail`, `quote`, `progress_parse`, `filter_graph`,
    `pipeline`, `input`, `output`, `policy`). These compile and run in the
    sandbox against its real ffmpeg 6.1: 71 tests, clippy clean.
  - Only the thin crates.io glue remains unverified until the user builds:
    `error.rs`, `progress.rs`, `run.rs`, `probe.rs`, `lib.rs`, `server.rs`,
    `main.rs`.
- **Most likely compile issues** are the three rmcp 3.4 APIs used for the
  first time, each confirmed only from SDK source summaries:
  - `CallToolResult.is_error` field (used by `tool_error` in `server.rs`);
  - `ServerConfig.instructions` field (in `get_info`);
  - `#[tool(annotations(read_only_hint = …, destructive_hint = …, …))]`
    syntax.
- **The file bridge (`device_commit_files`) sometimes silently no-ops.** It
  reports `"written"` but the file on disk is unchanged. After every commit,
  stage the file back and compare byte counts or checksums; retry once if
  they differ.
- **Folder access (`C:\Users\patri\source`) can lapse after a reconnect**
  and may need re-granting.
- Earlier rmcp 3.4 API lessons (still valid):
  - `Parameters` is at `rmcp::handler::server::wrapper::Parameters`;
  - `Content` became `ContentBlock`;
  - use `ServerConfig::new(caps)` instead of a `ServerInfo {..}` literal;
  - `#[tool_handler(...)]` args must be literals.
- **This Claude Desktop build (2.2553.x) ignores `claude_desktop_config.json` for MCP servers.** The Developer screen is empty, and no server from that file (not even the long-working `notebooklm-mcp`) has been launched since 15 May 2026 according to the logs. The app only runs local servers that come from **plugins**. So ffdsl-mcp ships as a plugin: `cowork-plugin/`, packaged as `ffdsl.plugin`. Its `.mcp.json` points at `${USERPROFILE}\.cargo\bin\ffdsl-mcp.exe`, so `cargo install --path ffdsl-mcp` updates it without repackaging. The other servers in that file (notebooklm, ejbca, plxvault) need the same treatment to work again.
- `ffdsl-mcp/src/paths.rs` was replaced by `policy.rs` and should be
  deleted on disk. It's harmless if left: nothing declares it.

## Open for later

- Confirm the 0.3.0 Windows build (task 25); fix any rmcp mismatches.
- The FINAL3FEMBA 1080p resize was previewed only; run it when asked.
- Ideas not in scope yet (ask first): subtitles burn-in (needs a
  file-reading filter, so a policy change), crossfade transitions between
  appended clips, LUT colour grading, publishing the crates.

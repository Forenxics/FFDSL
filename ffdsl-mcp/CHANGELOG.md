# Changelog

All notable changes to `ffdsl-mcp` are documented here. Format loosely
follows [Keep a Changelog](https://keepachangelog.com/); versioning follows
[SemVer](https://semver.org/), independent of `ffdsl`'s version.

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

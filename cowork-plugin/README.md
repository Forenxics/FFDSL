# ffdsl plugin

Gives Claude ffmpeg tools on this computer: inspect media, preview the exact ffmpeg command, and run it, with named effects (fit, fades, speed, colour, text, loudness…), joining clips, logos, music, and one-call thumbnails, contact sheets, GIFs and audio extraction. Long runs report live progress. Every job that runs is recorded (exact request, command, versions, file hashes and which earlier job each input came from), so it can be listed, reported as Markdown, and replayed as-is or changed.

## Requirements

- `ffmpeg` and `ffprobe` on PATH.
- The server binary installed with `cargo install --path ffdsl-mcp` (from `source\ffdsl`), which puts it at `%USERPROFILE%\.cargo\bin\ffdsl-mcp.exe`. Re-run that command to update; no need to reinstall the plugin.

## Settings (`.mcp.json`)

| Variable | Set to | Meaning |
|---|---|---|
| `FFDSL_ALLOWED_DIRS` | `%USERPROFILE%\Videos;%USERPROFILE%\Downloads;D:\` | Only files in these folders can be read or written |
| `FFDSL_ALLOW_FILTER_COMPLEX` | `1` | Raw `filter_complex` as a fallback, limited to 99 stream-only filters (named `effects` work without it) |

Job records are on by default and kept in `%LOCALAPPDATA%\ffdsl\jobs`, with a `<output>.ffdsl.json` sidecar next to each output. To change this: `FFDSL_JOURNAL_DIR` (folder), `FFDSL_SIDECARS=0` (no sidecars), `FFDSL_HASH_MAX_MB` (default 4096) or `FFDSL_JOURNAL=0` (off).

Optional, off by default: `FFDSL_ALLOW_URLS=1`. GPU filters (`scale_vulkan`, `scale_qsv`, …) are allowed for the GPU types that pass a test run on this computer; set `FFDSL_HW_FILTERS=off` to turn them off, or e.g. `vulkan,qsv` to limit them. Also available: `FFDSL_RUN_TIMEOUT_SECS` (default 3600) and `FFDSL_PROBE_TIMEOUT_SECS` (default 30). See `ffdsl-mcp/README.md` in the project for the full security model.

## Skill

- **ffmpeg-media**: probe the file, preview the command (effects included), run it only after you confirm.

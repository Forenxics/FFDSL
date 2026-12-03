# ffdsl plugin

Gives Claude ffmpeg tools on this computer: inspect media, preview the exact ffmpeg command, and run it, with named effects (fit, fades, speed, colour, text, loudness…), joining clips, logos, music, and one-call thumbnails, contact sheets, GIFs and audio extraction. Long runs report live progress. Every job that runs is recorded (exact request, command, versions, file hashes and which earlier job each input came from), so it can be listed, reported as Markdown, and replayed as-is or changed.

## Requirements

- `ffmpeg` and `ffprobe` on PATH.
- The server binary installed with `cargo install --path ffdsl-mcp` (from `source\ffdsl`), which puts it at `%USERPROFILE%\.cargo\bin\ffdsl-mcp.exe`. Re-run that command to update; no need to reinstall the plugin.

## Settings

Settings live in `%LOCALAPPDATA%\ffdsl\settings.env`, shared with every other app that runs ffdsl (e.g. Clobster). The plugin's `.mcp.json` only starts the server. Change settings in a terminal with `ffdsl-mcp config set <name> <value>` (`ffdsl-mcp config` lists them), or ask Claude: it uses `ffmpeg_settings_change` and **you approve in a window on your desktop** (harmless: Approve/Deny; anything that widens access: a code from your authenticator app, set up once with `ffdsl-mcp config 2fa enroll`). Changes apply without a restart.

The values below were moved from the old `.mcp.json` into `settings.env`:

| Variable | Set to | Meaning |
|---|---|---|
| `FFDSL_ALLOWED_DIRS` | `%USERPROFILE%\Videos;%USERPROFILE%\Downloads;D:\` | Only files in these folders can be read or written |
| `FFDSL_ALLOW_FILTER_COMPLEX` | `1` | Raw `filter_complex` as a fallback, limited to 99 stream-only filters (named `effects` work without it) |

Job records are on by default and kept in `%LOCALAPPDATA%\ffdsl\jobs`, with a `<output>.ffdsl.json` sidecar next to each output. To change this: `FFDSL_JOURNAL_DIR` (folder), `FFDSL_SIDECARS=0` (no sidecars), `FFDSL_HASH_MAX_MB` (default 4096) or `FFDSL_JOURNAL=0` (off).

Optional, off by default: `FFDSL_ALLOW_URLS=1`. GPU filters (`scale_vulkan`, `scale_qsv`, …) are allowed for the GPU types that pass a test run on this computer; set `FFDSL_HW_FILTERS=off` to turn them off, or e.g. `vulkan,qsv` to limit them. Also available: `FFDSL_RUN_TIMEOUT_SECS` (default 3600) and `FFDSL_PROBE_TIMEOUT_SECS` (default 30). See `ffdsl-mcp/README.md` in the project for the full security model.

## Optional components

Off unless turned on (`ffdsl-mcp config set <name> on`, or ask Claude), and some need a one-time install from a terminal (`ffdsl-mcp install <name>`; `ffdsl-mcp components` shows what is ready). Downloads are checked against pinned SHA-256 hashes.

| Setting | Set to | Adds | Install |
|---|---|---|---|
| `FFDSL_ENABLE_STABILISE` | `1` | remove camera shake | built into ffmpeg |
| `FFDSL_ENABLE_RUBBERBAND` | `1` | pitch shift, better speed changes | built in |
| `FFDSL_ENABLE_LIBPLACEBO` | `1` | HDR → SDR on the GPU (Vulkan) | built in |
| `FFDSL_ENABLE_VMAF` | `1` | quality scores (`ffmpeg_compare_quality`) | built in |
| `FFDSL_ENABLE_LENSFUN` | `1` | lens correction | `ffdsl-mcp install lensfun` |
| `FFDSL_ENABLE_WHISPER` | `1` | speech → subtitles (`ffmpeg_transcribe`); model `FFDSL_WHISPER_MODEL=base` | `ffdsl-mcp install whisper base` |
| `FFDSL_ENABLE_FREI0R` | `1` | ~100 frei0r video effects | `ffdsl-mcp install frei0r` |
| `FFDSL_ENABLE_LADSPA` | `0` | LADSPA audio effects | copy 64-bit libraries into `%LOCALAPPDATA%\ffdsl\components\ladspa` |
| `FFDSL_ENABLE_AVISYNTH` | `0` | `.avs` scripts as inputs (**runs code**) | `ffdsl-mcp install avisynth` |
| `FFDSL_ENABLE_VAPOURSYNTH` | `0` | `.vpy` scripts as inputs (**runs code**) | `ffdsl-mcp install vapoursynth` |

Turning a setting on for something that isn't installed is harmless: the tools say what to install.

## Skill

- **ffmpeg-media**: probe the file, preview the command (effects included), run it only after you confirm.

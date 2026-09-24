# ffdsl plugin

Gives Claude ffmpeg tools on this computer: inspect media, preview the exact ffmpeg command, and run it, with named effects (fit, fades, speed, colour, text, loudness…), joining clips, logos, music, and one-call thumbnails, contact sheets, GIFs and audio extraction. Long runs report live progress.

## Requirements

- `ffmpeg` and `ffprobe` on PATH.
- The server binary installed with `cargo install --path ffdsl-mcp` (from `source\ffdsl`), which puts it at `%USERPROFILE%\.cargo\bin\ffdsl-mcp.exe`. Re-run that command to update; no need to reinstall the plugin.

## Settings (`.mcp.json`)

| Variable | Set to | Meaning |
|---|---|---|
| `FFDSL_ALLOWED_DIRS` | `%USERPROFILE%\Videos;%USERPROFILE%\Downloads;D:\` | Only files in these folders can be read or written |
| `FFDSL_ALLOW_FILTER_COMPLEX` | `1` | Raw `filter_complex` as a fallback, limited to 97 stream-only filters (named `effects` work without it) |

Optional, off by default: `FFDSL_ALLOW_URLS=1`. Also available: `FFDSL_RUN_TIMEOUT_SECS` (default 3600) and `FFDSL_PROBE_TIMEOUT_SECS` (default 30). See `ffdsl-mcp/README.md` in the project for the full security model.

## Skill

- **ffmpeg-media**: probe the file, preview the command (effects included), run it only after you confirm.

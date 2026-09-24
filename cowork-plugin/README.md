# ffdsl plugin

Gives Claude ffmpeg tools on this computer: inspect media, preview the exact ffmpeg command, and run it.

## Requirements

- `ffmpeg` and `ffprobe` on PATH.
- The server binary installed with `cargo install --path ffdsl-mcp` (from `source\ffdsl`), which puts it at `%USERPROFILE%\.cargo\bin\ffdsl-mcp.exe`. Re-run that command to update; no need to reinstall the plugin.

## Settings (`.mcp.json`)

| Variable | Set to | Meaning |
|---|---|---|
| `FFDSL_ALLOWED_DIRS` | `%USERPROFILE%\Videos;%USERPROFILE%\Downloads` | Only files in these folders can be read or written |

Optional, off by default: `FFDSL_ALLOW_URLS=1`, `FFDSL_ALLOW_FILTER_COMPLEX=1`. Also available: `FFDSL_RUN_TIMEOUT_SECS` (default 3600) and `FFDSL_PROBE_TIMEOUT_SECS` (default 30). See `ffdsl-mcp/README.md` in the project for the full security model.

## Skill

- **ffmpeg-media**: probe the file, preview the command, run it only after you confirm.

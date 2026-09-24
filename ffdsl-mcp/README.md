# ffdsl-mcp

An MCP server that exposes [`ffdsl`](../ffdsl) as tools over stdio, for
local, single-user use (e.g. from Claude Desktop).

## Tools

| Tool | Effect | Annotations |
|---|---|---|
| `ffmpeg_probe` | Inspect a media file (format, duration, streams). | read-only |
| `ffmpeg_build_command` | Validate a request and return the exact command. **Runs nothing.** | read-only |
| `ffmpeg_run` | Validate, then execute. Writes the output file. | destructive |

The annotations let MCP clients ask for confirmation before `ffmpeg_run`.
Every failure, including invalid arguments, comes back as a tool result
with `isError: true` and a message explaining what to fix. That way the
model can see it and correct itself.

### Request shape (`ffmpeg_build_command`, `ffmpeg_run`)

| Field | Type | Notes |
|---|---|---|
| `input` | string | **Absolute** path with a media extension (or a URL, if enabled) |
| `output` | string | **Absolute** path with a media extension; its folder must exist |
| `video_codec` | string? | e.g. `"libx264"`, `"copy"` |
| `audio_codec` | string? | e.g. `"aac"`, `"copy"` |
| `crf` | number? | 0–51 for x264/x265 (typically 18–28); up to 63 for AV1/VP9 |
| `video_bitrate` | string? | e.g. `"4M"` |
| `audio_bitrate` | string? | e.g. `"192k"` |
| `resolution` | string? | e.g. `"1280x720"` |
| `frame_rate` | string? | e.g. `"30"`, `"30000/1001"` |
| `preset` | string? | e.g. `"fast"` |
| `pixel_format` | string? | e.g. `"yuv420p"` |
| `seek` | string? | start time, e.g. `"00:00:10"` |
| `duration` | string? | e.g. `"30"` |
| `filter_complex` | string? | only if enabled; allowlisted filters only |
| `map` | string[] | e.g. `["[v]", "0:a"]`, usually with `filter_complex` |
| `overwrite` | bool | default `false`: an existing output makes the run fail and nothing is changed |

Short option values (codecs, presets, bitrates, …) must be 1–64 characters
of letters, digits and `. _ : + / -`.

### Example

```json
{ "input": "C:\\Videos\\in.mov", "output": "C:\\Videos\\out.mp4",
  "video_codec": "libx264", "crf": 23, "audio_codec": "aac" }
```

`ffmpeg_build_command` returns (Windows display quoting shown):

```json
{
  "command": "ffmpeg -hide_banner -nostdin -nostats -loglevel warning -progress pipe:1 -n -protocol_whitelist file -i C:\\Videos\\in.mov -c:v libx264 -c:a aac -crf 23 C:\\Videos\\out.mp4",
  "argv": ["ffmpeg", "-hide_banner", "-nostdin", "…", "C:\\Videos\\out.mp4"],
  "executed": false,
  "warnings": []
}
```

`argv` is exactly what `ffmpeg_run` executes, with no shell involved.
`command` is the same argv quoted for display. `ffmpeg_run` returns the exit
code, the final progress (frames, output time, speed), the elapsed time and
the argv.

## Security model

The caller is an LLM, and text it reads (file names, media metadata,
documents) can steer it. So the server enforces its own rules and doesn't
rely on the model following the tool descriptions.

**Always enforced:**
- Paths must be absolute; `-`, `pipe:`, paths starting with `-`, and control
  characters are rejected.
- Inputs and outputs need a **media extension** (`.mp4`, `.mkv`, `.mp3`,
  `.png`, …). The server therefore can't overwrite source code, keys or
  config files, or read playlist/list files (`.m3u8`, `.txt`, `.ffconcat`)
  that pull in other files.
- Output ≠ input. An existing output is never replaced unless
  `overwrite: true`.
- Local inputs are read with `-protocol_whitelist file`. URL/protocol
  inputs (`https:`, `concat:`, `file:`, `subfile,…`) are refused unless
  enabled.
- `ffmpeg_run` and `ffmpeg_probe` have timeouts. A cancelled request kills
  its ffmpeg process.

**Configurable** (environment variables in the MCP client's server config):

| Variable | Default | Effect |
|---|---|---|
| `FFDSL_ALLOWED_DIRS` | unset (any folder) | Folder list (`;`-separated on Windows). All inputs and outputs must be inside these. **Recommended.** |
| `FFDSL_ALLOW_URLS` | `0` | `1` allows URL inputs. Outputs are always local. |
| `FFDSL_ALLOW_FILTER_COMPLEX` | `0` | `1` allows `filter_complex`, limited to 97 stream-only filters (`ALLOWED_FILTERS` in `src/policy.rs`). Filters that read or write files or load plugins, such as `movie`, `metadata`, `subtitles` and `ladspa`, are never allowed. |
| `FFDSL_RUN_TIMEOUT_SECS` | `3600` | `0` = no limit |
| `FFDSL_PROBE_TIMEOUT_SECS` | `30` | `0` = no limit |

An invalid value stops the server at startup with a message. The active
policy is logged to stderr and included in the server's `instructions`, so
the model knows the rules.

**Residual risk:** a media file inside an allowed folder can still be a
crafted HLS playlist that references other local files (ffmpeg detects
playlists by content, not extension). Setting `FFDSL_ALLOWED_DIRS` limits
what the tools can be pointed at directly. If you process untrusted
downloads, keep them in a separate folder from anything sensitive.

## Connecting from Claude Desktop

Install a copy of the server outside the build directory:

```sh
cargo install --path ffdsl-mcp
```

This puts `ffdsl-mcp.exe` in `%USERPROFILE%\.cargo\bin`. Don't point
Claude Desktop at anything under `target\`: while it runs the server,
Windows locks the file and `cargo build` fails with "Access is denied".
After changing the code, re-run `cargo install --path ffdsl-mcp` with
Claude Desktop fully quit.

Then add it to `%APPDATA%\Claude\claude_desktop_config.json`, a **separate
file** from the app's general settings. Create it if it doesn't exist. If
you already have other servers, merge the `"ffdsl"` entry into your existing
`mcpServers` object:

```json
{
  "mcpServers": {
    "ffdsl": {
      "command": "C:\\Users\\patri\\.cargo\\bin\\ffdsl-mcp.exe",
      "env": {
        "FFDSL_ALLOWED_DIRS": "C:\\Users\\patri\\Videos;C:\\Users\\patri\\Downloads"
      }
    }
  }
}
```

Fully quit and restart Claude Desktop afterwards.

## Logs

Logs go to stderr (stdout carries the MCP protocol). Set `RUST_LOG=debug`
in `env` for more detail.

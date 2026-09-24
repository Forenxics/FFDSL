# ffdsl-mcp

An MCP server that exposes [`ffdsl`](../ffdsl) as tools over stdio, for
local, single-user use (e.g. from Claude Desktop).

## Tools

| Tool | Effect | Annotations |
|---|---|---|
| `ffmpeg_probe` | Inspect a media file (format, duration, streams). | read-only |
| `ffmpeg_build_command` | Validate a request (effects included) and return the exact command. **Runs nothing.** | read-only |
| `ffmpeg_run` | Validate, then execute. Writes the output file. Sends live progress. | destructive |
| `ffmpeg_thumbnail` | One frame as .png/.jpg/.webp (default: 10% in). | destructive* |
| `ffmpeg_contact_sheet` | A grid of frames across the whole video (default 4×4, 320 px tiles). | destructive* |
| `ffmpeg_gif` | A looping GIF with an optimised palette (default 5 s, 480 px, 12 fps; max 30 s). | destructive* |
| `ffmpeg_extract_audio` | The audio track as .mp3/.m4a/.aac/.wav/.flac/.opus/.ogg (AAC → .m4a is copied, not re-encoded). | destructive* |

\* The recipe tools are **dry runs unless `execute: true`**: without it they
return the same preview as `ffmpeg_build_command`. They share `input`,
`output`, `overwrite` and `execute`, plus the options listed above.

The annotations let MCP clients ask for confirmation before anything is
written. Every failure, including invalid arguments, comes back as a tool
result with `isError: true` and a message explaining what to fix. That way
the model can see it and correct itself.

### Live progress

If the client sends a `progressToken` with `ffmpeg_run` (or a recipe with
`execute: true`), the server sends `notifications/progress` at most once a
second: `progress` = seconds of output written, `total` = the expected
output length when known, and a message such as `"12.0 s of 60.0 s (20%),
2.1x"`. Cancelling the request kills ffmpeg.

### Request shape (`ffmpeg_build_command`, `ffmpeg_run`)

| Field | Type | Notes |
|---|---|---|
| `input` | string | **Absolute** path with a media extension (or a URL, if enabled) |
| `output` | string | **Absolute** path with a media extension; its folder must exist |
| `effects` | object? | Named effect presets, see below |
| `append` | string[] | Clips (absolute paths) played after the input, max 20. Each is scaled to the same frame; missing audio becomes silence |
| `overlay` | object? | `{ path, position?, width_fraction?, opacity?, margin? }`: an image (logo) over the video. Default bottom-right, 15% wide, 24 px margin |
| `audio_track` | object? | `{ path, mode?: "mix" \| "replace", volume_db? }`: music under or instead of the original audio, trimmed to the video |
| `video_codec` | string? | e.g. `"libx264"`, `"copy"` (not with video effects) |
| `audio_codec` | string? | e.g. `"aac"`, `"copy"` (not with audio effects) |
| `crf` | number? | 0–51 for x264/x265 (typically 18–28); up to 63 for AV1/VP9 |
| `video_bitrate` | string? | e.g. `"4M"` |
| `audio_bitrate` | string? | e.g. `"192k"` |
| `resolution` | string? | e.g. `"1280x720"` (stretches; not with effects — use `effects.fit`) |
| `frame_rate` | string? | e.g. `"30"`, `"30000/1001"` |
| `preset` | string? | e.g. `"fast"` |
| `pixel_format` | string? | e.g. `"yuv420p"` (the default when video is filtered) |
| `seek` | string? | start time, e.g. `"00:00:10"` |
| `duration` | string? | e.g. `"30"` |
| `filter_complex` | string? | only if enabled; allowlisted filters only; not with `effects`/`append`/`overlay`/`audio_track` |
| `map` | string[] | e.g. `["[v]", "0:a"]`, only with `filter_complex` |
| `overwrite` | bool | default `false`: an existing output makes the run fail and nothing is changed |

Short option values (codecs, presets, bitrates, …) must be 1–64 characters
of letters, digits and `. _ : + / -`.

### Effects (`effects`)

Every field is optional; unknown fields are rejected so typos surface.

| Group | Field | Values |
|---|---|---|
| Fit & frame | `fit` | `{ width, height, mode?: "bars" \| "blur" \| "crop" \| "stretch", bar_color? }` (even sizes, e.g. 1920×1080, 1080×1920, 1080×1080) |
| | `rotate` | `"clockwise"`, `"counter_clockwise"`, `"upside_down"`, `"flip_horizontal"`, `"flip_vertical"` |
| Fades & speed | `fade_in`, `fade_out` | seconds (video and audio) |
| | `speed` | 0.25–4 (audio pitch is kept) |
| | `reverse` | `true` (sources up to 60 s) |
| Look & clean-up | `color` | `{ brightness?, contrast?, saturation?, gamma? }` |
| | `look` | `"black_and_white"`, `"sepia"` |
| | `denoise`, `sharpen`, `grain` | `"light"`, `"medium"`, `"strong"` |
| | `vignette` | `true` |
| Text & audio | `text` | list of `{ text, position?, size?, color?, background?, start?, end? }`; positions `top`, `center`, `bottom`, `top_left`, `top_right`, `bottom_left`, `bottom_right` |
| | `audio` | `{ volume_db?, loudness_lufs?, denoise?, bass_db?, treble_db?, mute? }` (−14 LUFS suits YouTube, −16 podcasts) |

Effects and extra inputs make the server probe every input first (to know
sizes and durations). The preview's `output_duration_secs` is the expected
length, and `warnings` carries notes such as "Not every clip has audio, so the
joined output has no original audio".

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
  "output_duration_secs": null,
  "warnings": []
}
```

A composition example: fit to 1080p with blurred fill, add a title, fade
in/out, join an outro, put a logo in the corner and mix music under it:

```json
{ "input": "D:\\clip.mp4", "output": "D:\\final.mp4", "crf": 20,
  "effects": { "fit": { "width": 1920, "height": 1080, "mode": "blur" },
               "text": [{ "text": "Summer 2026", "position": "top", "end": 4 }],
               "fade_in": 1, "fade_out": 1.5,
               "audio": { "loudness_lufs": -14 } },
  "append": ["D:\\outro.mp4"],
  "overlay": { "path": "D:\\logo.png", "opacity": 0.8 },
  "audio_track": { "path": "D:\\music.mp3", "volume_db": -12 } }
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

This puts `ffdsl-mcp.exe` in `%USERPROFILE%\.cargo\bin`. Don't point the
client at anything under `target\`: while it runs the server, Windows locks
the file and `cargo build` fails with "Access is denied". After changing the
code, re-run `cargo install --path ffdsl-mcp` with Claude Desktop fully quit.

Current Claude Desktop builds only start local MCP servers that come from
**plugins** (`claude_desktop_config.json` is ignored). Install the plugin
in `../cowork-plugin` (packaged as `ffdsl.plugin`); its `.mcp.json` runs the
binary above and sets the policy variables. Other MCP clients that read a
`mcpServers` config can use:

```json
{
  "mcpServers": {
    "ffdsl": {
      "command": "C:\\Users\\<you>\\.cargo\\bin\\ffdsl-mcp.exe",
      "env": {
        "FFDSL_ALLOWED_DIRS": "C:\\Users\\<you>\\Videos;C:\\Users\\<you>\\Downloads"
      }
    }
  }
}
```

## Logs

Logs go to stderr (stdout carries the MCP protocol). Set `RUST_LOG=debug`
in `env` for more detail.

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
| `ffmpeg_list_filters` | The installed ffmpeg's filters, each marked allowed or blocked for `filter_complex` (with the reason). Search with `query`; `status` picks allowed/blocked/all. | read-only |
| `ffmpeg_list_jobs` | Recorded jobs, newest first; filter by `query`, `group`, `status`. | read-only |
| `ffmpeg_get_job` | The full record of a job, by `id` or by `output_path`; `lineage: true` adds every earlier job its inputs came from; `format: "markdown"` gives a readable report, saved with `save_to` (a new `.md` in an allowed folder). | writes only `save_to` |
| `ffmpeg_replay_job` | Repeat a recorded job, as-is or changed by a JSON merge patch (`changes`). Dry run unless `execute: true`. | destructive* |
| `ffmpeg_components` | The optional components: what each adds, whether it is enabled, in ffmpeg and installed, its setting and install command; installed plugins/models under `items`. | read-only |
| `ffmpeg_transcribe` | Speech to `.srt`/`.txt`/`.json` with whisper (optional component); `language` (two-letter or `auto`), `translate` to English, `model`. | destructive* |
| `ffmpeg_compare_quality` | VMAF, PSNR and SSIM of a processed video against its original (optional component). Writes nothing. | read-only |
| `ffmpeg_settings` | Every setting: value, where it comes from (app environment, settings file, default), tier, and whether an authenticator is enrolled. | read-only |
| `ffmpeg_settings_change` | Ask to change settings; **you approve in a window on your desktop** (harmless: Yes/No; widening access: authenticator code). See [Settings](#settings). | changes settings |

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

### Job records

Every job that actually runs (`ffmpeg_run`, a recipe with `execute: true`,
`ffmpeg_replay_job` with `execute: true`) is recorded, whether it succeeds
or fails. Dry runs and refusals before ffmpeg starts (existing output,
policy errors) are not. The run result gains a `job` object with the `id`,
the `record` path, the `sidecar` path and `derived_from` links.

A record (`schema: "ffdsl.job/1"`) holds:

| Part | Contents |
|---|---|
| `request` | The tool arguments, with unset fields left out. Pass them back to the same tool, or to `ffmpeg_replay_job`, to repeat the job. |
| `command`, `argv` | Exactly what ran (no shell). |
| `software`, `policy` | ffdsl-mcp version, first line of `ffmpeg -version`, OS/arch, and the policy in force. |
| `started_at`, `finished_at`, `elapsed_secs`, `status`, `exit_code`, `error`, `last_progress` | How it went. |
| `expected_output_duration_secs`, `warnings` | What the planner predicted and noted. |
| `inputs`, `outputs` | Each file's role, path, size, modification time, SHA-256 and ffprobe summary. |
| `inputs[].derived_from_job` | The earlier job whose output this input is (matched by SHA-256). |
| `job` | The caller's `label`, `group` and `notes`. |
| `replay_of` | The job this one repeated. |

This follows established provenance practice: store the **exact,
replayable request** and the argv; record **tool versions and
environment**; identify files by **content hash** so a reader can check a
file is still the one used; and link outputs to inputs as a **lineage
graph**, the idea behind C2PA ingredients and W3C PROV `wasDerivedFrom`.
Following the links from a final video rebuilds the whole workflow (for
example, eight segment jobs and the join).

**Storage.** One `<id>.json` per job (ids are UUID v7, so they sort by
time) plus an append-only `index.jsonl` in the journal folder, written
atomically. Unless sidecars are off, `<output>.ffdsl.json` is also written
next to a successful output, so the account travels with the file.
Recording never fails the job; problems show up in `job.error`.

**Reuse.** In `ffmpeg_replay_job`, `changes` is an RFC 7396 merge patch
over the recorded request: `{"input": "D:\\b.mp4", "output":
"D:\\b_out.mp4"}` applies the same effects to another file, and
`{"effects": {"speed": null}}` drops one effect. `overwrite` resets to
false unless the patch sets it. Label steps with `job: {"label": "...",
"group": "..."}` on any executing tool; `ffmpeg_get_job` with
`lineage: true, format: "markdown"` then gives a step-by-step report with
the request for each step.

| Variable | Default | Effect |
|---|---|---|
| `FFDSL_JOURNAL` | on | `0` turns job records off. |
| `FFDSL_JOURNAL_DIR` | `%LOCALAPPDATA%\ffdsl\jobs` (Windows), else `$XDG_DATA_HOME/ffdsl/jobs` or `~/.local/share/ffdsl/jobs` | Where records and the index go (absolute). |
| `FFDSL_SIDECARS` | on | `0` stops writing `<output>.ffdsl.json`. |
| `FFDSL_HASH_MAX_MB` | 4096 | Larger files are recorded without a SHA-256; `0` never hashes. |

Records contain file paths and any text from the request (titles,
notes), so treat the journal folder as private.

### Request shape (`ffmpeg_build_command`, `ffmpeg_run`)

| Field | Type | Notes |
|---|---|---|
| `input` | string | **Absolute** path with a media extension (or a URL, if enabled) |
| `output` | string | **Absolute** path with a media extension; its folder must exist |
| `effects` | object? | Named effect presets, see below |
| `append` | string[] | Clips (absolute paths) played after the input, max 20. Each is fitted to the same frame (`effects.fit` with its mode, else the input's size with bars); missing audio becomes silence |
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
| `job` | object | Optional `label`, `group`, `notes` stored in the job record; no effect on ffmpeg |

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

**Configurable** (see [Settings](#settings) for where they are set):

| Variable | Default | Effect |
|---|---|---|
| `FFDSL_ALLOWED_DIRS` | unset (any folder) | Folder list (`;`-separated on Windows). All inputs and outputs must be inside these. **Recommended.** |
| `FFDSL_ALLOW_URLS` | `0` | `1` allows URL inputs. Outputs are always local. |
| `FFDSL_ALLOW_FILTER_COMPLEX` | `0` | `1` allows `filter_complex`, limited to 99 stream-only filters (`ALLOWED_FILTERS` in `src/policy.rs`). Filters that read or write files or load plugins, such as `movie`, `metadata`, `subtitles` and `ladspa`, are never allowed. |
| `FFDSL_RUN_TIMEOUT_SECS` | `3600` | `0` = no limit |
| `FFDSL_PROBE_TIMEOUT_SECS` | `30` | `0` = no limit |
| `FFDSL_HW_FILTERS` | `auto` | GPU filters in `filter_complex` (see below). `auto`: every GPU type that passes a test run on this computer; `off`: none; or a list such as `vulkan,qsv` (each still tested). |

An invalid value stops the server at startup with a message (a later
invalid edit of the settings file is logged and ignored, keeping the
previous settings). An allowed folder that is missing (e.g. an unplugged
drive) doesn't stop the server: it is kept in the list, so it still
restricts, and files there are refused until it exists again. The active
policy is logged to stderr and included in the server's `instructions`, so
the model knows the rules.

**Residual risk:** a media file inside an allowed folder can still be a
crafted HLS playlist that references other local files (ffmpeg detects
playlists by content, not extension). Setting `FFDSL_ALLOWED_DIRS` limits
what the tools can be pointed at directly. If you process untrusted
downloads, keep them in a separate folder from anything sensitive.

### GPU filters

ffmpeg builds include filters for several GPU APIs (`scale_vulkan`,
`scale_qsv`, `avgblur_opencl`, `scale_cuda`, …), but only some work on a
given computer. Instead of blocking them all, the server tests each GPU
type once (in the background at startup) by running a tiny real graph,
`hwupload` → a filter of that type → `hwdownload`, with the same device
setup it uses for requests. The filters of every type that passes are
allowed in `filter_complex`; the rest are refused with the reason, e.g.
`needs cuda GPU support, which didn't pass the test run on this computer`.
`ffmpeg_list_filters` reports each type's result under `hardware`.

| GPU type | Filters | Device |
|---|---|---|
| `vulkan` | `*_vulkan` | any vendor |
| `opencl` | `*_opencl` | any vendor |
| `qsv` | `*_qsv` | Intel |
| `d3d11`, `d3d12` | `*_d3d11`, `*_d3d12` | Windows |
| `cuda` | `*_cuda`, `*_npp`, `hwupload_cuda` | NVIDIA |
| `amf` | `*_amf` | AMD |
| `vaapi` | `*_vaapi` | Linux |
| `videotoolbox` | `*_videotoolbox`, `*_vt` | Apple |

Write the graph with `hwupload`/`hwdownload` around the GPU filters, one
GPU type per graph:

```text
[0:v]format=nv12,hwupload,scale_vulkan=w=1920:h=1080,hwdownload,format=nv12[v]
```

The server adds `-init_hw_device <type>=ffdsl_hw -filter_hw_device ffdsl_hw`
so `hwupload` has a device. Tested on an Intel Arc 140V (ffmpeg 9.1):
Vulkan, OpenCL, QSV and D3D12 pass. D3D11 fails, because `scale_d3d11`
only accepts frames from hardware decoding. CUDA and AMF fail because there
is no NVIDIA/AMD GPU. Restart the server after installing a GPU driver.

Never allowed, whatever the hardware: `program_opencl`, `openclsrc` and
`xfade_opencl` (run OpenCL kernels loaded from files), `libplacebo`
(loads shaders/LUTs from files), and GPU source filters (`color_vulkan`,
`vsrc_amf`).

## Optional components

Extra capabilities that are **off by default** and may need something
installed first. Each is turned on with its `FFDSL_ENABLE_*` setting and is
usable only when it is enabled, compiled into the installed ffmpeg, and
installed. `ffmpeg_components` (or `ffdsl-mcp components` in a terminal)
shows the state of each.

| Component | Adds | Install | Setting |
|---|---|---|---|
| `stabilise` | `effects.stabilise`: light/medium/strong; vid.stab in two passes (analyse, then correct) | built into ffmpeg | `FFDSL_ENABLE_STABILISE` |
| `rubberband` | `audio.pitch_semitones` (−12…12), and better-sounding `speed` | built in | `FFDSL_ENABLE_RUBBERBAND` |
| `libplacebo` | `effects.hdr_to_sdr`: GPU tone mapping (needs a Vulkan GPU that passes the GPU test) | built in | `FFDSL_ENABLE_LIBPLACEBO` |
| `vmaf` | `ffmpeg_compare_quality` | built in | `FFDSL_ENABLE_VMAF` |
| `lensfun` | `effects.lens_correction`: `{make, model, lens?, focal_length?, aperture?}` | `ffdsl-mcp install lensfun` | `FFDSL_ENABLE_LENSFUN` |
| `whisper` | `ffmpeg_transcribe` | `ffdsl-mcp install whisper [model]` | `FFDSL_ENABLE_WHISPER`, `FFDSL_WHISPER_MODEL` (default `base`) |
| `frei0r` | `effects.video_plugins`: `[{name, params?}]`, about 100 effects (glow, cartoon, vertigo, …) | `ffdsl-mcp install frei0r` | `FFDSL_ENABLE_FREI0R` |
| `ladspa` | `audio.plugins`: `[{library, plugin, controls?}]` | copy 64-bit libraries into the `ladspa` folder (`ffdsl-mcp install ladspa` shows where) | `FFDSL_ENABLE_LADSPA` |
| `avisynth` | `.avs` script inputs | `ffdsl-mcp install avisynth` (winget) | `FFDSL_ENABLE_AVISYNTH` |
| `vapoursynth` | `.vpy` script inputs | `ffdsl-mcp install vapoursynth` (winget) | `FFDSL_ENABLE_VAPOURSYNTH` |

Whisper models: `tiny`, `tiny.en`, `base`, `base.en`, `small`, `small.en`,
`medium-q5_0`, `medium.en-q5_0`, `large-v3-turbo-q5_0`, `large-v3-turbo`
(`.en` = English only; `q5` = smaller, nearly as accurate). Each install also
fetches the small Silero voice-activity model, so subtitles break at pauses.

**Where files go:** `FFDSL_COMPONENTS_DIR`, default
`%LOCALAPPDATA%\ffdsl\components` (Linux `~/.local/share/ffdsl/components`,
macOS `~/Library/Application Support/ffdsl/components`). Work files (the
stabilise analysis, quality logs) go in its `tmp` folder and are deleted
after each run.

**Integrity:** downloads use HTTPS only (curl `--proto =https`, redirects
too) and are checked against SHA-256 hashes pinned in `components.rs`:
frei0r 3.7.1 as published with the release, whisper models as published by
Hugging Face. A mismatch installs nothing. The lensfun database is the one
exception: lensfun publishes it as a nightly snapshot without a hash, so
its hash is recorded in `lensfun/INSTALLED.txt` instead. Archives are
unpacked with the system `tar`, which refuses absolute paths and `..`.

**Safety rules:**
- Plugins load only from ffdsl's components folder: the server sets
  `FREI0R_PATH`/`LADSPA_PATH` for the ffmpeg process, and plugin and library
  names must be plain names (no paths) that are actually installed there.
- Paths for files that filters read or write (stabilise transforms, lens
  database, whisper model and transcript, VMAF log) are chosen by the
  server, never taken from a request.
- Scripts run code when opened. `.avs`/`.vpy` inputs are refused unless
  their setting is on and the runtime opens a test script; only scripts
  inside the allowed folders are accepted, and the tools can't write
  scripts (outputs must be media, transcripts or reports).

Effects that need a component are refused with a message naming it when
it isn't usable. `stabilise` can't be combined with `append` yet (stabilise
the clip, then join). Lens correction and HDR to SDR apply to the whole
output.

## Settings

Every setting can come from three places, first match wins:

1. **The app's environment** for the server (`.mcp.json` `env`, Clobster's
   per-server variables). Use this only for values one app must force.
2. **`settings.env`** in ffdsl's data folder (`%LOCALAPPDATA%\ffdsl\settings.env`;
   `FFDSL_SETTINGS` overrides the path): `NAME=value` lines, shared by every
   app that runs ffdsl.
3. The default.

A running server re-reads `settings.env` when it changes, so changes apply
without a restart.

**From a terminal** (you, trusted, no confirmation):

```powershell
ffdsl-mcp config                     # every setting, its value, source and tier
ffdsl-mcp config set whisper on      # names or short aliases
ffdsl-mcp config set dirs "C:\Users\me\Videos;E:\"
ffdsl-mcp config unset gpu           # back to the default
ffdsl-mcp config log                 # recent changes and AI requests
ffdsl-mcp config 2fa enroll          # set up an authenticator app
```

**From the AI** with `ffmpeg_settings_change`: the server shows **its own
description of the change in a window on your desktop** (always on top,
55 s), so the AI can't reword it, and your answer goes straight to the
server:

| Tier | Settings | Approval |
|---|---|---|
| harmless | optional components that only use what you installed (stabilise, rubberband, libplacebo, vmaf, lensfun, whisper, frei0r, ladspa), whisper model, GPU filters, timeouts, sidecars; and turning *anything* off or removing folders | **Approve / Deny** |
| protected | turning on URL inputs, raw `filter_complex`, AviSynth/VapourSynth scripts; adding folders (or clearing the list, which means "anywhere") | **a 6-digit code from your authenticator app**; lasts 60 minutes unless `permanent` or `minutes` |
| terminal only | components/journal folders, hashing limit, the 2FA itself | not possible from the AI |

The authenticator uses standard TOTP (RFC 6238: SHA-1, 6 digits, 30 s), so
Microsoft/Google Authenticator, Aegis, 1Password etc. work. Enrolment is
terminal-only (QR code plus a first code to confirm); each code works once;
5 wrong codes lock code entry for 15 minutes; timed grants revert on their
own. Every request, approval, denial and failed code is logged in
`settings-audit.jsonl` next to `settings.env`. If no window can be shown (no
desktop session), the tool falls back to asking in the chat: a Yes for
harmless changes, the code for protected ones.

**What this protects against:** the AI widening its own access *through
ffdsl's tools*, for example after reading a manipulated file name or web
page. It can't stop an AI that also has a general shell or file access as
you (another MCP server, a computer-use tool) from editing `settings.env`
directly; keep such tools in mind when you grant them.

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
binary above. Settings come from `settings.env` (see [Settings](#settings)),
so the same configuration applies in every app. Other MCP clients that read
a `mcpServers` config (Clobster, Cursor, …) only need the command:

```json
{
  "mcpServers": {
    "ffdsl": { "command": "C:\\Users\\<you>\\.cargo\\bin\\ffdsl-mcp.exe" }
  }
}
```

## Logs

Logs go to stderr (stdout carries the MCP protocol). Set `RUST_LOG=debug`
in `env` for more detail.

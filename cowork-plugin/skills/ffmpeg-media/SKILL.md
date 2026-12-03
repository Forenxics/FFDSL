---
name: ffmpeg-media
description: This skill should be used when the user asks to convert, transcode, compress, trim, cut, clip, resize, re-encode, extract audio from, or inspect a video or audio file; add effects (fit to 1080p/vertical/square, fades, speed, slow motion, reverse, colour, black and white, sepia, denoise, sharpen, vignette, grain, titles/captions, loudness, bass/treble); join clips, add a logo/watermark or background music; or make a thumbnail, contact sheet or GIF; stabilise shaky video, correct lens distortion, convert HDR to SDR, change pitch, apply frei0r/LADSPA plugin effects, transcribe speech to subtitles, or compare video quality (VMAF). Also for "what codec/resolution/length is this video", "how was this video made", "what did we do last time", "do the same to this file", or listing, reporting or repeating earlier media jobs. Uses the ffdsl MCP tools.
---

# Working with media through ffdsl

Use the `ffdsl` MCP tools for all audio/video work. Never write ffmpeg shell commands for the user to run instead.

## Workflow

1. **Probe first.** Call `ffmpeg_probe` on the input to learn its container, duration, codecs, resolution and audio layout. Base every encoding choice on this rather than on assumptions.
2. **Preview.** Call `ffmpeg_build_command` with the planned request. Show the user the `command` and any `warnings` in plain language (e.g. "This will re-encode to H.264 at 1280x720 and write out.mp4").
3. **Run only after the user agrees.** Call `ffmpeg_run` with the same arguments. Report the output path, final duration/size and elapsed time from the result, and the `job.id` it was recorded under.

## Rules the server enforces

- Paths must be **absolute** and inside the allowed folders (the user's Videos and Downloads folders, and the D: drive). If a path is refused, tell the user which folder rule applies. Do not retry with variations.
- Inputs and outputs need a media file extension (.mp4, .mkv, .mov, .mp3, .wav, .png, …).
- An existing output is never replaced unless `overwrite: true`. Ask the user before setting it.
- If a tool returns an error, read the message: it states what to change. Fix that one thing and retry.

## Sensible defaults

| Goal | Request fields |
|---|---|
| Widely compatible MP4 | `video_codec: "libx264"`, `crf: 23`, `preset: "medium"`, `pixel_format: "yuv420p"`, `audio_codec: "aac"`, `audio_bitrate: "160k"` |
| Smaller file, same look | raise `crf` to 26–28 (x264), or use `libx265` with `crf: 28` |
| Change container only | `video_codec: "copy"`, `audio_codec: "copy"` (fast, no quality loss) |
| Trim | `seek` = start time, `duration` = length; use `copy` codecs for speed, re-encode for frame accuracy |
| Resize | `resolution: "1280x720"` (keep the source aspect ratio from the probe) |
| Extract audio | output `.m4a` with `audio_codec: "copy"` when the source is AAC, otherwise `.mp3` with `audio_codec: "libmp3lame"` |

## Effects (`effects`), preferred

Put named effects in `effects`; the server builds and escapes the filter graph, probes the inputs, and reports the expected length. Unknown fields are rejected.

| User asks for | `effects` |
|---|---|
| 1080p without stretching (black bars) | `{"fit": {"width": 1920, "height": 1080}}` |
| Vertical for Reels/Shorts with blurred sides | `{"fit": {"width": 1080, "height": 1920, "mode": "blur"}}` (or `"crop"` to fill) |
| Square | `{"fit": {"width": 1080, "height": 1080, "mode": "crop"}}` |
| Rotate / flip | `{"rotate": "clockwise"}` (`counter_clockwise`, `upside_down`, `flip_horizontal`, `flip_vertical`) |
| Fade in and out | `{"fade_in": 1, "fade_out": 1.5}` |
| Slow motion / faster | `{"speed": 0.5}` / `{"speed": 2}` (0.25–4, pitch kept) |
| Reverse | `{"reverse": true}` (clips up to 60 s) |
| Brighter, punchier | `{"color": {"brightness": 0.05, "contrast": 1.1, "saturation": 1.2}}` |
| Black and white / sepia | `{"look": "black_and_white"}` / `{"look": "sepia"}` |
| Clean up | `{"denoise": "medium", "sharpen": "light"}` |
| Film look | `{"vignette": true, "grain": "light"}` |
| Title / caption | `{"text": [{"text": "Summer 2026", "position": "top", "start": 0, "end": 4}]}` |
| Even out loudness | `{"audio": {"loudness_lufs": -14}}` (-16 for podcasts) |
| Remove hiss, more bass, mute | `{"audio": {"denoise": true, "bass_db": 4}}`, `{"audio": {"mute": true}}` |

Other inputs (absolute paths, same folder rules):
- **Join clips:** `"append": ["D:\\outro.mp4"]`; all are scaled to one frame.
- **Logo / watermark:** `"overlay": {"path": "D:\\logo.png", "position": "bottom_right", "opacity": 0.8}`.
- **Background music:** `"audio_track": {"path": "D:\\music.mp3", "volume_db": -12}`, or `"mode": "replace"` to swap the audio.

Don't set `resolution` or `filter_complex` together with effects, and don't use `copy` codecs for streams that are being changed. Show the user the preview's `output_duration_secs` and any `warnings`.

## Recipe tools

`ffmpeg_thumbnail`, `ffmpeg_contact_sheet`, `ffmpeg_gif` and `ffmpeg_extract_audio` are **dry runs unless `execute: true`**. Call once without `execute`, show the command, and call again with `execute: true` after the user agrees.

## Optional components (extras)

Some effects and tools need an optional component. Call `ffmpeg_components` first when a request needs one, and when the user asks what extras exist. If a component isn't `usable`, tell the user its `setting` and `install` command from that result instead of attempting the job.

| User asks for | Use | Component |
|---|---|---|
| Steady shaky footage | `effects: {"stabilise": "medium"}` (light/strong too; not together with `append`) | stabilise |
| Higher/lower voice, pitch without speed change | `effects: {"audio": {"pitch_semitones": -3}}` | rubberband |
| HDR (PQ/HLG) video looks washed out on normal screens | `effects: {"hdr_to_sdr": true}` | libplacebo |
| Fix fisheye/barrel distortion | `effects: {"lens_correction": {"make": "Canon", "model": "Canon EOS 5D Mark III", "lens": "Canon EF 24-70mm f/2.8L II USM", "focal_length": 24}}` (names as in the lensfun database; ask for the camera and lens) | lensfun |
| Creative plugin effects | `effects: {"video_plugins": [{"name": "glow", "params": "0.5"}]}`; installed names are in `ffmpeg_components` → frei0r `items` | frei0r |
| Audio plugin effects | `effects: {"audio": {"plugins": [{"library": "cmt", "plugin": "...", "controls": "c0=0.5"}]}}` | ladspa |
| Subtitles / transcript from speech | `ffmpeg_transcribe` with output `.srt` (subtitles), `.txt` or `.json`; `language` two-letter or `auto`; `translate: true` for English | whisper |
| "Is this encode good enough?" | `ffmpeg_compare_quality` with `reference` (original) and `distorted` (encode): VMAF 90+ ≈ indistinguishable | vmaf |
| Open an `.avs` / `.vpy` script | use it as `input` (only if enabled; scripts run code) | avisynth / vapoursynth |

The stabilise analysis runs as an extra pass first; previews list it under `pre_commands`.

## Settings (turning things on and off)

`ffmpeg_settings` shows what is switched on. When a request needs something that is off (a component, URL inputs, raw `filter_complex`, another folder), and the user wants it, call `ffmpeg_settings_change` with the change and a one-sentence `reason`. Tell the user a confirmation window will appear on their desktop, and wait for the result:
- harmless changes (components, whisper model, GPU filters, timeouts, turning things off): they click Approve;
- changes that widen access: they type the code from their authenticator app in that window. Never ask for the code in the chat unless the tool says no window could be shown.

Only ask for changes the user wants; never to work around a refusal they didn't ask you to remove. If the tool says no authenticator is set up, tell the user they can make the change themselves with `ffdsl-mcp config set <name> <value>` in a terminal, or set up 2FA with `ffdsl-mcp config 2fa enroll`.

## Progress

Long runs send progress notifications; the final result still has the exit code, elapsed time and output paths.

## Job records (what was done, and reusing it)

Every job that runs is recorded automatically: the exact request, the ffmpeg command, ffmpeg and server versions, timings, warnings, and each input/output file's size, SHA-256 and probe summary. An input made by an earlier job links to that job. The result's `job` object gives the `id`, the record path and the sidecar (`<output>.ffdsl.json` next to the output).

- **Label the steps.** On every executing call, pass `job: {"label": "<what this step does>", "group": "<name for the whole piece of work>"}`, using one `group` for all steps of a multi-step task (e.g. every segment and the final join). Add `notes` for anything a future reader should know (why a setting was chosen, a workaround).
- **Write-ups.** When the user wants a list of what was done, call `ffmpeg_get_job` on the final output with `lineage: true, format: "markdown"`, and `save_to: "<absolute path>.md"` if they want a file. Don't write the account by hand.
- **"How was this made?" / "What did we do?"** Use `ffmpeg_get_job` with `output_path`, or `ffmpeg_list_jobs` (filter by `group`, `query`, `status`).
- **Reuse all or part of it.** `ffmpeg_replay_job` with the `id` and a `changes` merge patch that has only what differs: `{"input": "...", "output": "..."}` for the same treatment on another file, `{"effects": {"speed": 2}}` to change one effect, `{"effects": {"grain": null}}` to remove one. It is a dry run unless `execute: true`, so show the command first, as with any run. To reuse one part (for example just the `effects` block) in a new job, copy it from the record's `request` into a normal `ffmpeg_build_command` / `ffmpeg_run` call.
- For a multi-step workflow, replay each step in lineage order, changing inputs and outputs as needed.

## Raw `filter_complex` (fallback)

Only when no named effect covers the request. `filter_complex` is enabled, restricted to allowlisted stream-only filters (no movie/subtitles/LUT/textfile, which read files). Call `ffmpeg_list_filters` to see what is allowed (no arguments), to search the whole ffmpeg build (`query: "blur"`), or to see what is refused and why (`status: "blocked"`); use it too when the user asks which effects are available. Use `[0:v]`/`[0:a]` as inputs, label outputs, and set `map` to those labels (e.g. `["[v]", "[a]"]`); map `0:a` if the audio is untouched. When a graph changes the video, do not also set `resolution`.

GPU filters (`scale_vulkan`, `scale_qsv`, `avgblur_opencl`, …) are allowed for the GPU types that work on this computer; `ffmpeg_list_filters` lists them under `hardware`. Wrap them as `[0:v]format=nv12,hwupload,scale_vulkan=w=1920:h=1080,hwdownload,format=nv12[v]`, one GPU type per graph; the server sets up the device. If a GPU filter is refused, use the software filter instead (e.g. `scale`).

- Fit to a frame without stretching: `[0:v]scale=1920:1080:force_original_aspect_ratio=decrease,pad=1920:1080:(ow-iw)/2:(oh-ih)/2,setsar=1[v]`
- Fade in/out (duration from the probe, D): `fade=t=in:st=0:d=1,fade=t=out:st=D-1:d=1` and `afade` likewise on audio
- Loudness normalise: `[0:a]loudnorm=I=-14:TP=-1:LRA=11[a]`
- Light sharpen after upscaling: `unsharp=5:5:0.6`

Always preview with `ffmpeg_build_command` and explain each effect in plain words before running.

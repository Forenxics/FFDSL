---
name: ffmpeg-media
description: This skill should be used when the user asks to convert, transcode, compress, trim, cut, clip, resize, re-encode, extract audio from, or inspect a video or audio file, or asks "what codec/resolution/length is this video". Uses the ffdsl MCP tools (ffmpeg_probe, ffmpeg_build_command, ffmpeg_run).
---

# Working with media through ffdsl

Use the `ffdsl` MCP tools for all audio/video work. Never write ffmpeg shell commands for the user to run instead.

## Workflow

1. **Probe first.** Call `ffmpeg_probe` on the input to learn its container, duration, codecs, resolution and audio layout. Base every encoding choice on this rather than on assumptions.
2. **Preview.** Call `ffmpeg_build_command` with the planned request. Show the user the `command` and any `warnings` in plain language (e.g. "This will re-encode to H.264 at 1280x720 and write out.mp4").
3. **Run only after the user agrees.** Call `ffmpeg_run` with the same arguments. Report the output path, final duration/size and elapsed time from the result.

## Rules the server enforces

- Paths must be **absolute** and inside the allowed folders (by default the user's Videos and Downloads folders). If a path is refused, tell the user which folder rule applies. Do not retry with variations.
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

`filter_complex` is disabled unless the user enabled it on the server. Don't propose it by default.

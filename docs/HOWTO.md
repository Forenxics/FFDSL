# How-to recipes

Common jobs, each with **what to ask** your AI assistant and **the request
it sends**. You can send the same JSON yourself from any MCP client. New
here? Start with [GETTING_STARTED.md](GETTING_STARTED.md). The full field
reference is in [ffdsl-mcp/README.md](../ffdsl-mcp/README.md).

Paths must be **absolute** and inside your allowed folders. Every tool that
writes a file previews first: `ffmpeg_build_command` and the recipe tools
without `execute: true` **run nothing** and return the exact command. An
existing output is never replaced unless `overwrite: true`.

**Basics**
- [Inspect a file](#inspect-a-file)
- [Compress a video for sharing](#compress-a-video-for-sharing)
- [Cut out a section](#cut-out-a-section)
- [Make a vertical or square version](#make-a-vertical-or-square-version)
- [Add a title and fades](#add-a-title-and-fades)
- [Join clips](#join-clips)
- [Add a logo and background music](#add-a-logo-and-background-music)
- [Fix the sound level](#fix-the-sound-level)
- [Thumbnails, contact sheets and GIFs](#thumbnails-contact-sheets-and-gifs)
- [Extract the audio](#extract-the-audio)

**Optional components**
- [Stabilise shaky footage](#stabilise-shaky-footage)
- [Subtitles from speech](#subtitles-from-speech)
- [Check quality after compressing](#check-quality-after-compressing)

**Jobs and settings**
- [See what was done to a file](#see-what-was-done-to-a-file)
- [Repeat a job on another file](#repeat-a-job-on-another-file)
- [Change a setting](#change-a-setting)
- [Allow another folder](#allow-another-folder)
- [Use the GPU for scaling](#use-the-gpu-for-scaling)

---

## Inspect a file

> What's in `D:\Footage\interview.mov`?

```json
// ffmpeg_probe
{ "input": "D:\\Footage\\interview.mov" }
```

Returns the container, duration, size, and each stream's codec,
resolution, frame rate, audio channels and sample rate.

## Compress a video for sharing

> Make a smaller 720p MP4 of `interview.mov` that I can send by email.

```json
// ffmpeg_run
{ "input": "D:\\Footage\\interview.mov", "output": "D:\\Footage\\interview_720p.mp4",
  "effects": { "fit": { "width": 1280, "height": 720 } },
  "video_codec": "libx264", "crf": 26, "preset": "slow",
  "audio_codec": "aac", "audio_bitrate": "128k" }
```

`crf` sets quality: lower is better and larger. 18–23 looks close to the
original, 26–28 suits email and chat. `fit` keeps the shape and adds bars
if needed; use `"mode": "crop"` to fill the frame instead.

## Cut out a section

> Take 30 seconds starting at 1:15 from `talk.mp4`, without re-encoding.

```json
// ffmpeg_run
{ "input": "D:\\talk.mp4", "output": "D:\\talk_clip.mp4",
  "seek": "00:01:15", "duration": "30",
  "video_codec": "copy", "audio_codec": "copy" }
```

`copy` is instant and loses nothing, but the cut snaps to the nearest
keyframe, so it can start a little early. For a frame-exact cut, leave out
the two `copy` codecs (it re-encodes).

## Make a vertical or square version

> Make a 9:16 version of `clip.mp4` for Reels, filling the background with a
> blur.

```json
// ffmpeg_run
{ "input": "D:\\clip.mp4", "output": "D:\\clip_vertical.mp4",
  "effects": { "fit": { "width": 1080, "height": 1920, "mode": "blur" } },
  "crf": 21 }
```

Modes: `bars` (default, `bar_color` sets the colour), `blur`, `crop`
(fills the frame, cuts the edges) and `stretch`. Use 1080×1080 for square.

## Add a title and fades

> Put "Summer 2026" at the top for the first four seconds, and fade in and
> out.

```json
// ffmpeg_run
{ "input": "D:\\clip.mp4", "output": "D:\\clip_titled.mp4",
  "effects": {
    "text": [{ "text": "Summer 2026", "position": "top", "size": 64, "end": 4 }],
    "fade_in": 1, "fade_out": 1.5 } }
```

Each `text` entry can have `position` (`top`, `center`, `bottom`,
`top_left`, …), `size`, `color`, `background`, `start` and `end` (seconds).
Fades apply to both picture and sound.

## Join clips

> Join `intro.mp4`, `main.mp4` and `outro.mp4` into one video.

```json
// ffmpeg_run
{ "input": "D:\\intro.mp4", "output": "D:\\full.mp4",
  "append": ["D:\\main.mp4", "D:\\outro.mp4"],
  "effects": { "fit": { "width": 1920, "height": 1080 } } }
```

Clips can differ in size and frame rate: each is fitted to the same frame,
with bars where the shape differs (`blur` mode is not applied to joined
clips yet). Up to 20 clips; a clip without sound gets silence.

## Add a logo and background music

> Put `logo.png` in the corner at 80% opacity and mix `music.mp3` quietly
> underneath.

```json
// ffmpeg_run
{ "input": "D:\\clip.mp4", "output": "D:\\clip_branded.mp4",
  "overlay": { "path": "D:\\logo.png", "position": "bottom_right",
               "width_fraction": 0.12, "opacity": 0.8 },
  "audio_track": { "path": "D:\\music.mp3", "mode": "mix", "volume_db": -14 } }
```

`"mode": "replace"` uses the music instead of the original sound. The music
is trimmed to the video's length.

## Fix the sound level

> Make the audio of `podcast.mp4` a standard loudness and add a little bass.

```json
// ffmpeg_run
{ "input": "D:\\podcast.mp4", "output": "D:\\podcast_level.mp4",
  "effects": { "audio": { "loudness_lufs": -16, "bass_db": 3, "denoise": true } } }
```

−14 LUFS suits YouTube and streaming, −16 podcasts. `mute: true` removes
the sound.

## Thumbnails, contact sheets and GIFs

> Give me a thumbnail of `clip.mp4` at 12 seconds, a contact sheet, and a
> 5-second GIF starting at 0:20.

```json
// ffmpeg_thumbnail
{ "input": "D:\\clip.mp4", "output": "D:\\clip_thumb.jpg", "at_secs": 12, "width": 1280, "execute": true }

// ffmpeg_contact_sheet
{ "input": "D:\\clip.mp4", "output": "D:\\clip_sheet.png", "columns": 5, "rows": 4, "execute": true }

// ffmpeg_gif
{ "input": "D:\\clip.mp4", "output": "D:\\clip.gif", "start_secs": 20, "length_secs": 5,
  "width": 480, "fps": 12, "execute": true }
```

Without `execute: true` these return a preview only. GIFs are limited to
30 seconds.

## Extract the audio

> Save the soundtrack of `concert.mp4` as an MP3.

```json
// ffmpeg_extract_audio
{ "input": "D:\\concert.mp4", "output": "D:\\concert.mp3", "bitrate": "256k", "execute": true }
```

Supported outputs: `.mp3`, `.m4a`, `.aac`, `.wav`, `.flac`, `.opus`,
`.ogg`. AAC audio saved as `.m4a` is copied without re-encoding.

---

## Stabilise shaky footage

Needs the `stabilise` component (built into the full ffmpeg build):
`ffdsl-mcp config set stabilise on`.

> Stabilise `walk.mp4`, medium strength.

```json
// ffmpeg_run
{ "input": "D:\\walk.mp4", "output": "D:\\walk_stable.mp4",
  "effects": { "stabilise": "medium" } }
```

`light`, `medium` or `strong`. It runs two passes (analyse, then correct),
so it takes about twice as long. Stabilise a clip before joining it to
others.

## Subtitles from speech

Needs the `whisper` component: `ffdsl-mcp install whisper base`, then
`ffdsl-mcp config set whisper on`.

> Make English subtitles for `interview.mov`.

```json
// ffmpeg_transcribe
{ "input": "D:\\interview.mov", "output": "D:\\interview.srt",
  "language": "auto", "execute": true }
```

Output can be `.srt`, `.txt` or `.json`. `language` is a two-letter code
or `auto`; `translate: true` translates into English. Larger models
(`small`, `large-v3-turbo-q5_0`) are more accurate and slower; install one
and pass `"model": "small"`.

## Check quality after compressing

Needs the `vmaf` component: `ffdsl-mcp config set vmaf on`.

> How much quality did the 720p copy lose?

```json
// ffmpeg_compare_quality
{ "reference": "D:\\Footage\\interview.mov", "distorted": "D:\\Footage\\interview_720p.mp4" }
```

Returns VMAF (0–100; above about 93 is hard to tell apart from the
original), PSNR and SSIM. It writes nothing. `subsample: 5` scores every
fifth frame, for speed on long videos.

---

## See what was done to a file

> How was `final.mp4` made?

```json
// ffmpeg_get_job
{ "output_path": "D:\\final.mp4", "lineage": true, "format": "markdown",
  "save_to": "D:\\final_report.md" }
```

`lineage: true` follows every input back to the job that made it, so a
video built from several steps gets a step-by-step report. `ffmpeg_list_jobs`
lists recent jobs (`query`, `group`, `status`, `limit`).

## Repeat a job on another file

> Do the same to `clip2.mp4`.

```json
// ffmpeg_replay_job
{ "id": "<job id from the earlier result>",
  "changes": { "input": "D:\\clip2.mp4", "output": "D:\\clip2_final.mp4" },
  "execute": true }
```

`changes` is a JSON merge patch over the recorded request: change any field,
or remove one with `null`, e.g. `{"effects": {"fade_in": null}}`. Without
`execute: true` it previews.

---

## Change a setting

**In a terminal** (no confirmation needed; you are trusted):

```powershell
ffdsl-mcp config                        # list settings, values and tiers
ffdsl-mcp config set rubberband on
ffdsl-mcp config set run_timeout 7200
ffdsl-mcp config unset gpu              # back to the default
ffdsl-mcp config log                    # recent changes and AI requests
```

**Through the assistant:**

> Turn on rubberband in ffdsl.

The assistant calls `ffmpeg_settings_change`; a window on your desktop
shows the change and you click **Approve**. Changes apply immediately.

## Allow another folder

Adding a folder widens access, so it needs a code from your authenticator
app (set up with `ffdsl-mcp config 2fa enroll`).

> Let ffdsl use `E:\Footage` for the next hour.

```json
// ffmpeg_settings_change
{ "changes": { "dirs": "C:\\Users\\me\\Videos;E:\\Footage" },
  "reason": "Edit the footage on drive E:", "minutes": 60 }
```

The window shows the folder list before and after, and asks for the code.
The grant reverts by itself after 60 minutes, unless the request has
`"permanent": true`. In a terminal: `ffdsl-mcp config set dirs "…;E:\Footage"`.

## Use the GPU for scaling

Needs `filter_complex` enabled (protected: `ffdsl-mcp config set
filter_complex on`). The server tests each GPU type when it starts;
`ffmpeg_list_filters` with `"query": "vulkan"` shows what passed.

```json
// ffmpeg_run
{ "input": "D:\\clip_4k.mp4", "output": "D:\\clip_1080p.mp4",
  "filter_complex": "[0:v]format=nv12,hwupload,scale_vulkan=w=1920:h=1080,hwdownload,format=nv12[v]",
  "map": ["[v]", "0:a"], "audio_codec": "copy" }
```

`map` picks what goes into the output: the graph's `[v]` and the input's
audio. Leave out `"0:a"` if the input has no sound. Wrap GPU filters in `hwupload` … `hwdownload`, and use one GPU type per
graph. For everyday jobs the named `effects` are simpler and need no
setting.

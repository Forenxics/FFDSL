# Getting started

This guide takes you from nothing to an AI assistant editing video on your
computer through ffdsl, in about 15 minutes. It is written for Windows; the
[macOS and Linux](#macos-and-linux) notes at the end cover the differences.

- [1. Install the prerequisites](#1-install-the-prerequisites)
- [2. Build and install the server](#2-build-and-install-the-server)
- [3. Choose the folders it may use](#3-choose-the-folders-it-may-use)
- [4. Connect an AI app](#4-connect-an-ai-app)
- [5. Your first job](#5-your-first-job)
- [6. Set up the authenticator (recommended)](#6-set-up-the-authenticator-recommended)
- [7. Add optional components](#7-add-optional-components)
- [Updating](#updating)
- [Troubleshooting](#troubleshooting)
- [Using the Rust library directly](#using-the-rust-library-directly)

For task-by-task recipes, see [HOWTO.md](HOWTO.md).

## 1. Install the prerequisites

You need **Rust** (1.82 or newer), **ffmpeg** and **git**.

```powershell
winget install Rustlang.Rustup        # then open a new terminal
winget install Gyan.FFmpeg            # the "full" build: includes vid.stab, rubberband, libplacebo, vmaf, whisper, frei0r, lensfun
winget install Git.Git
```

Check them in a **new** terminal (so `PATH` is refreshed):

```powershell
rustc --version
ffmpeg -version     # first line shows the version, e.g. "ffmpeg version 9.1-full_build-www.gyan.dev"
ffprobe -version
```

Any ffmpeg build works for the basics. The optional components in step 7
need a build that includes them; the gyan.dev *full* build has all of them.

## 2. Build and install the server

```powershell
git clone https://github.com/Forenxics/FFDSL.git
cd FFDSL
cargo install --path ffdsl-mcp
```

This compiles the server and copies it to
`%USERPROFILE%\.cargo\bin\ffdsl-mcp.exe`, which Rust's installer already put
on your `PATH`. Check it:

```powershell
ffdsl-mcp help        # the command-line help
ffdsl-mcp config      # every setting, its value and where it comes from
```

> **The server and the command-line tool are the same program.** Run with no
> arguments, `ffdsl-mcp` is the MCP server and waits for an AI app on its
> input (press Ctrl+C to leave). With arguments (`config`, `components`,
> `install`, `help`) it is the settings and installation tool.

## 3. Choose the folders it may use

By default the server may read and write media files in **any** folder.
Limit it to the folders you work in:

```powershell
ffdsl-mcp config set dirs "C:\Users\<you>\Videos;C:\Users\<you>\Downloads"
```

Separate folders with `;`. A folder that is missing (an unplugged drive,
say) is fine: files there are refused until it is back. Settings are stored
in `%LOCALAPPDATA%\ffdsl\settings.env` and shared by every app that runs
ffdsl; a running server picks up changes without a restart.

Even without this, the server only ever touches files with media extensions
(`.mp4`, `.mkv`, `.mp3`, `.png`, …), never replaces a file unless asked to,
and refuses network inputs. See [Security model](../ffdsl-mcp/README.md#security-model).

## 4. Connect an AI app

The app only needs to know the command; everything else comes from
`settings.env`.

### Claude Desktop

Current Claude Desktop builds start local servers only from **plugins**.
Package the plugin folder and install it:

```powershell
cd FFDSL
# The plugin's server config: just the command (settings come from settings.env).
'{ "mcpServers": { "ffdsl": { "command": "${USERPROFILE}\\.cargo\\bin\\ffdsl-mcp.exe" } } }' |
  Set-Content -Encoding ascii cowork-plugin\.mcp.json
tar -a -c -f ffdsl.zip -C cowork-plugin .
Move-Item -Force ffdsl.zip ffdsl.plugin
```

Then open `ffdsl.plugin` in Claude Desktop (or add it from the plugins
settings), and **fully quit and restart** Claude Desktop. The plugin's
`.mcp.json` runs `%USERPROFILE%\.cargo\bin\ffdsl-mcp.exe`, and its
**ffmpeg-media** skill teaches Claude to inspect the file, preview the
exact command and run it only after you confirm.

### Claude Code

```powershell
claude mcp add ffdsl -- "$env:USERPROFILE\.cargo\bin\ffdsl-mcp.exe"
```

### Clobster, Cursor and other apps with an `mcpServers` config

```json
{
  "mcpServers": {
    "ffdsl": { "command": "C:\\Users\\<you>\\.cargo\\bin\\ffdsl-mcp.exe" }
  }
}
```

Leave the per-server environment variables empty unless one app must force
a value: anything set there overrides `settings.env` for that app only.

**Check:** the app should list 16 tools whose names start with `ffmpeg_`.
If it shows fewer, it is running an older copy (see
[Troubleshooting](#troubleshooting)).

## 5. Your first job

Put a short video in one of your allowed folders and ask, in plain words:

> What's in `C:\Users\<you>\Videos\clip.mp4`?

The assistant calls `ffmpeg_probe` and tells you the length, resolution,
codecs and audio. Then:

> Make a 720p copy for email, called `clip_small.mp4`.

It calls `ffmpeg_build_command` first, which **runs nothing** and returns the
exact ffmpeg command, and asks you to confirm. After you say yes it calls
`ffmpeg_run`, and long jobs show live progress. An existing file is never
overwritten unless you ask.

Every job that runs is recorded. Try:

> What did we do to clip_small.mp4?

That's `ffmpeg_get_job`, which shows the exact request, command, ffmpeg
version and file hashes. Next to the output there is also a
`clip_small.mp4.ffdsl.json` with the same record.

## 6. Set up the authenticator (recommended)

The assistant can ask to change ffdsl's settings with
`ffmpeg_settings_change`. You approve each request in a small window that
the server opens on your desktop, showing the server's own description of
the change, which the AI can't reword:

- **Harmless changes** (turning a component or feature on or off, GPU
  filters, timeouts, removing folders) need **Approve**.
- **Changes that widen access** (adding folders, URL inputs, raw
  `filter_complex`, script inputs) need a **6-digit code from an
  authenticator app**. Without the authenticator set up, they can only be
  made from the terminal.

Set it up once, in a terminal:

```powershell
ffdsl-mcp config 2fa enroll
```

Scan the QR code with Microsoft Authenticator, Google Authenticator, Aegis,
1Password or any other TOTP app, then type the code it shows to confirm.
`ffdsl-mcp config 2fa status` shows whether it is set up;
`ffdsl-mcp config 2fa enroll --replace` moves it to a new phone;
`ffdsl-mcp config 2fa disable` removes it.

Now try:

> Add `E:\Footage` to ffdsl's folders for an hour.

A window asks for your code. Grants made this way expire after 60 minutes
unless the request says otherwise. `ffdsl-mcp config log` lists every
request, approval and denial.

## 7. Add optional components

Some features are off until you turn them on, and some need a one-time
download:

```powershell
ffdsl-mcp components                  # what each adds and whether it's ready
ffdsl-mcp install whisper base        # speech-to-text model (~150 MB)
ffdsl-mcp config set whisper on
ffdsl-mcp config set stabilise on     # built into the full ffmpeg build; just turn it on
```

| Component | Adds | Install |
|---|---|---|
| `stabilise` | remove camera shake | built in |
| `rubberband` | pitch shift, better-sounding speed changes | built in |
| `libplacebo` | HDR → SDR on the GPU (Vulkan) | built in |
| `vmaf` | quality scores (`ffmpeg_compare_quality`) | built in |
| `lensfun` | lens distortion correction | `ffdsl-mcp install lensfun` |
| `whisper` | speech → subtitles (`ffmpeg_transcribe`) | `ffdsl-mcp install whisper [model]` |
| `frei0r` | about 100 extra video effects | `ffdsl-mcp install frei0r` |
| `ladspa` | audio plugins | copy 64-bit libraries into the folder `ffdsl-mcp install ladspa` names |
| `avisynth`, `vapoursynth` | `.avs` / `.vpy` scripts as inputs (**these run code**) | `ffdsl-mcp install avisynth` / `vapoursynth` |

Downloads are checked against pinned SHA-256 hashes and kept in
`%LOCALAPPDATA%\ffdsl\components`. Turning a component on before it is
installed is harmless; the tools say what is missing. Details:
[Optional components](../ffdsl-mcp/README.md#optional-components).

## Updating

```powershell
cd FFDSL
git pull
# quit every app that runs ffdsl (Windows locks a running .exe), then:
cargo install --path ffdsl-mcp
```

Restart the apps. Reinstall the Claude Desktop plugin only when
`cowork-plugin/` changed (see the [changelog](../ffdsl-mcp/CHANGELOG.md)).

## Troubleshooting

| Symptom | Cause and fix |
|---|---|
| `cargo install` fails with *Access is denied (os error 5)* | An app is still running the server. Quit it fully (Claude Desktop: tray icon → Quit) and retry. If you can't, rename the running `ffdsl-mcp.exe` to `ffdsl-mcp.exe.old` and install again. |
| The app lists fewer than 16 tools, or none | It runs an old copy, or the server couldn't start. Run `ffdsl-mcp` (no arguments) in a terminal: if a setting is invalid it stops with a message naming it; otherwise it waits for input (Ctrl+C). Check the app's config points at `%USERPROFILE%\.cargo\bin\ffdsl-mcp.exe` and read its MCP log for the server's stderr. |
| *"… is outside the allowed folders"* | Add the folder: `ffdsl-mcp config set dirs "<old list>;<new folder>"`, or ask the assistant (authenticator code needed). `ffdsl-mcp config` shows the current list. |
| *"output already exists"* | Nothing was changed. Choose another name, or say you want it replaced (`overwrite: true`). |
| A component says it is not usable | `ffdsl-mcp components` shows which part is missing: the setting, the ffmpeg build, or the install. |
| No approval window appears | The server falls back to asking in the chat when it can't show a window (no desktop session). If a window was expected, check it isn't behind a full-screen app; it closes after 55 seconds. |
| GPU filters are refused | The server tests each GPU type at startup; only types that pass are allowed. Restart it after installing a GPU driver. `ffmpeg_list_filters` shows each type's result. |

For more detail set `RUST_LOG=debug` in the app's environment for the
server; logs go to stderr, which the app records in its MCP log.

## macOS and Linux

- Install ffmpeg with Homebrew (`brew install ffmpeg`) or your package
  manager. Check which optional components your build includes with
  `ffdsl-mcp components`.
- The binary is `~/.cargo/bin/ffdsl-mcp`; use that path in the app's config.
- Folders in `dirs` are separated by `:` instead of `;`.
- Settings live in `~/Library/Application Support/ffdsl/settings.env`
  (macOS) or `~/.local/share/ffdsl/settings.env` (Linux); `ffdsl-mcp config
  path` prints the exact location.
- Approval windows use `osascript` on macOS and `zenity` on Linux.
- The Claude Desktop plugin's `.mcp.json` uses a Windows path; change its
  `command` to `${HOME}/.cargo/bin/ffdsl-mcp` before packaging.

## Using the Rust library directly

The `ffdsl` crate can be used without the server, to build and run ffmpeg
pipelines from Rust with typed options, timeouts, cancellation and
progress. See the [library guide](LIBRARY_GUIDE.md) and its runnable
examples.

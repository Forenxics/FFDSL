# FFDSL

Let an AI assistant edit your video and audio safely, using ffmpeg on your
own computer.

FFDSL is two things:

- **`ffdsl-mcp`**, an [MCP](https://modelcontextprotocol.io) server that gives
  AI apps (Claude Desktop, Claude Code, Clobster, Cursor, …) 16 ffmpeg tools:
  inspect, convert, trim, resize, add effects, join, add logos and music,
  make thumbnails, contact sheets and GIFs, transcribe speech, and score
  quality. Every job is previewed before it runs and recorded afterwards.
- **`ffdsl`**, the Rust library underneath: a typed DSL for building and
  running ffmpeg pipelines, with timeouts, cancellation, overwrite protection,
  correct filter-graph escaping and live progress.

You ask in plain words ("make a vertical version with a title and fade it
out"). The assistant shows you the exact ffmpeg command, and runs it once
you confirm.

## Why not just give the AI a shell?

The model reads file names, metadata and web pages that might be written
to steer it. FFDSL enforces its own rules, whatever the model says:

- only media files, only in folders you allow, never overwriting without
  being asked, no network inputs unless you turn them on;
- named effects instead of raw ffmpeg arguments, with raw filter graphs
  limited to an allowlist of stream-only filters;
- settings the AI asks to change are approved by **you, in a window on your
  desktop**; anything that widens access needs a **code from your
  authenticator app**;
- every job recorded with its exact command, software versions and file
  hashes, so you can see, report and repeat what was done.

## Documentation

| Read this | For |
|---|---|
| [Getting started](docs/GETTING_STARTED.md) | Install, connect an AI app, first job, authenticator, optional components, troubleshooting |
| [How-to recipes](docs/HOWTO.md) | Common jobs: compress, trim, vertical video, titles, joining, logo and music, loudness, GIFs, stabilising, subtitles, settings |
| [ffdsl-mcp reference](ffdsl-mcp/README.md) | Every tool and field, effects, job records, security model, GPU filters, components, settings |
| [Library guide](docs/LIBRARY_GUIDE.md) | Using the Rust library in your own programs, or having an AI model write them; 11 runnable [examples](ffdsl/examples) |
| [ffdsl library reference](ffdsl/README.md) | The crate's API in detail |
| [Claude Desktop plugin](cowork-plugin/README.md) | The plugin and its skill |
| Changelogs: [ffdsl-mcp](ffdsl-mcp/CHANGELOG.md), [ffdsl](ffdsl/CHANGELOG.md) | What changed in each release |
| [SECURITY.md](SECURITY.md) | Reporting a vulnerability |
| [CONTRIBUTING.md](CONTRIBUTING.md) | Building, testing, commit and release conventions |
| [AUDIT.md](AUDIT.md), [PROJECT_STATUS.md](PROJECT_STATUS.md) | Code audit and its fixes; task list and timeline |

## Quick start (Windows)

```powershell
winget install Rustlang.Rustup
winget install Gyan.FFmpeg        # then open a new terminal
git clone https://github.com/Forenxics/FFDSL.git
cd FFDSL
cargo install --path ffdsl-mcp
ffdsl-mcp config set dirs "C:\Users\<you>\Videos"
```

Then connect your AI app. The full steps, including macOS and Linux, are in
[Getting started](docs/GETTING_STARTED.md).

## Repository layout

```text
ffdsl/            the Rust library (crate `ffdsl`)
ffdsl-mcp/        the MCP server and command-line tool (crate `ffdsl-mcp`)
cowork-plugin/    the Claude Desktop plugin (server config + skill)
docs/             getting started and how-to guides
```

## Build and test

```sh
cargo build --workspace
cargo fmt --all --check
cargo test --workspace      # end-to-end tests need ffmpeg/ffprobe on PATH; otherwise they pass without running
cargo clippy --workspace --all-targets -- -D warnings
```

Requires Rust 1.82+ and `ffmpeg`/`ffprobe` on `PATH`.

## Versioning

Git with [conventional commits](https://www.conventionalcommits.org)
(`feat:`, `fix:`, `docs:` …). Each crate is versioned independently
([SemVer](https://semver.org)), and every release is tagged
`<crate>-v<version>`, e.g. `ffdsl-v0.4.0` or `ffdsl-mcp-v0.7.0`. Changelogs
are written by hand.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT), at your option.

Unless you explicitly state otherwise, any contribution you intentionally
submit for inclusion in this work, as defined in the Apache-2.0 license,
shall be dual licensed as above, without any additional terms or conditions.

ffmpeg itself is a separate program under its own licence (LGPL/GPL,
depending on the build); FFDSL runs it but doesn't include it.

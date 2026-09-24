# ffdsl workspace

Two crates, versioned independently:

- [`ffdsl`](ffdsl/): a typed Rust DSL for building and running ffmpeg
  pipelines, with timeouts, cancellation, overwrite protection, filter-graph
  escaping, structured progress, effect presets, multi-input
  compositions and recipes (thumbnail, contact sheet, GIF, audio).
- [`ffdsl-mcp`](ffdsl-mcp/): an MCP server exposing `ffdsl` as tools over
  stdio, with a security policy for LLM callers and live progress.
- [`cowork-plugin`](cowork-plugin/): the Claude Desktop plugin that runs the
  server.

Also here:
- [`PROJECT_STATUS.md`](PROJECT_STATUS.md): task list and status.
- [`AUDIT.md`](AUDIT.md): the code audit and how each finding was fixed.
- Per-crate changelogs.

## Versioning

Git with conventional commits (`feat:`, `fix:`, `docs:` …). Each crate is
versioned independently (SemVer) and every release is tagged
`<crate>-v<version>`, e.g. `ffdsl-v0.3.0`, `ffdsl-mcp-v0.3.0`. Changelogs are
written by hand.

## Build and test

```sh
cargo build --workspace
cargo test --workspace      # end-to-end tests need ffmpeg/ffprobe on PATH; otherwise they pass without running
cargo clippy --workspace --all-targets
```

## Requirements

- Rust 1.82+.
- `ffmpeg` and `ffprobe` on `PATH`.

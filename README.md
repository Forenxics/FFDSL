# ffdsl workspace

Two crates, versioned independently:

- [`ffdsl`](ffdsl/): a typed Rust DSL for building and running ffmpeg
  pipelines, with timeouts, cancellation, overwrite protection, filter-graph
  escaping, and structured progress.
- [`ffdsl-mcp`](ffdsl-mcp/): an MCP server exposing `ffdsl` as tools over
  stdio, with a security policy for LLM callers.

Also here:
- [`PROJECT_STATUS.md`](PROJECT_STATUS.md): task list and status.
- [`AUDIT.md`](AUDIT.md): the code audit and how each finding was fixed.
- Per-crate changelogs.

## Build and test

```sh
cargo build --workspace
cargo test --workspace      # end-to-end tests need ffmpeg/ffprobe on PATH; otherwise they pass without running
cargo clippy --workspace --all-targets
```

## Requirements

- Rust 1.82+.
- `ffmpeg` and `ffprobe` on `PATH`.

# ffdsl / ffdsl-mcp — Project Status

Last updated: 2026-09-22 (session 2: audit + fixes)

## Summary

A Rust DSL (`ffdsl`) for building and running ffmpeg pipelines, plus an MCP
server (`ffdsl-mcp`) that exposes it as tools over stdio for local,
single-user use (e.g. from Claude Desktop). The project lives at
`C:\Users\patri\source\ffdsl`.

**Current version: ffdsl 0.2.0, ffdsl-mcp 0.2.0.** All 19 audit findings
are fixed (see `AUDIT.md`, "Resolution"). Waiting on the user's
`cargo build`/`test`/`clippy` on Windows to confirm the crates.io-dependent
glue compiles.

Scope decisions (2026-09-22):

| Decision | Choice |
|---|---|
| Language | Rust (MSRV 1.82) |
| ffprobe | Included (`ffmpeg_probe` tool) |
| MCP execution model | Dry-run default (`ffmpeg_build_command`); explicit `ffmpeg_run` executes |
| Deployment | Local single-user; policy layer because the caller is an LLM (updated after audit H3) |
| Progress reporting | Final result only over MCP (v1); progress callbacks in the library |
| Filter presets | Deferred to v2 |
| Versioning | Independent SemVer per crate |
| Process execution | Built-in std runner (replaced `ffmpeg-sidecar` + `ffprobe` crates in 0.2.0) |

## Task list

Stages: waiting → started → in progress → testing → completed

| # | Task | Status |
|---|---|---|
| 1 | Scaffold Cargo workspace (ffdsl + ffdsl-mcp) | completed |
| 2 | ffdsl: core types (Input/Output/Pipeline) | completed |
| 3 | ffdsl: FilterGraph builder | completed |
| 4 | ffdsl: execution layer | completed (rewritten in task 11) |
| 5 | ffdsl: ffprobe wrapper | completed (rewritten in task 11) |
| 6 | ffdsl-mcp: server scaffold (rmcp stdio) | completed |
| 7 | ffdsl-mcp: tool implementations | completed |
| 8 | Documentation pass (README, CHANGELOG per crate) | completed |
| 9 | Testing pass (build/test/clippy clean) | completed (v0.1.0) |
| 10 | Code audit (see `AUDIT.md`) | completed: 3 High, 7 Medium, 9 Low |
| 11 | Fix H1/M1/H2/M2: std-only runner (null stdin, `-nostdin`/`-n`, exists pre-check, UTF-8-safe tail, timeout, cancel-on-drop, always reap) | testing: 30+ sandbox tests vs real ffmpeg pass; awaiting Windows build |
| 12 | Fix M5/L6: filter-graph escaping + validation + double-consumption check | testing: 16 values round-trip exactly through real ffmpeg; awaiting Windows build |
| 13 | Fix M4: exact `argv()` + platform-quoted preview | testing: POSIX quoting round-trips via `sh`; awaiting Windows build |
| 14 | Fix H3/M3/M6/M7/L1/L9: policy layer, `isError` results, annotations, probe validation, instructions, README | testing: policy + tools logic verified (16 tests, differential vs ffmpeg parser); rmcp glue unverified until Windows build |
| 15 | Low-severity cleanups (L2–L8) + integration tests | testing: awaiting Windows build |
| 16 | User compiles 0.2.0 on Windows; fix any rmcp API mismatches | waiting |
| 17 | Wire into Claude Desktop and try the tools live | in progress: packaged as a Cowork plugin (`cowork-plugin/`, `ffdsl.plugin`); awaiting install + first live call |

## Notes / known risks

- **Crates.io can't be reached from Claude's environments.** Both the cloud
  sandbox and the linked device's shell sit behind an org network policy
  that blocks `index.crates.io`. Only the user's own `cargo build` can
  verify crate-dependent code.
  - **Mitigation adopted in session 2:** keep logic in dependency-free
    modules (`exec`, `tail`, `quote`, `progress_parse`, `filter_graph`,
    `pipeline`, `input`, `output`, `policy`). These compile and run in the
    sandbox against its real ffmpeg 6.1: 71 tests, clippy clean.
  - Only the thin crates.io glue remains unverified until the user builds:
    `error.rs`, `progress.rs`, `run.rs`, `probe.rs`, `lib.rs`, `server.rs`,
    `main.rs`.
- **Most likely compile issues** are the three rmcp 3.4 APIs used for the
  first time, each confirmed only from SDK source summaries:
  - `CallToolResult.is_error` field (used by `tool_error` in `server.rs`);
  - `ServerConfig.instructions` field (in `get_info`);
  - `#[tool(annotations(read_only_hint = …, destructive_hint = …, …))]`
    syntax.
- **The file bridge (`device_commit_files`) sometimes silently no-ops.** It
  reports `"written"` but the file on disk is unchanged. After every commit,
  stage the file back and compare byte counts or checksums; retry once if
  they differ.
- **Folder access (`C:\Users\patri\source`) can lapse after a reconnect**
  and may need re-granting.
- Earlier rmcp 3.4 API lessons (still valid):
  - `Parameters` is at `rmcp::handler::server::wrapper::Parameters`;
  - `Content` became `ContentBlock`;
  - use `ServerConfig::new(caps)` instead of a `ServerInfo {..}` literal;
  - `#[tool_handler(...)]` args must be literals.
- **This Claude Desktop build (2.2553.x) ignores `claude_desktop_config.json` for MCP servers.** The Developer screen is empty, and no server from that file (not even the long-working `notebooklm-mcp`) has been launched since 15 May 2026 according to the logs. The app only runs local servers that come from **plugins**. So ffdsl-mcp ships as a plugin: `cowork-plugin/`, packaged as `ffdsl.plugin`. Its `.mcp.json` points at `${USERPROFILE}\.cargo\bin\ffdsl-mcp.exe`, so `cargo install --path ffdsl-mcp` updates it without repackaging. The other servers in that file (notebooklm, ejbca, plxvault) need the same treatment to work again.
- `ffdsl-mcp/src/paths.rs` was replaced by `policy.rs` and should be
  deleted on disk. It's harmless if left: nothing declares it.

## Open for later

- Wire into Claude Desktop and exercise the tools live (task 17).
- Versioning/release framework beyond independent per-crate SemVer (e.g.
  conventional commits, `cargo-release`): not decided yet; ask before the
  first tagged release.
- Deferred to v2: filter-graph presets, progress streaming over MCP, and
  multi-input requests in the MCP tool surface (the library already
  supports multiple inputs).

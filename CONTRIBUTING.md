# Contributing

Thanks for helping. This page covers building, testing, and how changes
are committed and released.

## Set up

Install Rust 1.82+ and ffmpeg (see
[Getting started](docs/GETTING_STARTED.md#1-install-the-prerequisites)), then:

```sh
git clone https://github.com/Forenxics/FFDSL.git
cd FFDSL
cargo build --workspace
```

On Windows, if an AI app is running the installed server while you build,
that's fine: it runs `%USERPROFILE%\.cargo\bin\ffdsl-mcp.exe`, not the copy
in `target\`. Don't point an app at `target\`, or Windows locks the file
and builds fail.

## Before you open a pull request

```sh
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

- The code is not rustfmt-formatted yet; keep to the surrounding style and
  don't reformat code you aren't changing.
- Tests that run real ffmpeg skip themselves when `ffmpeg`/`ffprobe` aren't
  on `PATH`. Run them with ffmpeg installed before submitting changes to
  effects, components or the runner.
- Add or update tests with the change. Security rules (`policy.rs`,
  `settings.rs`, `totp.rs`) need a test for what is refused as well as what
  is allowed.
- Update the docs that describe the behaviour: the crate README, the
  guides in `docs/`, the tool descriptions in `server.rs`, and the plugin
  skill (`cowork-plugin/skills/ffmpeg-media/SKILL.md`) if the AI should use
  it differently.
- Add a line under a `## [Unreleased]` heading at the top of the crate's
  `CHANGELOG.md` (create the heading if it isn't there).

## Design rules

- **The server enforces, the model is not trusted.** Anything that reads or
  writes a file, loads code or reaches the network is checked in the server,
  not left to the tool description.
- **Paths that filters read or write are chosen by the server**, never
  taken from a request.
- **Named effects first.** Add a typed field to `Effects` rather than
  widening `filter_complex`.
- **Errors explain what to fix.** Every refusal comes back as a tool result
  the model can read and correct.
- No new dependency without a reason; prefer the standard library and
  small, maintained crates.

## Commits and releases

- [Conventional commits](https://www.conventionalcommits.org): `feat:`,
  `fix:`, `docs:`, `refactor:`, `test:`, `chore:`, with a scope where it
  helps (`feat(mcp): …`, `fix(effects): …`). A breaking change gets `!`
  (`feat(mcp)!: …`) and a `BREAKING CHANGE:` footer.
- Each crate has its own [SemVer](https://semver.org) version. A release
  bumps the crate's `Cargo.toml`, renames `[Unreleased]` in its changelog
  to the new version and date, and is tagged `<crate>-v<version>`
  (annotated), e.g. `git tag -a ffdsl-mcp-v0.8.0 -m "ffdsl-mcp 0.8.0"`.
- When the plugin changes, bump `cowork-plugin/.claude-plugin/plugin.json`
  to match the server version.
- `PROJECT_STATUS.md` holds the task list (waiting → started → in progress →
  testing → completed) and is updated at the end of each working session.

## Licence of contributions

By contributing, you agree that your contribution is dual licensed under
MIT or Apache-2.0, as described in the [README](README.md#license).

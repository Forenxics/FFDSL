//! `ffdsl-mcp`: an MCP server exposing [`ffdsl`]'s ffmpeg pipeline builder
//! and runner as tools over stdio, for local single-user use (e.g. from
//! Claude Desktop).
//!
//! Tools:
//! - `ffmpeg_probe`: inspect a media file (read-only).
//! - `ffmpeg_build_command`: preview the exact command (read-only, runs nothing).
//! - `ffmpeg_run`: execute it (destructive: writes the output file), with live
//!   progress notifications.
//! - `ffmpeg_thumbnail`, `ffmpeg_contact_sheet`, `ffmpeg_gif`,
//!   `ffmpeg_extract_audio`: one-call recipes (dry run unless `execute`).
//! - `ffmpeg_list_filters`: the local ffmpeg build's filters, marked allowed
//!   or blocked for `filter_complex` (read-only). GPU filters are allowed
//!   for the GPU types that pass a test run here (see `hw.rs`).
//! - `ffmpeg_list_jobs`, `ffmpeg_get_job`, `ffmpeg_replay_job`: the job
//!   records every executed job leaves (see `jobs.rs`), and repeating a job.
//!
//! - `ffmpeg_components`, `ffmpeg_transcribe`, `ffmpeg_compare_quality`:
//!   optional components (see `components.rs`), installed with
//!   `ffdsl-mcp install <component>` and turned on with `FFDSL_ENABLE_*`.
//!
//! What the tools may touch is controlled by environment variables; see
//! `policy.rs` and the README. stdout carries the MCP protocol, so all
//! logging goes to stderr.

mod components;
mod dialog;
mod filters;
mod hw;
mod jobs;
mod policy;
mod server;
mod settings;
mod tools;
mod totp;

use rmcp::transport::stdio;
use rmcp::ServiceExt;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // `ffdsl-mcp install …`, `components`, `help`: command-line use, not
    // the MCP server.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(code) = components::cli(&args) {
        std::process::exit(code);
    }

    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .init();

    let policy = match policy::Policy::from_env() {
        Ok(p) => p,
        Err(message) => {
            // Refuse to start with a half-understood configuration.
            eprintln!("ffdsl-mcp: invalid configuration: {message}");
            std::process::exit(2);
        }
    };
    let journal = match jobs::JournalSettings::from_env() {
        Ok(s) => jobs::Journal::new(s),
        Err(message) => {
            eprintln!("ffdsl-mcp: invalid configuration: {message}");
            std::process::exit(2);
        }
    };
    tracing::info!(
        "starting ffdsl-mcp {} on stdio; {}; {}",
        env!("CARGO_PKG_VERSION"),
        policy.describe(),
        journal.settings.describe()
    );
    for w in &policy.warnings {
        tracing::warn!("{w}");
    }
    if policy.allowed_dirs.is_empty() {
        tracing::warn!(
            "FFDSL_ALLOWED_DIRS is not set, so any absolute path with a media extension can be read or written. \
             Set it to the folders you work in."
        );
    }

    // Test the GPU types in the background, so the first GPU request or
    // filter listing doesn't wait for it, and log what works.
    if policy.allow_filter_complex && policy.hw != hw::HwSetting::Off {
        let setting = policy.hw.clone();
        std::thread::spawn(move || {
            let statuses = hw::detect(&setting);
            let ok: Vec<&str> = statuses
                .iter()
                .filter(|s| s.available)
                .map(|s| s.family.name())
                .collect();
            tracing::info!(
                "GPU filters usable for: {}",
                if ok.is_empty() {
                    "none".to_string()
                } else {
                    ok.join(", ")
                }
            );
            for s in statuses.iter().filter(|s| !s.available) {
                tracing::debug!("GPU type {} unavailable: {}", s.family.name(), s.detail);
            }
        });
    }

    let service = server::FfdslServer::new(policy, journal).serve(stdio()).await?;
    service.waiting().await?;
    Ok(())
}

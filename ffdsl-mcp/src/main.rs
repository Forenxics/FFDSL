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
//!
//! What the tools may touch is controlled by environment variables; see
//! `policy.rs` and the README. stdout carries the MCP protocol, so all
//! logging goes to stderr.

mod policy;
mod server;
mod tools;

use rmcp::transport::stdio;
use rmcp::ServiceExt;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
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
    tracing::info!("starting ffdsl-mcp {} on stdio; {}", env!("CARGO_PKG_VERSION"), policy.describe());
    if policy.allowed_dirs.is_empty() {
        tracing::warn!(
            "FFDSL_ALLOWED_DIRS is not set, so any absolute path with a media extension can be read or written. \
             Set it to the folders you work in."
        );
    }

    let service = server::FfdslServer::new(policy).serve(stdio()).await?;
    service.waiting().await?;
    Ok(())
}

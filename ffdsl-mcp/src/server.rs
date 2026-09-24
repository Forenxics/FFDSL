//! The MCP server: registers `ffmpeg_probe`, `ffmpeg_build_command` and
//! `ffmpeg_run`.
//!
//! Every failure is returned as a tool result with `isError: true`, not as
//! a protocol error. The MCP spec reserves protocol errors for malformed
//! requests; tool failures, including invalid arguments, belong in the
//! result so the model can read them and correct itself (audit M3).
//!
//! Tool annotations tell the client which tools are read-only and which is
//! destructive, so it can ask the user before `ffmpeg_run` (audit M6).

use std::sync::Arc;

use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock, ServerCapabilities, ServerConfig};
use rmcp::{tool, tool_handler, tool_router, ErrorData as McpError, ServerHandler};
use serde::Serialize;

use ffdsl::{ProbeOptions, RunOptions};

use crate::policy::{InputSource, Policy};
use crate::tools::{build_pipeline, describe, PipelineRequest, ProbeRequest};

/// Pretty JSON as a successful tool result.
fn json_result<T: Serialize>(value: &T) -> CallToolResult {
    match serde_json::to_string_pretty(value) {
        Ok(json) => CallToolResult::success(vec![ContentBlock::text(json)]),
        Err(e) => tool_error(format!("could not serialize result: {e}")),
    }
}

/// A failed tool call the model can read (`isError: true`).
fn tool_error(message: impl Into<String>) -> CallToolResult {
    let mut result = CallToolResult::success(vec![ContentBlock::text(message.into())]);
    result.is_error = Some(true);
    result
}

#[derive(Clone)]
pub struct FfdslServer {
    // Read by the `#[tool_handler]`-generated `ServerHandler::call_tool`
    // dispatch, which dead-code analysis doesn't see through.
    #[allow(dead_code)]
    tool_router: ToolRouter<Self>,
    policy: Arc<Policy>,
}

#[tool_router]
impl FfdslServer {
    pub fn new(policy: Policy) -> Self {
        Self {
            tool_router: Self::tool_router(),
            policy: Arc::new(policy),
        }
    }

    #[tool(
        description = "Inspect a media file with ffprobe: container, duration, size, bitrate, and per-stream codec, resolution, frame rate, pixel format, sample rate and channels. Use this before choosing encoding options. `path` must be absolute.",
        annotations(read_only_hint = true, destructive_hint = false, idempotent_hint = true, open_world_hint = false)
    )]
    async fn ffmpeg_probe(&self, Parameters(req): Parameters<ProbeRequest>) -> Result<CallToolResult, McpError> {
        let target = match self.policy.check_input(&req.path) {
            Ok(InputSource::Local(path)) => path,
            Ok(InputSource::Url(url)) => url.into(),
            Err(message) => return Ok(tool_error(message)),
        };
        let options = ProbeOptions {
            timeout: self.policy.probe_timeout,
        };
        Ok(match ffdsl::probe_with(target, options).await {
            Ok(info) => json_result(&info),
            Err(e) => tool_error(e.to_string()),
        })
    }

    #[tool(
        description = "Build an ffmpeg command from a structured description and return it WITHOUT running it: the display string, the exact argv, and warnings (e.g. the output already exists). Always call this first and show the command to the user; then call ffmpeg_run with the same arguments to execute.",
        annotations(read_only_hint = true, destructive_hint = false, idempotent_hint = true, open_world_hint = false)
    )]
    async fn ffmpeg_build_command(
        &self,
        Parameters(req): Parameters<PipelineRequest>,
    ) -> Result<CallToolResult, McpError> {
        Ok(match build_pipeline(&req, &self.policy) {
            Ok(pipeline) => json_result(&describe(&pipeline)),
            Err(message) => tool_error(message),
        })
    }

    #[tool(
        description = "Build and EXECUTE an ffmpeg pipeline, writing the output file, and wait for it to finish. Takes the same arguments as ffmpeg_build_command; preview with that first. Fails without changing anything if the output exists and overwrite is false. Returns the exit code, final progress, elapsed time and exact argv.",
        annotations(read_only_hint = false, destructive_hint = true, idempotent_hint = false, open_world_hint = false)
    )]
    async fn ffmpeg_run(&self, Parameters(req): Parameters<PipelineRequest>) -> Result<CallToolResult, McpError> {
        let pipeline = match build_pipeline(&req, &self.policy) {
            Ok(p) => p,
            Err(message) => return Ok(tool_error(message)),
        };
        let options = RunOptions {
            timeout: self.policy.run_timeout,
        };
        // If the client cancels this request, the future is dropped and
        // ffdsl kills the ffmpeg process.
        Ok(match pipeline.run_with(options, |_| {}).await {
            Ok(report) => json_result(&report),
            Err(e) => tool_error(e.to_string()),
        })
    }
}

#[tool_handler]
impl ServerHandler for FfdslServer {
    fn get_info(&self) -> ServerConfig {
        let mut config = ServerConfig::new(ServerCapabilities::builder().enable_tools().build());
        config.instructions = Some(format!(
            "Builds and runs ffmpeg pipelines on this computer. Workflow: ffmpeg_probe the input, \
             ffmpeg_build_command to preview (nothing runs), then ffmpeg_run to execute. \
             Use absolute paths. Server policy: {}.",
            self.policy.describe()
        ));
        config
    }
}

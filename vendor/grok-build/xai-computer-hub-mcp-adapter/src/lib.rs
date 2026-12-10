//! Unified MCP adapter for the xAI Computer Hub.
//!
//! This crate bridges MCP (Model Context Protocol) servers into the
//! computer hub's tool routing infrastructure. An [`McpBridge`] connects
//! to an MCP server via an [`McpTransport`], discovers the server's
//! tools, and produces [`ToolDyn`](xai_tool_runtime::ToolDyn) handlers
//! that can be registered into `ToolRegistry` / `xai-tool-runtime`.
//!
//! # Architecture
//!
//! ```text
//! MCP Server  <──McpTransport──>  McpBridge  ──handlers──>  ToolServerBuilder
//!   (stdio/SSE)                 (discover+forward)           (register with hub)
//! ```
//!
//! The [`McpTransport`] trait abstracts the wire protocol so the bridge
//! is testable with in-memory mocks. Concrete transport implementations
//! (stdio, HTTP+SSE) are provided by downstream crates.
//!
//! # Usage
//!
//! Call `McpBridge::connect(transport, &config)` and register `handle.bridge.handlers()`
//! into your runtime or dispatch through [`ToolDyn`](xai_tool_runtime::ToolDyn).

#![forbid(unsafe_code)]

pub mod bridge;
pub(crate) mod metrics;
pub mod transport;
pub mod types;

pub use bridge::{McpBridge, McpBridgeConfig, McpBridgeHandle, McpToolHandler, translate_mcp_result};
pub use transport::McpTransport;
pub use types::{McpCallResult, McpContent, McpError, McpServerInfo, McpToolDefinition};

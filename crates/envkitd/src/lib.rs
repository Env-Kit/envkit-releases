//! The daemon's wire protocol and a client for it.
//!
//! JSON-RPC 2.0, one JSON object per line, over a unix socket in `<data>/run`
//! (mode 0600, so only the owning user can drive the engine). Methods are the op
//! names from `envkit_core::api::ops::OPS`, plus `subscribe`, after which the server
//! pushes `{"method":"event","params":<Event>}` notifications on that connection.

pub mod cli;
pub mod client;
pub mod error_layer;
pub mod instance;
pub mod server;

/// This build's identity (build.rs: the git commit, or ENVKIT_BUILD_ID from the packaging
/// script), None when the build had neither. The daemon reports it in the `version` op; the
/// window compares it with a running daemon's to replace one of another build of the same version.
pub const BUILD_ID: Option<&str> = option_env!("ENVKIT_BUILD_ID");

pub const SUBSCRIBE: &str = "subscribe";
pub const EVENT: &str = "event";
/// `envkit-mcp` names its AI client on its daemon connection (`{ clientInfo }`): the connection
/// becomes that client's MCP session (EnvKit → AI → Connected agents).
pub const MCP_AGENT_HELLO: &str = "mcp.agentHello";

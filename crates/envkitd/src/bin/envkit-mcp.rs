//! MCP server (stdio) for AI assistants. The tools are the curated set the loopback endpoint
//! serves (`envkit_core::api::mcp_setup::published`: mcp_tools.rs plus a short list of registry ops),
//! never the whole op registry; the list, the schemas and the argument checks are the endpoint's
//! own, so the two can't drift. Calls go to the running daemon over its socket.
//! Reads one JSON-RPC message per line on stdin, answers on stdout.

use envkit_core::api::mcp_setup::{initialize_result, prepare_call, reply, rpc_error, tool_error, tool_output, tools};
use envkit_core::DataDir;
use envkitd::client::Client;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

struct Server {
    socket: std::path::PathBuf,
    client: Option<Client>,
    /// The AI client's `initialize.params.clientInfo`, told to the daemon on every (re)connect
    /// (null before `initialize`) so the window lists it under AI → Connect → Connected agents.
    client_info: Option<Value>,
}

impl Server {
    async fn client(&mut self) -> Result<&Client, String> {
        if self.client.is_none() {
            let c = Client::connect(&self.socket, None)
                .await
                .map_err(|e| format!("EnvKit isn't running ({}: {e}). Open EnvKit or run `envkitd`, then try again.", self.socket.display()))?;
            // The first line of every connection, also when no `initialize` came yet: the daemon
            // must know this is an assistant before any call (AI access off refuses it). In order
            // before the call; no reply needed.
            c.notify(envkitd::MCP_AGENT_HELLO, json!({ "clientInfo": self.client_info }));
            self.client = Some(c);
        }
        self.client.as_ref().ok_or_else(|| "EnvKit isn't connected".to_string())
    }

    async fn call_tool(&mut self, params: &Value) -> Value {
        // Unknown tools and bad arguments never reach the daemon.
        let (op, args) = match prepare_call(params) {
            Ok(c) => c,
            Err(e) => return tool_error(e),
        };
        let client = match self.client().await {
            Ok(c) => c,
            Err(e) => return tool_error(e),
        };
        match client.call(op.name, args).await {
            Ok(v) => tool_output(op, v),
            Err(e) => {
                // A dropped connection is retried once on the next call.
                if e.code == "DISCONNECTED" {
                    self.client = None;
                }
                tool_error(e.message)
            }
        }
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    // Windows: no system error dialogs for this process or any child it starts.
    envkit_core::services::php_runs::quiet_error_dialogs();
    let mut server = Server { socket: DataDir::from_env().socket(), client: None, client_info: None };
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut out = tokio::io::stdout();
    while let Ok(Some(line)) = lines.next_line().await {
        if line.trim().is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(&line) {
            Ok(m) => m,
            Err(e) => {
                let r = rpc_error(&Value::Null, -32700, &format!("parse error: {e}"));
                let _ = out.write_all(format!("{r}\n").as_bytes()).await;
                continue;
            }
        };
        let Some(id) = msg.get("id").cloned() else { continue }; // notifications need no answer
        let method = msg["method"].as_str().unwrap_or_default();
        let resp = match method {
            "initialize" => {
                server.client_info = Some(msg["params"].get("clientInfo").cloned().unwrap_or(Value::Null));
                // Connect now (when EnvKit runs) so the agent shows as connected before its
                // first tool call; a daemon that isn't up is retried on the first call.
                match &server.client {
                    Some(c) => {
                        c.notify(envkitd::MCP_AGENT_HELLO, json!({ "clientInfo": server.client_info }));
                    }
                    None => {
                        let _ = server.client().await;
                    }
                }
                reply(&id, initialize_result(&msg))
            }
            "ping" => reply(&id, json!({})),
            "tools/list" => reply(&id, json!({ "tools": tools() })),
            "tools/call" => {
                let r = server.call_tool(&msg["params"]).await;
                reply(&id, r)
            }
            other => rpc_error(&id, -32601, &format!("method not found: {other}")),
        };
        if out.write_all(format!("{resp}\n").as_bytes()).await.is_err() || out.flush().await.is_err() {
            break;
        }
    }
}

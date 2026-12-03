use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::cli_client::find_binary;

/// Stdio JSON-RPC 2.0 client for driving `tarkik-mcp`.
pub struct TarkikMcpClient {
    child: Child,
    stdin: ChildStdin,
    reader: BufReader<ChildStdout>,
    next_id: AtomicU64,
}

impl TarkikMcpClient {
    /// Spawns `tarkik-mcp` targeting the specified repository path.
    pub fn start(repo_path: &Path) -> Result<Self, String> {
        Self::start_with_args(repo_path, &[])
    }

    /// Spawns `tarkik-mcp` targeting the specified repository path with additional CLI flags.
    pub fn start_with_args(repo_path: &Path, extra_args: &[&str]) -> Result<Self, String> {
        let bin_path = find_binary("tarkik-mcp");
        let mut cmd = Command::new(&bin_path);
        cmd.arg(repo_path);
        for arg in extra_args {
            cmd.arg(arg);
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Failed to spawn {:?}: {e}", bin_path))?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "Failed to capture stdin for tarkik-mcp".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "Failed to capture stdout for tarkik-mcp".to_string())?;
        let reader = BufReader::new(stdout);

        Ok(Self {
            child,
            stdin,
            reader,
            next_id: AtomicU64::new(1),
        })
    }

    /// Sends a raw line (without trailing newline) to stdin and flushes immediately.
    pub fn send_raw_line(&mut self, line: &str) -> Result<(), String> {
        writeln!(self.stdin, "{line}")
            .map_err(|e| format!("Failed to write line to stdin: {e}"))?;
        self.stdin
            .flush()
            .map_err(|e| format!("Failed to flush stdin: {e}"))?;
        Ok(())
    }

    /// Reads a raw line from stdout.
    pub fn read_raw_line(&mut self) -> Result<String, String> {
        let mut line = String::new();
        let bytes_read = self
            .reader
            .read_line(&mut line)
            .map_err(|e| format!("Failed to read line from stdout: {e}"))?;
        if bytes_read == 0 {
            return Err("Unexpected EOF from tarkik-mcp stdout".to_string());
        }
        Ok(line.trim_end_matches(['\r', '\n']).to_string())
    }

    /// Sends a JSON-RPC 2.0 request and returns the parsed JSON response object.
    pub fn send_request(
        &mut self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let req_id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let req = serde_json::json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "method": method,
            "params": params
        });

        let line = serde_json::to_string(&req).map_err(|e| e.to_string())?;
        self.send_raw_line(&line)?;

        let resp_line = self.read_raw_line()?;
        let resp_val: serde_json::Value = serde_json::from_str(&resp_line)
            .map_err(|e| format!("Invalid JSON response {:?}: {e}", resp_line))?;

        Ok(resp_val)
    }

    /// Sends a JSON-RPC 2.0 notification (no `id` field) and does NOT read a response.
    pub fn send_notification(
        &mut self,
        method: &str,
        params: Option<serde_json::Value>,
    ) -> Result<(), String> {
        let mut req = serde_json::json!({
            "jsonrpc": "2.0",
            "method": method
        });
        if let Some(p) = params {
            req["params"] = p;
        }

        let line = serde_json::to_string(&req).map_err(|e| e.to_string())?;
        self.send_raw_line(&line)?;
        Ok(())
    }

    /// Performs the standard MCP initialize handshake.
    pub fn initialize(&mut self) -> Result<serde_json::Value, String> {
        self.send_request(
            "initialize",
            serde_json::json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {
                    "name": "tarkik-e2e-test",
                    "version": "0.1.0"
                }
            }),
        )
    }

    /// Sends the `notifications/initialized` notification.
    pub fn notifications_initialized(&mut self) -> Result<(), String> {
        self.send_notification("notifications/initialized", None)
    }

    /// Sends a `ping` health check request.
    pub fn ping(&mut self) -> Result<serde_json::Value, String> {
        self.send_request("ping", serde_json::json!({}))
    }

    /// Calls `tools/list` to retrieve the registered tool catalog.
    pub fn tools_list(&mut self) -> Result<serde_json::Value, String> {
        self.send_request("tools/list", serde_json::json!({}))
    }

    /// Calls `tools/call` to invoke a tool by name with arguments.
    pub fn tools_call(
        &mut self,
        tool_name: &str,
        arguments: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        self.send_request(
            "tools/call",
            serde_json::json!({
                "name": tool_name,
                "arguments": arguments
            }),
        )
    }

    /// Closes child stdin to signal EOF and waits for the process to exit.
    pub fn close_stdin_and_wait(mut self) -> Result<ExitStatus, String> {
        drop(self.stdin);
        self.child
            .wait()
            .map_err(|e| format!("Failed to wait on child process: {e}"))
    }

    /// Kills the child process immediately.
    pub fn kill(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

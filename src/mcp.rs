use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{io::{AsyncBufReadExt, AsyncWriteExt, BufReader}, process::{Child, ChildStdin, ChildStdout, Command}, time::timeout};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Server {
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub allowed_tools: Vec<String>,
}
struct Client { _child: Child, input: ChildStdin, output: BufReader<ChildStdout>, id: u64 }
impl Client {
    async fn send(&mut self, message: Value) -> Result<()> {
        let mut data = serde_json::to_vec(&message)?;
        data.push(b'\n');
        self.input.write_all(&data).await?;
        self.input.flush().await?;
        Ok(())
    }
    async fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        self.id += 1;
        let id = self.id;
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})).await?;
        loop {
            let mut line = String::new();
            if self.output.read_line(&mut line).await? == 0 { bail!("MCP server closed stdout"); }
            let value: Value = serde_json::from_str(&line).context("Invalid MCP JSON-RPC message")?;
            if value.get("method").is_some() && value.get("id").is_some() {
                self.send(json!({"jsonrpc":"2.0","id":value["id"],"error":{"code":-32601,"message":"Client method unavailable"}})).await?;
                continue;
            }
            if value["id"].as_u64() != Some(id) { continue; }
            if let Some(error) = value.get("error") { bail!("MCP error: {error}"); }
            return value.get("result").cloned().context("MCP response missing result");
        }
    }
}
pub async fn operation(server: &Server, cwd: &Path, call: Option<(&str, Value)>, seconds: u64) -> Result<Value> {
    if let Some((name, _)) = &call {
        if !server.allowed_tools.iter().any(|tool| tool == name) { bail!("Tool not in configured allowlist"); }
    }
    timeout(Duration::from_secs(seconds), async {
        let mut child = Command::new(&server.program).args(&server.args).current_dir(cwd)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).kill_on_drop(true).spawn()?;
        let input = child.stdin.take().context("Missing MCP stdin")?;
        let output = BufReader::new(child.stdout.take().context("Missing MCP stdout")?);
        let mut client = Client { _child: child, input, output, id: 0 };
        let init = client.request("initialize", json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"Hive-Mind","version":"0.1.0"}})).await?;
        if init["protocolVersion"] != "2025-06-18" && init["protocolVersion"] != "2025-03-26" && init["protocolVersion"] != "2024-11-05" {
            bail!("Unsupported MCP protocol version");
        }
        client.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"})).await?;
        match call {
            Some((name, args)) => client.request("tools/call", json!({"name":name,"arguments":args})).await,
            None => {
                let mut tools = Vec::new();
                let mut cursor = None::<String>;
                for _ in 0..100 {
                    let params = match &cursor { Some(c) => json!({"cursor":c}), None => json!({}) };
                    let page = client.request("tools/list", params).await?;
                    tools.extend(page["tools"].as_array().context("MCP missing tools")?.iter().cloned());
                    cursor = page["nextCursor"].as_str().map(str::to_owned);
                    if cursor.is_none() { return Ok(json!({"tools":tools})); }
                }
                bail!("MCP tool pagination limit reached");
            }
        }
    }).await.context("MCP operation timed out")?
}

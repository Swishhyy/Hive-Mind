use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::BTreeMap, path::Path, process::Stdio, time::Duration};
use tokio::{io::{AsyncBufReadExt, AsyncWriteExt, BufReader}, process::{Child, ChildStdin, ChildStdout, Command}, time::timeout};

/// Stands in a ready-made entry for something only the user knows.
pub const UNFILLED: &str = "PUT-THE-FOLDER-HERE";

/// An MCP server: a program to start (`program`), or one already listening (`url`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Server {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// Tools that may be called by hand from the app.
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    /// The older streaming style some editors still offer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sse: bool,
}

impl Server {
    pub fn check(&self) -> Result<()> {
        if self.args.iter().any(|arg| arg == UNFILLED) {
            bail!("Replace {UNFILLED} with the folder you downloaded");
        }
        match (&self.url, self.program.trim().is_empty()) {
            (Some(url), true) if url.starts_with("http://") || url.starts_with("https://") => Ok(()),
            (None, false) => Ok(()),
            (Some(_), true) => bail!("The address must start with http:// or https://"),
            _ => bail!("Give either a command to run or an address, not both or neither"),
        }
    }

    /// The same server with `%NAME%` replaced by this computer's variables.
    pub fn expanded(&self) -> Self {
        let mut server = self.clone();
        server.program = expand(&server.program);
        server.args = server.args.iter().map(|arg| expand(arg)).collect();
        server.url = server.url.as_deref().map(expand);
        for value in server.env.values_mut().chain(server.headers.values_mut()) { *value = expand(value); }
        server
    }
}

fn expand(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('%') {
        out.push_str(before);
        match after.split_once('%') {
            Some((name, tail)) if !name.is_empty() && std::env::var(name).is_ok() => {
                out.push_str(&std::env::var(name).unwrap_or_default());
                rest = tail;
            }
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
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
    let server = &server.expanded();
    if server.url.is_some() {
        return timeout(Duration::from_secs(seconds), over_http(server, call)).await.context("MCP operation timed out")?;
    }
    timeout(Duration::from_secs(seconds), async {
        let mut command = Command::new(&server.program);
        command.args(&server.args).envs(&server.env).current_dir(cwd)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).kill_on_drop(true);
        // The desktop's local server has no console; keep the editor's bridge from opening one.
        #[cfg(windows)]
        command.creation_flags(0x0800_0000);
        let mut child = command.spawn()
            .with_context(|| format!("Could not start {}. Is it installed?", server.program))?;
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

/// Whether a server can be talked to right now, with why: "connected", "disconnected" (nothing
/// answers, usually because the editor is closed), "error" (it or its settings are wrong) or
/// "unknown" (a kind this app cannot check, though the AIs can use it).
pub async fn status(server: &Server, cwd: &Path, seconds: u64) -> (&'static str, String) {
    if let Err(error) = server.check() { return ("error", error.to_string()); }
    if server.sse { return ("unknown", "This kind of address cannot be checked here. The AIs can still use it".into()); }
    match operation(server, cwd, None, seconds).await {
        Ok(found) => ("connected", format!("{} tools", found["tools"].as_array().map_or(0, Vec::len))),
        Err(error) => {
            let gone = error.chain().any(|cause| {
                cause.downcast_ref::<reqwest::Error>().is_some_and(|e| e.is_connect() || e.is_timeout())
                    || cause.downcast_ref::<tokio::time::error::Elapsed>().is_some()
                    // It quit before it could be spoken to.
                    || cause.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == std::io::ErrorKind::BrokenPipe)
                    || cause.to_string() == "MCP server closed stdout"
            });
            (if gone { "disconnected" } else { "error" }, format!("{error:#}"))
        }
    }
}

/// One message to a listening server, and its answer to it. The answer may arrive as plain
/// JSON or as an event stream, which is read only until the answer is seen.
async fn post(client: &reqwest::Client, server: &Server, session: &mut Option<String>, message: Value) -> Result<Value> {
    let url = server.url.as_deref().context("No address")?;
    let mut request = client.post(url).header("accept", "application/json, text/event-stream").json(&message);
    for (name, value) in &server.headers { request = request.header(name, value); }
    if let Some(session) = session { request = request.header("mcp-session-id", session.as_str()); }
    let mut reply = request.send().await.with_context(|| format!("Nothing answered at {url}. Is the editor open?"))?;
    if !reply.status().is_success() { bail!("{url} answered {}", reply.status()); }
    if let Some(id) = reply.headers().get("mcp-session-id").and_then(|value| value.to_str().ok()) {
        *session = Some(id.to_owned());
    }
    let Some(id) = message["id"].as_u64() else { return Ok(Value::Null) };
    let streamed = reply.headers().get("content-type").and_then(|v| v.to_str().ok()).is_some_and(|v| v.contains("event-stream"));
    let mut body = Vec::new();
    while let Some(chunk) = reply.chunk().await? {
        body.extend_from_slice(&chunk);
        if body.len() > 4_000_000 { bail!("MCP answer is too large"); }
        if streamed && answer(&String::from_utf8_lossy(&body), id).is_some() { break; }
    }
    let text = String::from_utf8_lossy(&body);
    let value = if streamed { answer(&text, id) } else { serde_json::from_str(&text).ok() }.context("Invalid MCP answer")?;
    if let Some(error) = value.get("error") { bail!("MCP error: {error}"); }
    value.get("result").cloned().context("MCP response missing result")
}

fn answer(events: &str, id: u64) -> Option<Value> {
    events.lines().filter_map(|line| line.strip_prefix("data:"))
        .filter_map(|data| serde_json::from_str::<Value>(data.trim()).ok())
        .find(|value| value["id"].as_u64() == Some(id))
}

async fn over_http(server: &Server, call: Option<(&str, Value)>) -> Result<Value> {
    if server.sse { bail!("This kind of address cannot be checked here. The AIs can still use it"); }
    let client = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build()?;
    let mut session = None;
    post(&client, server, &mut session, json!({"jsonrpc":"2.0","id":1,"method":"initialize",
        "params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"Hive-Mind","version":"0.1.0"}}})).await?;
    post(&client, server, &mut session, json!({"jsonrpc":"2.0","method":"notifications/initialized"})).await?;
    if let Some((name, arguments)) = call {
        return post(&client, server, &mut session,
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":name,"arguments":arguments}})).await;
    }
    let mut tools = Vec::new();
    let mut cursor = None::<String>;
    for page in 0..100u64 {
        let params = match &cursor { Some(c) => json!({"cursor":c}), None => json!({}) };
        let result = post(&client, server, &mut session, json!({"jsonrpc":"2.0","id":2 + page,"method":"tools/list","params":params})).await?;
        tools.extend(result["tools"].as_array().context("MCP missing tools")?.iter().cloned());
        cursor = result["nextCursor"].as_str().map(str::to_owned);
        if cursor.is_none() { return Ok(json!({"tools":tools})); }
    }
    bail!("MCP tool pagination limit reached")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variables_are_filled_in_everywhere() {
        let name = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        let server: Server = serde_json::from_value(serde_json::json!({
            "url": "https://example.invalid/mcp", "headers": { "X-Home": format!("%{name}%") } })).unwrap();
        assert_eq!(server.expanded().headers["X-Home"], std::env::var(name).unwrap());
    }

    #[tokio::test]
    async fn a_listening_server_can_be_checked() {
        use axum::{http::{header, HeaderMap, StatusCode}, response::IntoResponse, routing::post, Json, Router};
        let app = Router::new().route("/mcp", post(|headers: HeaderMap, Json(body): Json<Value>| async move {
            match body["method"].as_str() {
                Some("initialize") => ([("mcp-session-id", "s1")], Json(json!({"id": body["id"], "result": {}}))).into_response(),
                // Everything after the greeting must carry the session.
                _ if headers.get("mcp-session-id").is_none() => StatusCode::BAD_REQUEST.into_response(),
                Some("tools/list") => ([(header::CONTENT_TYPE, "text/event-stream")],
                    format!("event: message\ndata: {}\n\n", json!({"id": body["id"], "result": {"tools": [{"name": "open"}]}}))).into_response(),
                _ => StatusCode::ACCEPTED.into_response(),
            }
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let server = Server { url: Some(url), ..Server::default() };
        let found = operation(&server, Path::new("."), None, 20).await.unwrap();
        assert_eq!(found["tools"][0]["name"], "open");
        task.abort();
    }

    #[tokio::test]
    async fn a_closed_editor_is_disconnected_and_a_bad_entry_is_an_error() {
        // A port nothing listens on.
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let closed = Server { url: Some(format!("http://127.0.0.1:{port}/mcp")), ..Server::default() };
        assert_eq!(status(&closed, Path::new("."), 10).await.0, "disconnected");
        let older = Server { url: closed.url.clone(), sse: true, ..Server::default() };
        assert_eq!(status(&older, Path::new("."), 10).await.0, "unknown");
        let missing = Server { program: "no-such-program-here".into(), ..Server::default() };
        let (state, why) = status(&missing, Path::new("."), 10).await;
        assert!(state == "error" && why.contains("Is it installed?"), "{why}");
        let silent = Server { program: if cfg!(windows) { "cmd.exe" } else { "true" }.into(),
            args: if cfg!(windows) { vec!["/c".into(), "exit".into()] } else { Vec::new() }, ..Server::default() };
        assert_eq!(status(&silent, Path::new("."), 10).await.0, "disconnected");
    }

    #[test]
    fn only_known_variables_are_replaced() {
        let path = std::env::var("PATH").unwrap();
        assert_eq!(expand("%PATH%"), path);
        assert_eq!(expand("100% sure %NOT_A_SET_NAME% ok"), "100% sure %NOT_A_SET_NAME% ok");
    }
}

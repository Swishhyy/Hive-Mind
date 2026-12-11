use crate::{cli, model::Provider};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{io::AsyncWriteExt, time::timeout};

pub async fn invoke(provider: &Provider, prompt: &str, cwd: &Path, seconds: u64) -> Result<String> {
    timeout(Duration::from_secs(seconds), async {
        match provider {
            Provider::Ollama { endpoint, model } => {
                let reply = reqwest::Client::new()
                    .post(format!("{}/api/chat", endpoint.trim_end_matches('/')))
                    .json(&json!({"model":model,"stream":false,"messages":[{"role":"user","content":prompt}]}))
                    .send().await.with_context(|| format!("Cannot reach Ollama at {endpoint}. Start Ollama on the Hive-Mind server, or change the endpoint in AI Providers"))?;
                if reply.status() == reqwest::StatusCode::NOT_FOUND {
                    let detail = reply.json::<Value>().await.ok()
                        .and_then(|body| body["error"].as_str().map(str::to_owned));
                    match detail {
                        Some(detail) if detail.contains("model") && detail.contains("not found") => bail!("Ollama says: {detail}. On the Hive-Mind server run `ollama pull {model}`, or choose an installed model in Settings > AI Providers."),
                        detail => bail!("{endpoint} answered 404 Not Found{}. Check the Ollama endpoint in Settings > AI Providers.",
                            detail.map(|text| format!(" ({text})")).unwrap_or_default()),
                    }
                }
                let response: Value = reply.error_for_status()?.json().await?;
                response["message"]["content"].as_str().map(str::to_owned)
                    .context("Missing Ollama message content")
            }
            Provider::OpenAiCompatible { endpoint, model, api_key_env } => {
                let client = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build()?;
                let url = format!("{}/chat/completions", endpoint.trim_end_matches('/'));
                let parsed = reqwest::Url::parse(&url)?;
                if !parsed.username().is_empty() || parsed.password().is_some() { bail!("Do not embed credentials in endpoint URLs"); }
                let mut request = client.post(parsed.clone()).json(&json!({
                    "model":model,"stream":false,"messages":[{"role":"user","content":prompt}]
                }));
                if let Some(name) = api_key_env {
                    if parsed.scheme() != "https" && !matches!(parsed.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")) {
                        bail!("API credentials require HTTPS or loopback");
                    }
                    let key = std::env::var(name).context("Configured API credential is missing")?;
                    request = request.bearer_auth(key);
                }
                let response: Value = request.send().await?.error_for_status()?.json().await?;
                response["choices"][0]["message"]["content"].as_str().map(str::to_owned)
                    .context("Missing compatible API message content")
            }
            Provider::McpTool { server, tool } => {
                let result = crate::mcp::operation(server, cwd, Some((tool, json!({"prompt": prompt}))), seconds).await?;
                if result["isError"].as_bool() == Some(true) { bail!("MCP provider tool reported an error"); }
                let reply = result["content"].as_array().into_iter().flatten()
                    .filter(|item| item["type"] == "text")
                    .filter_map(|item| item["text"].as_str()).collect::<Vec<_>>().join("\n");
                if reply.trim().is_empty() { bail!("MCP provider tool returned no text"); }
                Ok(reply)
            }
            Provider::Command { program, args } => command(program, args, prompt, cwd).await,
        }
    }).await.context("Agent timed out")?
}

/// Runs an explicit user-owned adapter. Never invoke a shell or extract tokens.
async fn command(program: &str, args: &[String], prompt: &str, cwd: &Path) -> Result<String> {
    let connector = cli::Connector::identify(program, args);
    let executable = cli::resolve(program, args, cwd)?;
    let uses_arg = args.iter().any(|arg| arg == "{prompt}");
    let args = args.iter().map(|arg| if arg == "{prompt}" { prompt } else { arg.as_str() });
    if uses_arg && cfg!(windows) && prompt.encode_utf16().count() > 24000 {
        bail!("Prompt too long for Windows command argument; use a stdin adapter or reduce context");
    }
    let mut child = executable.command().args(args).current_dir(cwd)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .kill_on_drop(true).spawn()
        .map_err(|error| cli::spawn_error(connector, program, &executable, error))?;
    let input = child.stdin.take().context("Missing child stdin")?;
    let feed = async move {
        let mut input = input;
        if uses_arg { Ok(()) } else { input.write_all(prompt.as_bytes()).await }
    };
    // A CLI that exits early closes stdin; its exit status and output explain why.
    let (written, output) = tokio::join!(feed, child.wait_with_output());
    let output = output?;
    if !output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        if let Some(connector) = connector {
            if cli::signed_out(connector, &executable, cwd, &format!("{stdout}\n{stderr}")).await {
                return Err(cli::signed_out_error(connector, &executable).into());
            }
        }
        let name = connector.map(cli::Connector::name).unwrap_or("Adapter");
        let detail = if stderr.trim().is_empty() { stdout } else { stderr };
        bail!("{name} exited with {}: {}", output.status, last_chars(detail.trim(), 2000));
    }
    written?;
    Ok(String::from_utf8(output.stdout)?)
}

/// CLIs print banners and progress first, so the reason for a failure is at the end.
fn last_chars(text: &str, max: usize) -> String {
    text.chars().skip(text.chars().count().saturating_sub(max)).collect()
}

pub async fn models(provider:&Provider)->Result<Vec<String>>{
    let (url,key)=match provider {
        Provider::Ollama{endpoint,..}=>(format!("{}/api/tags",endpoint.trim_end_matches('/')),None),
        Provider::OpenAiCompatible{endpoint,api_key_env,..}=>(format!("{}/models",endpoint.trim_end_matches('/')),api_key_env.as_deref()),
        Provider::Command{..}|Provider::McpTool{..}=>bail!("Model listing unsupported for command providers"),
    };
    let parsed=reqwest::Url::parse(&url)?;
    if !parsed.username().is_empty()||parsed.password().is_some(){bail!("Do not include credentials in URLs");}
    let client=reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(15)).build()?;
    let mut request=client.get(parsed.clone());
    if let Some(name)=key{
        if parsed.scheme()!="https"&&!matches!(parsed.host_str(),Some("localhost"|"127.0.0.1"|"[::1]")){bail!("API credentials require HTTPS or loopback");}
        request=request.bearer_auth(std::env::var(name).context("API key environment variable missing")?);
    }
    let data:Value=request.send().await?.error_for_status()?.json().await?;
    let (items,key)=if matches!(provider,Provider::Ollama{..}){(&data["models"],"name")}else{(&data["data"],"id")};
    Ok(items.as_array().context("Invalid model list")?.iter().filter_map(|m|m[key].as_str().map(str::to_owned)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn ollama_404_suggests_a_download_only_for_a_missing_model() {
        use axum::{http::StatusCode, routing::post, Json, Router};
        let app = Router::new()
            .route("/api/chat", post(|| async { (StatusCode::NOT_FOUND, Json(json!({"error":"model 'absent' not found"}))) }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let ask = |endpoint: String| async move {
            let provider = Provider::Ollama { endpoint, model: "absent".into() };
            invoke(&provider, "hello", Path::new("."), 30).await.unwrap_err().to_string()
        };
        assert!(ask(address.clone()).await.contains("ollama pull absent"));
        let wrong_path = ask(format!("{address}/wrong")).await;
        assert!(wrong_path.contains("Check the Ollama endpoint") && !wrong_path.contains("pull"), "{wrong_path}");
        server.abort();
    }
}

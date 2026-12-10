use crate::model::Provider;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{io::AsyncWriteExt, process::Command, time::timeout};

pub async fn invoke(provider: &Provider, prompt: &str, cwd: &Path, seconds: u64) -> Result<String> {
    timeout(Duration::from_secs(seconds), async {
        match provider {
            Provider::Ollama { endpoint, model } => {
                let response: Value = reqwest::Client::new()
                    .post(format!("{}/api/chat", endpoint.trim_end_matches('/')))
                    .json(&json!({"model":model,"stream":false,"messages":[{"role":"user","content":prompt}]}))
                    .send().await?.error_for_status()?.json().await?;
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
            Provider::Command { program, args } => {
                // Explicit user-owned adapter only. Never invoke a shell or extract tokens.
                let uses_arg=args.iter().any(|arg|arg=="{prompt}");
                let args=args.iter().map(|arg|if arg=="{prompt}"{prompt}else{arg.as_str()});
                if uses_arg && cfg!(windows) && prompt.encode_utf16().count()>24000 {bail!("Prompt too long for Windows command argument; use a stdin adapter or reduce context");}
                let mut child = Command::new(program).args(args).current_dir(cwd)
                    .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
                    .kill_on_drop(true).spawn()?;
                let mut stdin = child.stdin.take().context("Missing child stdin")?;
                if !uses_arg {stdin.write_all(prompt.as_bytes()).await?;}
                drop(stdin);
                let output = child.wait_with_output().await?;
                if !output.status.success() {
                    bail!("Adapter exited {}: {}", output.status, crate::memory::truncate(&String::from_utf8_lossy(&output.stderr),2000));
                }
                Ok(String::from_utf8(output.stdout)?)
            }
        }
    }).await.context("Agent timed out")?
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

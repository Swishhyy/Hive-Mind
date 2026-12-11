use crate::{cli, model::Provider};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, time::timeout};

pub async fn invoke(provider: &Provider, prompt: &str, cwd: &Path, seconds: u64) -> Result<String> {
    invoke_in(provider, prompt, cwd, seconds, None).await
}

/// Like `invoke`, also saying which model ran, when the tool reports it.
pub async fn invoke_naming_model(provider: &Provider, prompt: &str, cwd: &Path, seconds: u64) -> Result<(String, Option<String>)> {
    run(provider, prompt, cwd, seconds, None).await
}

/// Like `invoke`, with the user's folder and whether it may be changed. Only Codex CLI,
/// Claude Code and Grok Build run there, because only their permissions are known.
pub async fn invoke_in(provider: &Provider, prompt: &str, cwd: &Path, seconds: u64, folder: Option<(&Path, bool)>) -> Result<String> {
    Ok(run(provider, prompt, cwd, seconds, folder).await?.0)
}

async fn run(provider: &Provider, prompt: &str, cwd: &Path, seconds: u64, folder: Option<(&Path, bool)>) -> Result<(String, Option<String>)> {
    timeout(Duration::from_secs(seconds), async {
        if let Provider::Command { program, args, account, model, effort } = provider {
            let connector = cli::Connector::identify(program, args);
            let mut args = match model {
                Some(model) => cli::model_args(connector, args, model)?,
                None => args.clone(),
            };
            args = cli::effort_args(connector, &args, effort.as_deref())?;
            let folder = connector.and_then(|known| folder.map(|(path, edits)| (known, path, edits)));
            if let Some((known, _, edits)) = folder {
                args = cli::access_args(known, &args, edits);
            }
            // Claude Code's streamed form also reports the model and the account's usage.
            let streamed = connector == Some(cli::Connector::Claude);
            if streamed {
                args = ["--output-format", "stream-json", "--verbose"].map(String::from).into_iter()
                    .chain(cli::without_output_format(&args)).collect();
            }
            let folder = folder.map(|(_, path, _)| path);
            let result = command(program, &args, account.as_deref(), prompt, cwd, folder).await;
            if !streamed { return Ok((result?, None)); }
            return claude_result(result, cwd, account.as_deref(), model.as_deref().unwrap_or_default());
        }
        let text: Result<String> = match provider {
            Provider::Ollama { endpoint, model } => ollama(endpoint, model, prompt).await,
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
            Provider::Command { .. } => unreachable!("handled above"),
        };
        Ok((text?, None))
    }).await.context("Agent timed out")?
}

/// Turns Claude Code's stream into its answer, keeping the usage that came with it.
fn claude_result(result: Result<String>, root: &Path, account: Option<&str>, asked: &str) -> Result<(String, Option<String>)> {
    match result {
        Ok(output) => match cli::read_claude_stream(&output, asked) {
            Some(reply) => {
                cli::record_claude_usage(root, account, &reply.windows);
                if reply.failed { bail!("Claude Code: {}", last_chars(&reply.text, 2000)); }
                Ok((reply.text, reply.model))
            }
            None => Ok((output, None)),
        },
        // A failed run, such as a limit being reached, explains itself inside the stream.
        Err(error) => {
            let text = error.to_string();
            match text.find('{').and_then(|at| cli::read_claude_stream(&text[at..], asked)) {
                Some(reply) if error.downcast_ref::<cli::CliError>().is_none() => {
                    cli::record_claude_usage(root, account, &reply.windows);
                    bail!("Claude Code: {}", last_chars(&reply.text, 2000))
                }
                _ => Err(error),
            }
        }
    }
}

/// A local model that thinks before answering can use up its whole allowance doing so and
/// reply with nothing. It is then asked once more with thinking off.
async fn ollama(endpoint: &str, model: &str, prompt: &str) -> Result<String> {
    let mut body = json!({"model":model,"stream":false,"messages":[{"role":"user","content":prompt}]});
    loop {
        let reply = reqwest::Client::new()
            .post(format!("{}/api/chat", endpoint.trim_end_matches('/')))
            .json(&body)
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
        let content = response["message"]["content"].as_str().context("Missing Ollama message content")?;
        let thought = response["message"]["thinking"].as_str().is_some_and(|text| !text.is_empty());
        if content.trim().is_empty() && thought && body["think"].is_null() {
            body["think"] = json!(false);
            continue;
        }
        return Ok(content.to_owned());
    }
}

/// Runs an explicit user-owned adapter. Never invoke a shell or extract tokens.
/// `cwd` is the workspace, used to find the tool; `folder` is where it runs, if not there.
async fn command(program: &str, args: &[String], account: Option<&str>, prompt: &str, cwd: &Path, folder: Option<&Path>) -> Result<String> {
    let connector = cli::Connector::identify(program, args);
    let mut executable = cli::resolve(program, args, cwd)?;
    if let Some(account) = account {
        executable.use_account(connector, account)?;
    }
    let uses_arg = args.iter().any(|arg| arg == "{prompt}");
    let args = args.iter().map(|arg| if arg == "{prompt}" { prompt } else { arg.as_str() });
    if uses_arg && cfg!(windows) && prompt.encode_utf16().count() > 24000 {
        bail!("Prompt too long for Windows command argument; use a stdin adapter or reduce context");
    }
    let mut child = executable.command().args(args).current_dir(folder.unwrap_or(cwd))
        // A variable set where the server started must not override the chosen effort.
        .env_remove("CLAUDE_CODE_EFFORT_LEVEL")
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .kill_on_drop(true).spawn()
        .map_err(|error| cli::spawn_error(connector, program, &executable, error))?;
    // Declared after the child so a cancelled run ends the whole tree while the child still exists.
    let tree = cli::Tree::watch(&child);
    let input = child.stdin.take().context("Missing child stdin")?;
    let feed = async move {
        let mut input = input;
        if uses_arg { Ok(()) } else { input.write_all(prompt.as_bytes()).await }
    };
    let mut stdout = child.stdout.take().context("Missing child stdout")?;
    let mut stderr = child.stderr.take().context("Missing child stderr")?;
    let (mut out, mut err) = (Vec::new(), Vec::new());
    // A CLI that exits early closes stdin; its exit status and output explain why.
    let (written, status, read_out, read_err) = tokio::join!(
        feed, child.wait(), stdout.read_to_end(&mut out), stderr.read_to_end(&mut err));
    tree.finished();
    read_out?;
    read_err?;
    let output = std::process::Output { status: status?, stdout: out, stderr: err };
    if !output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        if let Some(connector) = connector {
            if cli::signed_out(connector, &executable, cwd, &format!("{stdout}\n{stderr}")).await {
                return Err(cli::signed_out_error(connector, &executable).into());
            }
        }
        let name = connector.map(cli::Connector::name).unwrap_or("Adapter");
        let detail = if stderr.trim().is_empty() { stdout.clone() } else { stderr };
        if let Some(line) = stdout.lines().rev().find(|line| line.starts_with("{\"type\":\"result\"")) {
            bail!("{name} exited with {}: {line}", output.status);
        }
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
    async fn a_model_that_only_thought_is_asked_again_without_thinking() {
        use axum::{routing::post, Json, Router};
        let app = Router::new().route("/api/chat", post(|Json(body): Json<Value>| async move {
            let content = if body["think"] == false { "answer" } else { "" };
            Json(json!({"message": {"content": content, "thinking": "hmm"}}))
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let provider = Provider::Ollama { endpoint: format!("http://{}", listener.local_addr().unwrap()), model: "m".into() };
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        assert_eq!(invoke(&provider, "hello", Path::new("."), 30).await.unwrap(), "answer");
        server.abort();
    }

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

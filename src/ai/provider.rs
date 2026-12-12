use crate::attachments::{self, Attached, Pictures};
use crate::{activity, cli, model::Provider};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader}, time::timeout};

/// A company whose API key Hive-Mind can use through its OpenAI-compatible address.
pub struct Service {
    /// The short name used in templates.
    pub id: &'static str,
    pub name: &'static str,
    pub endpoint: &'static str,
    /// The variable suggested for the key. Not the company's usual name, because their own
    /// command-line tools read that one and would switch from a plan to paying per request.
    pub key: &'static str,
    pub vendor_key: &'static str,
    pub keys_page: &'static str,
}

pub const SERVICES: [Service; 4] = [
    Service { id: "openai", name: "OpenAI (ChatGPT)", endpoint: "https://api.openai.com/v1", key: "HIVE_OPENAI_KEY",
        vendor_key: "OPENAI_API_KEY", keys_page: "https://platform.openai.com/api-keys" },
    Service { id: "anthropic", name: "Anthropic (Claude)", endpoint: "https://api.anthropic.com/v1", key: "HIVE_ANTHROPIC_KEY",
        vendor_key: "ANTHROPIC_API_KEY", keys_page: "https://platform.claude.com/settings/keys" },
    Service { id: "xai", name: "xAI (Grok)", endpoint: "https://api.x.ai/v1", key: "HIVE_XAI_KEY",
        vendor_key: "XAI_API_KEY", keys_page: "https://console.x.ai" },
    Service { id: "google", name: "Google (Gemini)", endpoint: "https://generativelanguage.googleapis.com/v1beta/openai", key: "HIVE_GEMINI_KEY",
        vendor_key: "GEMINI_API_KEY", keys_page: "https://aistudio.google.com/apikey" },
];

pub async fn invoke(provider: &Provider, prompt: &str, cwd: &Path, seconds: u64) -> Result<String> {
    invoke_in(provider, prompt, cwd, seconds, None).await
}

/// Like `invoke`, also saying which model ran, when the tool reports it.
pub async fn invoke_naming_model(provider: &Provider, prompt: &str, cwd: &Path, seconds: u64) -> Result<(String, Option<String>)> {
    run(provider, prompt, cwd, seconds, None, &[], None).await
}

/// Like `invoke`, with the user's folder and whether it may be changed. Only Codex CLI,
/// Claude Code and Grok Build run there, because only their permissions are known.
pub async fn invoke_in(provider: &Provider, prompt: &str, cwd: &Path, seconds: u64, folder: Option<(&Path, bool)>) -> Result<String> {
    Ok(run(provider, prompt, cwd, seconds, folder, &[], None).await?.0)
}

/// Like `invoke_in`, also handing a command-line AI the MCP servers it may use.
pub async fn invoke_with(provider: &Provider, prompt: &str, cwd: &Path, seconds: u64, folder: Option<(&Path, bool)>,
    tools: &[(String, crate::mcp::Server)], attached: &[Attached]) -> Result<String> {
    let start = std::time::Instant::now();
    let result = run(provider, prompt, cwd, seconds, folder, tools, Some(attached)).await;
    activity::duration(start.elapsed());
    Ok(result?.0)
}

/// How an AI gets at attached pictures. Only the two whose way of doing it is known are
/// counted; the others are told, and say, that they cannot see them.
pub fn pictures(provider: &Provider) -> Pictures {
    match provider {
        Provider::Command { program, args, .. } => match cli::Connector::identify(program, args) {
            Some(cli::Connector::Claude) => Pictures::Open,
            Some(cli::Connector::Codex) => Pictures::Given,
            _ => Pictures::Unseen,
        },
        _ => Pictures::Unseen,
    }
}

/// How much attached text one prompt carries. A tool that takes the prompt as an argument
/// gets much less, because Windows limits how long a command can be.
fn attached_room(provider: &Provider) -> usize {
    match provider {
        Provider::Command { args, .. } if args.iter().any(|arg| arg.contains("{prompt}")) => 12_000,
        _ => 120_000,
    }
}

async fn run(provider: &Provider, prompt: &str, cwd: &Path, seconds: u64, folder: Option<(&Path, bool)>,
    tools: &[(String, crate::mcp::Server)], chat: Option<&[Attached]>) -> Result<(String, Option<String>)> {
    let attached = chat.unwrap_or_default();
    let chat = chat.is_some();
    let prompt = &attachments::in_prompt(prompt, attached, pictures(provider), attached_room(provider));
    timeout(Duration::from_secs(seconds), async {
        if let Provider::Command { program, args, account, model, effort } = provider {
            let connector = cli::Connector::identify(program, args);
            let mut args = match model {
                Some(model) => cli::model_args(connector, args, model)?,
                None => args.clone(),
            };
            args = cli::effort_args(connector, &args, effort.as_deref())?;
            // After the effort, so that a flag always follows the pictures.
            args = cli::picture_args(connector, &args, attached);
            let folder = connector.and_then(|known| folder.map(|(path, edits)| (known, path, edits)));
            if let Some((known, _, edits)) = folder {
                args = cli::access_args(known, &args, edits);
            }
            // A tool with no read-only mode gets an empty folder unless it may edit the user's.
            // Without this it would start in the workspace, beside the settings file.
            let mut empty = None;
            let folder = match connector {
                Some(known @ cli::Connector::Antigravity) => {
                    let allowed = folder.filter(|(_, _, edits)| cli::sees_files(known, *edits));
                    if allowed.is_none() {
                        args = cli::access_args(known, &args, false);
                        let place = cwd.join(".hive").join("no-files");
                        std::fs::create_dir_all(&place)?;
                        empty = Some(place);
                    }
                    allowed
                }
                _ => folder,
            };
            // A chat with no folder starts somewhere empty too, not beside the notes it was not given.
            if chat && connector.is_some() && folder.is_none() && empty.is_none() {
                let place = cwd.join(".hive").join("no-files");
                std::fs::create_dir_all(&place)?;
                empty = Some(place);
            }
            // Claude Code's streamed form also reports the model and the account's usage.
            let streamed = connector == Some(cli::Connector::Claude);
            if streamed {
                args = ["--output-format", "stream-json", "--verbose"].map(String::from).into_iter()
                    .chain(cli::without_output_format(&args)).collect();
            }
            args = cli::picture_folder_args(connector, &args, attached);
            let folder = empty.as_deref().or(folder.map(|(_, path, _)| path));
            // Claude Code reads its list from a file, kept only for this run.
            let list = cwd.join(".hive").join("mcp").join(format!("{}.json", uuid::Uuid::new_v4()));
            // It may hold headers, so it goes even if this run is stopped or times out.
            let _list = Removed(list.clone());
            args = cli::tool_args(connector, &args, tools, &list)?;
            let result = command(program, &args, account.as_deref(), prompt, cwd, folder).await;
            if !streamed { return Ok((result?, None)); }
            let asked = model.as_deref().unwrap_or_default();
            let answered = claude_result(result, cwd, account.as_deref(), asked);
            // So cards can name the version behind the default or an alias.
            if let Ok((_, Some(ran))) = &answered {
                crate::usage::record_model(cwd, cli::Connector::Claude, account.as_deref(), asked, ran);
            }
            return answered;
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
                    request = request.bearer_auth(api_key(name)?);
                }
                let response: Value = answered(request.send().await?).await?;
        activity::usage(&response);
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

/// Deletes the file when dropped.
struct Removed(std::path::PathBuf);
impl Drop for Removed {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn api_key(name: &str) -> Result<String> {
    std::env::var(name).ok().filter(|key| !key.trim().is_empty()).with_context(|| format!(
        "The key is not set. Put it in the {name} environment variable on the Hive Mind computer, then quit Hive Mind fully and open it again"))
}

/// The service's JSON, or what it said was wrong.
async fn answered(reply: reqwest::Response) -> Result<Value> {
    let status = reply.status();
    if status.is_success() { return Ok(reply.json().await?); }
    let host = reply.url().host_str().unwrap_or("The service").to_owned();
    let body = reply.text().await.unwrap_or_default();
    let parsed: Value = serde_json::from_str(&body).unwrap_or_default();
    // Most services put the reason in error.message; Google wraps it in a list.
    let reason = [&parsed["error"]["message"], &parsed[0]["error"]["message"], &parsed["error"], &parsed["message"]]
        .into_iter().find_map(Value::as_str).map(str::to_owned).unwrap_or_else(|| body.chars().take(300).collect());
    bail!("{host} answered {status}: {reason}")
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
            .send().await.with_context(|| format!("Cannot reach Ollama at {endpoint}. Start Ollama on the Hive Mind server, or change the endpoint in AI Providers"))?;
        if reply.status() == reqwest::StatusCode::NOT_FOUND {
            let detail = reply.json::<Value>().await.ok()
                .and_then(|body| body["error"].as_str().map(str::to_owned));
            match detail {
                Some(detail) if detail.contains("model") && detail.contains("not found") => bail!("Ollama says: {detail}. On the Hive Mind server run `ollama pull {model}`, or choose an installed model in Settings > AI Providers."),
                detail => bail!("{endpoint} answered 404 Not Found{}. Check the Ollama endpoint in Settings > AI Providers.",
                    detail.map(|text| format!(" ({text})")).unwrap_or_default()),
            }
        }
        let response: Value = reply.error_for_status()?.json().await?;
        activity::usage(&response);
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
    let claude = connector == Some(cli::Connector::Claude);
    let mut run = executable.command();
    // Claude Code can be set to consult a second, stronger model part way through a reply,
    // which can take longer than the rest of it. Hive Mind has its own Advisor for that.
    if claude {
        run.env("CLAUDE_CODE_DISABLE_ADVISOR_TOOL", "1");
    }
    let mut child = run.args(args).current_dir(folder.unwrap_or(cwd))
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
    let mut stdout = BufReader::new(child.stdout.take().context("Missing child stdout")?);
    let mut stderr = child.stderr.take().context("Missing child stderr")?;
    let (mut out, mut err) = (Vec::new(), Vec::new());
    // Read a line at a time, so what the tool is doing shows while it is still at work.
    let listen = async {
        loop {
            let from = out.len();
            if stdout.read_until(b'\n', &mut out).await? == 0 { return std::io::Result::Ok(()); }
            if !claude { continue; }
            if let Some(what) = std::str::from_utf8(&out[from..]).ok().and_then(cli::claude_activity) {
                activity::say(&what);
            }
        }
    };
    // A CLI that exits early closes stdin; its exit status and output explain why.
    let ((written, status), read) = {
        let exit = async { tokio::join!(feed, child.wait()) };
        let read = async {
            let (read_out, read_err) = tokio::join!(listen, stderr.read_to_end(&mut err));
            read_out.and(read_err.map(drop))
        };
        tokio::pin!(exit, read);
        tokio::select! {
            read = &mut read => (exit.await, read),
            // Something the tool started may hold the output open long after it has answered.
            exit = &mut exit => (exit, timeout(Duration::from_secs(5), read).await.unwrap_or(Ok(()))),
        }
    };
    tree.finished();
    read?;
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
    // A tool may answer and exit without reading all it was sent, which on Linux breaks the pipe.
    if let Err(error) = written {
        if error.kind() != std::io::ErrorKind::BrokenPipe || output.stdout.is_empty() { return Err(error.into()); }
    }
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
        request=request.bearer_auth(api_key(name)?);
    }
    // Anthropic's model list is its own API, which asks which version of it is expected.
    if parsed.host_str()==Some("api.anthropic.com"){request=request.header("anthropic-version","2023-06-01");}
    let data:Value=answered(request.send().await?).await?;
    let (items,key)=if matches!(provider,Provider::Ollama{..}){(&data["models"],"name")}else{(&data["data"],"id")};
    Ok(items.as_array().context("Invalid model list")?.iter().filter_map(|m|m[key].as_str().map(str::to_owned)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_answer_is_kept_when_the_tool_never_reads_the_whole_prompt() {
        let (program, args): (&str, &[&str]) = if cfg!(windows) { ("cmd", &["/c", "echo answer"]) } else { ("sh", &["-c", "echo answer"]) };
        let provider = Provider::Command { program: program.into(), args: args.iter().map(|arg| arg.to_string()).collect(),
            account: None, model: None, effort: None };
        // Far more than a pipe holds, so the write is still going when the tool is gone.
        let answer = invoke(&provider, &"x".repeat(1 << 20), &std::env::temp_dir(), 60).await.unwrap();
        assert_eq!(answer.trim(), "answer");
    }

    #[tokio::test]
    async fn an_answer_is_kept_when_something_else_holds_the_output_open() {
        let (program, args): (&str, &[&str]) = if cfg!(windows) {
            ("cmd", &["/c", "echo answer& start /b ping -n 14 127.0.0.1 >nul"])
        } else {
            ("sh", &["-c", "echo answer; sleep 13 &"])
        };
        let provider = Provider::Command { program: program.into(), args: args.iter().map(|arg| arg.to_string()).collect(),
            account: None, model: None, effort: None };
        let started = std::time::Instant::now();
        let answer = invoke(&provider, "hello", &std::env::temp_dir(), 60).await.unwrap();
        assert_eq!(answer.trim(), "answer");
        assert!(started.elapsed() < Duration::from_secs(11), "{:?}", started.elapsed());
    }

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
    async fn an_api_says_why_it_refused_and_which_key_is_missing() {
        use axum::{http::StatusCode, routing::post, Json, Router};
        let app = Router::new().route("/chat/completions",
            post(|| async { (StatusCode::UNAUTHORIZED, Json(json!({"error": {"message": "that key is not valid"}}))) }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let ask = |key: Option<&str>| {
            let provider = Provider::OpenAiCompatible { endpoint: endpoint.clone(), model: "m".into(), api_key_env: key.map(str::to_owned) };
            async move { invoke(&provider, "hello", Path::new("."), 30).await.unwrap_err().to_string() }
        };
        let refused = ask(None).await;
        assert!(refused.contains("401") && refused.contains("that key is not valid"), "{refused}");
        let missing = ask(Some("HIVE_TEST_KEY_THAT_IS_NOT_SET")).await;
        assert!(missing.contains("HIVE_TEST_KEY_THAT_IS_NOT_SET") && missing.contains("not set"), "{missing}");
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

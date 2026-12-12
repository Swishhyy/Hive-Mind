//! Runs the command adapter against stand-in CLIs laid out like real Windows installs.
#![cfg(windows)]

use hive_mind::{activity, cli::CliError, model::Provider, provider};
use std::{fs, path::PathBuf};

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("hive adapters {}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn write(&self, name: &str, lines: &[&str]) -> String {
        let path = self.0.join(name);
        fs::write(&path, lines.join("\r\n") + "\r\n").unwrap();
        path.display().to_string()
    }

    async fn invoke(&self, program: String, args: &[&str], prompt: &str) -> anyhow::Result<String> {
        let provider = Provider::Command { program, args: args.iter().map(|arg| arg.to_string()).collect(), account: None, model: None, effort: None };
        provider::invoke(&provider, prompt, &self.0, 60).await
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const CODEX: &[&str] = &["exec", "--skip-git-repo-check", "-"];

#[tokio::test]
async fn codex_sign_in_failure_is_distinct() {
    let folder = Folder::new();
    let program = folder.write("codex.cmd", &[
        "@echo off",
        "if \"%~1\"==\"login\" goto status",
        "echo unexpected status 401 Unauthorized 1>&2",
        "exit /b 1",
        ":status",
        "echo Not logged in 1>&2",
        "exit /b 1",
    ]);
    let error = folder.invoke(program, CODEX, "hello").await.unwrap_err();
    assert!(matches!(error.downcast_ref::<CliError>(), Some(CliError::SignedOut(_))), "{error:#}");
    assert!(error.to_string().contains("codex login"));
}

#[tokio::test]
async fn signed_in_failures_keep_the_cli_message() {
    let folder = Folder::new();
    let program = folder.write("codex.cmd", &[
        "@echo off",
        "if \"%~1\"==\"login\" exit /b 0",
        "echo model is overloaded 1>&2",
        "exit /b 1",
    ]);
    let error = folder.invoke(program, CODEX, "hello").await.unwrap_err();
    assert!(error.downcast_ref::<CliError>().is_none());
    assert!(error.to_string().contains("model is overloaded"), "{error:#}");
}

#[tokio::test]
async fn claude_and_grok_sign_in_failures_are_distinct() {
    let folder = Folder::new();
    let claude = folder.write("claude.cmd", &[
        "@echo off",
        "if \"%~1\"==\"auth\" goto status",
        "echo Not logged in",
        "exit /b 1",
        ":status",
        "echo {\"loggedIn\": false}",
        "exit /b 1",
    ]);
    let grok = folder.write("grok.cmd", &["@echo off", "echo Run `grok login` first 1>&2", "exit /b 1"]);
    for (program, login) in [(claude, "claude auth login"), (grok, "grok login")] {
        let error = folder.invoke(program, &["-p"], "hello").await.unwrap_err();
        assert!(matches!(error.downcast_ref::<CliError>(), Some(CliError::SignedOut(_))), "{error:#}");
        assert!(error.to_string().contains(login));
    }
}

#[tokio::test]
async fn missing_executable_is_not_a_sign_in_failure() {
    let folder = Folder::new();
    let program = folder.0.join("codex.exe").display().to_string();
    let error = folder.invoke(program, CODEX, "hello").await.unwrap_err();
    assert!(matches!(error.downcast_ref::<CliError>(), Some(CliError::Unavailable(_))), "{error:#}");
}

#[tokio::test]
async fn npm_shim_receives_stdin_and_awkward_arguments_intact() {
    if hive_mind::cli::find("node").is_none() {
        eprintln!("Skipped: Node.js is not installed");
        return;
    }
    let folder = Folder::new();
    fs::write(folder.0.join("echo.js"),
        "let input='';process.stdin.on('data',d=>input+=d).on('end',()=>\
         process.stdout.write(JSON.stringify([process.argv.slice(2),input])))").unwrap();
    let program = folder.write("grok.cmd", &["@ECHO off", "node  \"%~dp0\\echo.js\" %*"]);
    let prompt = "line one\nsay \"%PATH%\" & echo unsafe | more ^ !x!";

    let reply = folder.invoke(program.clone(), &["-p", "{prompt}"], prompt).await.unwrap();
    let (args, input): (Vec<String>, String) = serde_json::from_str(&reply).unwrap();
    assert_eq!(args, ["-p", prompt]);
    assert!(input.is_empty());

    let reply = folder.invoke(program, &["-p"], prompt).await.unwrap();
    let (_, input): (Vec<String>, String) = serde_json::from_str(&reply).unwrap();
    assert_eq!(input, prompt);
}

#[tokio::test]
async fn plain_batch_adapter_explains_unsafe_arguments() {
    let folder = Folder::new();
    let program = folder.write("grok.cmd", &["@echo off", "echo ran"]);
    let error = folder.invoke(program, &["-p", "{prompt}"], "two\nlines").await.unwrap_err();
    assert!(error.to_string().contains("batch file"), "{error:#}");
}

/// Stop and timeouts must end what the tool started, not only the tool.
#[tokio::test]
async fn cancelling_a_run_also_ends_the_programs_it_started() {
    let folder = Folder::new();
    let marker = folder.0.join("child.pid");
    let script = "$c = Start-Process powershell -PassThru -WindowStyle Hidden -ArgumentList '-NoProfile -Command Start-Sleep 90'; \
                  Set-Content -Path child.pid -Value $c.Id; Start-Sleep 90";
    let provider = Provider::Command {
        program: "powershell".into(),
        args: ["-NoProfile", "-Command", script].map(String::from).to_vec(),
        account: None,
        model: None,
        effort: None,
    };
    let cwd = folder.0.clone();
    let run = tokio::spawn(async move { provider::invoke(&provider, "", &cwd, 120).await });
    let mut pid = String::new();
    for _ in 0..200 {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        pid = fs::read_to_string(&marker).unwrap_or_default().trim().to_owned();
        if !pid.is_empty() { break; }
    }
    assert!(!pid.is_empty(), "the stand-in tool never started its child");
    assert!(running(&pid));
    run.abort();
    for _ in 0..50 {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        if !running(&pid) { return; }
    }
    let _ = std::process::Command::new("taskkill").args(["/F", "/PID", &pid]).status();
    panic!("the child kept running after the run was cancelled");
}

fn running(pid: &str) -> bool {
    let list = std::process::Command::new("tasklist").args(["/NH", "/FI", &format!("PID eq {pid}")]).output().unwrap();
    String::from_utf8_lossy(&list.stdout).split_whitespace().any(|field| field == pid)
}

#[tokio::test]
async fn claude_says_what_it_is_doing_while_it_works() {
    let folder = Folder::new();
    fs::write(folder.0.join("first.jsonl"), concat!(
        r#"{"type":"system","subtype":"init"}"#, "\n",
        r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Read","input":{"file_path":"C:\\work\\src\\main.rs"}}]}}"#, "\n")).unwrap();
    fs::write(folder.0.join("last.jsonl"),
        concat!(r#"{"type":"result","is_error":false,"result":"all read"}"#, "\n")).unwrap();
    // The pause stands for the model still working after it has reported a step.
    let program = folder.write("claude.cmd", &["@echo off", "echo [%CLAUDE_CODE_DISABLE_ADVISOR_TOOL%]> \"%~dp0advisor.txt\"",
        "type \"%~dp0first.jsonl\"", "ping -n 4 127.0.0.1 >nul", "type \"%~dp0last.jsonl\""]);
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let record = seen.clone();
    let sink: activity::Sink = std::sync::Arc::new(move |who: &str, what: &str| {
        record.lock().unwrap().push((who.to_owned(), what.to_owned(), std::time::Instant::now()));
    });
    let reply = activity::watched(Some(sink), "claude", folder.invoke(program, &["-p"], "hi")).await.unwrap();
    let finished = std::time::Instant::now();
    assert_eq!(reply, "all read");
    let seen = seen.lock().unwrap();
    let said: Vec<(&str, &str)> = seen.iter().map(|(who, what, _)| (who.as_str(), what.as_str())).collect();
    assert_eq!(said, [("claude", "Reading your message"), ("claude", "Reading main.rs")]);
    assert!(finished.duration_since(seen[1].2) > std::time::Duration::from_secs(1), "the step arrived only at the end");
    // Claude Code's own second-opinion step is switched off for Hive Mind's replies.
    assert_eq!(fs::read_to_string(folder.0.join("advisor.txt")).unwrap().trim(), "[1]");
}

#[tokio::test]
async fn claude_replies_bring_their_usage_with_them() {
    let folder = Folder::new();
    fs::create_dir(folder.0.join(".hive")).unwrap();
    fs::write(folder.0.join("stream.jsonl"), concat!(
        r#"{"type":"rate_limit_event","rate_limit_info":{"unifiedWindows":{"five_hour":{"utilization":0.5,"resetsAt":9}}}}"#, "\n",
        r#"{"type":"result","is_error":false,"result":"hello back"}"#, "\n")).unwrap();
    let program = folder.write("claude.cmd", &["@echo off", "type \"%~dp0stream.jsonl\""]);
    let reply = folder.invoke(program, &["-p"], "hi").await.unwrap();
    assert_eq!(reply, "hello back");
    let usage = hive_mind::cli::claude_usage(&folder.0);
    assert_eq!(usage[""]["windows"][0]["used_percent"], 50.0);

    fs::write(folder.0.join("stream.jsonl"),
        r#"{"type":"result","is_error":true,"result":"You have hit your limit"}"#).unwrap();
    let program = folder.write("claude.cmd", &["@echo off", "if \"%~1\"==\"auth\" exit /b 0", "type \"%~dp0stream.jsonl\"", "exit /b 1"]);
    let error = folder.invoke(program, &["-p"], "hi").await.unwrap_err().to_string();
    assert_eq!(error, "Claude Code: You have hit your limit");
}

#[tokio::test]
async fn the_chosen_model_reaches_the_tool() {
    let folder = Folder::new();
    for (file, args, expected) in [
        ("claude.cmd", &["-p"][..], "--output-format stream-json --verbose -p --model opus --effort medium"),
        ("codex.cmd", CODEX, "exec -c model_reasoning_effort=medium -m opus --skip-git-repo-check -"),
    ] {
        let program = folder.write(file, &["@echo off", "echo %*"]);
        let provider = Provider::Command {
            program, args: args.iter().map(|arg| arg.to_string()).collect(), account: None, model: Some("opus".into()), effort: None,
        };
        let reply = provider::invoke(&provider, "hello", &folder.0, 60).await.unwrap();
        // Windows quotes some values on their way to a batch file.
        assert_eq!(reply.trim().replace('"', ""), expected);
    }
}

#[tokio::test]
async fn tools_run_in_the_users_folder_only_with_the_permission_given() {
    let workspace = Folder::new();
    let game = Folder::new();
    let program = workspace.write("claude.cmd", &["@echo off", "cd", "echo %*"]);
    let provider = Provider::Command {
        program, args: vec!["-p".into()], account: None, model: None, effort: Some("high".into()),
    };
    for (edits, flags) in [(false, "--disallowedTools Edit,Write,NotebookEdit,Bash,PowerShell"), (true, "--permission-mode acceptEdits")] {
        let reply = provider::invoke_in(&provider, "hi", &workspace.0, 60, Some((&game.0, edits))).await.unwrap().replace('"', "");
        let mut lines = reply.lines();
        assert_eq!(lines.next().unwrap(), game.0.display().to_string());
        assert!(lines.next().unwrap().contains(&format!("--effort high {flags}")), "{reply}");
    }
    // A connection test has no folder, so it runs in the workspace with no added permission.
    let reply = provider::invoke(&provider, "hi", &workspace.0, 60).await.unwrap();
    assert!(!reply.contains("acceptEdits") && reply.starts_with(&workspace.0.display().to_string()), "{reply}");
    // A chat without a folder must not start beside the imported notes.
    let reply = provider::invoke_with(&provider, "hi", &workspace.0, 60, None, &[], &[]).await.unwrap().replace('"', "");
    assert_eq!(reply.lines().next().unwrap(), workspace.0.join(".hive").join("no-files").display().to_string(), "{reply}");
}

/// Antigravity cannot be limited to reading, so it only enters the folder when it may edit.
#[tokio::test]
async fn gemini_never_runs_where_it_may_not_write() {
    let workspace = Folder::new();
    let game = Folder::new();
    // The prompt is the last argument here, so the batch file can print everything it was given.
    let program = workspace.write("agy.cmd", &["@echo off", "cd", "echo %*"]);
    let provider = Provider::Command {
        program, args: vec!["-p".into(), "{prompt}".into()], account: None, model: Some("gemini-test".into()), effort: None,
    };
    let empty = workspace.0.join(".hive").join("no-files").display().to_string();
    for (folder, expected) in [(None, &empty), (Some(false), &empty), (Some(true), &game.0.display().to_string())] {
        let folder = folder.map(|edits| (game.0.as_path(), edits));
        let reply = provider::invoke_in(&provider, "hi", &workspace.0, 60, folder).await.unwrap().replace('"', "");
        let mut lines = reply.lines();
        assert_eq!(lines.next().unwrap(), expected.as_str(), "{reply}");
        assert_eq!(lines.next().unwrap().trim(), "-p hi --model gemini-test --mode accept-edits", "{reply}");
    }
    let program = workspace.write("agy.cmd", &["@echo off", "echo authentication required 1>&2", "exit /b 1"]);
    let error = workspace.invoke(program, &["-p", "{prompt}"], "hi").await.unwrap_err();
    assert!(matches!(error.downcast_ref::<CliError>(), Some(CliError::SignedOut(_))), "{error:#}");
    assert!(error.to_string().contains("agy"));
}

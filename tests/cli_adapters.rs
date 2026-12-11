//! Runs the command adapter against stand-in CLIs laid out like real Windows installs.
#![cfg(windows)]

use hive_mind::{cli::CliError, model::Provider, provider};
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
        let provider = Provider::Command { program, args: args.iter().map(|arg| arg.to_string()).collect() };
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

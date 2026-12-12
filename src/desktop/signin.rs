//! Opens a terminal on this computer to sign an AI's tool in, or to install it.

use super::providers::{Kind, Test};
use super::App;
use hive_mind::cli;
use serde_json::Value;

/// Said by the server when a tool is there but has no sign-in, or is not there at all.
const SIGNED_OUT: &str = "is not signed in";
const MISSING: &str = "was not found";

/// What a card offers after a failed test.
#[derive(Debug, PartialEq)]
pub(super) enum Fix { SignIn, Install }

pub(super) fn fix_for(report: &str) -> Option<Fix> {
    if report.contains(SIGNED_OUT) { Some(Fix::SignIn) }
    else if report.contains(MISSING) { Some(Fix::Install) }
    else { None }
}

impl App {
    /// Only when this app started the server here: the sign-in belongs on the computer that
    /// runs the AIs, and Windows is where Hive Mind knows how to open a terminal.
    pub(super) fn can_open_terminal(&self) -> bool {
        cfg!(windows) && self.local_server_lifetime.is_some()
    }

    /// Says what to do next on that AI's card, or at the top when there is no AI yet.
    fn waiting(&mut self, name: Option<&str>, text: String) {
        match name {
            Some(name) => { self.tests.insert(name.to_owned(), Test::Waiting(text)); }
            None => self.notice = text,
        }
    }

    /// Opens the tool's own sign-in, or says why it could not. `provider` is as stored.
    pub(super) fn sign_in(&mut self, name: Option<&str>, kind: Kind, provider: &Value) {
        let Some(connector) = kind.connector() else { return };
        let program = provider["program"].as_str().filter(|program| !program.is_empty())
            .unwrap_or_else(|| connector.command().0);
        let found = cli::resolve(program, &[], &self.root).map_err(anyhow::Error::from)
            .and_then(|mut tool| {
                if let Some(account) = provider["account"].as_str() { tool.use_account(Some(connector), account)?; }
                Ok(tool)
            });
        let opened = found.and_then(|tool| match tool.sign_in_terminal(connector) {
            Some(mut command) => { command.spawn()?; Ok(()) }
            None => Err(anyhow::anyhow!("Run `{}` in a terminal on this computer.", connector.login())),
        });
        match opened {
            Ok(()) => self.waiting(name, "Sign in in the window that opened, then press Test.".into()),
            Err(error) => self.report(&format!("{error:#}")),
        }
    }

    pub(super) fn install_tool(&mut self, name: Option<&str>, kind: Kind) {
        let Some(connector) = kind.connector() else { return };
        match connector.install_terminal().map(|mut command| command.spawn()) {
            Some(Ok(_)) => self.waiting(name, format!("Installing {} in the window that opened. When it is done, press {}.",
                connector.name(), if name.is_some() { "Test" } else { "Sign in" })),
            Some(Err(error)) => self.report(&format!("Could not open a terminal: {error}")),
            None => {}
        }
    }

    /// A test failed. Straight after adding an AI that is not signed in, its sign-in opens.
    pub(super) fn after_failed_test(&mut self, name: &str, report: &str) {
        if self.sign_in_next.take_if(|next| next == name).is_none() { return; }
        if fix_for(report) != Some(Fix::SignIn) || !self.can_open_terminal() { return; }
        let Some(provider) = self.config.as_ref().map(|config| config["agents"][name]["provider"].clone()) else { return };
        self.sign_in(Some(name), Kind::of(&provider), &provider);
    }

    /// After a setup is imported: opens the sign-in of each tool that says it has none. Asking
    /// sends nothing to a model and happens off the window's thread. Grok and Antigravity have
    /// no way to be asked, so their card offers it after a test.
    pub(super) fn sign_in_missing(&self, providers: Vec<Value>) {
        if !self.can_open_terminal() || providers.is_empty() { return; }
        let root = self.root.clone();
        std::thread::spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
            for provider in providers {
                let Some(connector) = Kind::of(&provider).connector() else { continue };
                let program = provider["program"].as_str().unwrap_or_else(|| connector.command().0);
                let Ok(tool) = cli::resolve(program, &[], &root) else { continue };
                if !runtime.block_on(cli::signed_out(connector, &tool, &root, "")) { continue; }
                if let Some(mut command) = tool.sign_in_terminal(connector) {
                    let _ = command.spawn();
                }
            }
        });
    }

    /// The tools that sign in with an account, for the sign-ins on the AIs page.
    pub(super) fn connector_buttons(&mut self, ui: &mut eframe::egui::Ui, kind: Kind) {
        if !self.can_open_terminal() || kind.connector().is_none() { return; }
        let installed = kind.installed(&self.detected);
        if !installed && !self.detected["tools"].is_null() && ui.button("Install it").clicked() {
            self.install_tool(None, kind);
        }
        if ui.button("Sign in").clicked() {
            self.sign_in(None, kind, &Value::Null);
        }
    }
}

/// Whether no other AI already uses this account of this tool, so it still needs signing in.
pub(super) fn new_account(config: &Value, name: &str, provider: &Value) -> bool {
    if provider["account"].as_str().is_none() { return false; }
    let tool = |provider: &Value| (Kind::of(provider).connector(), provider["account"].as_str().map(str::to_owned));
    let wanted = tool(provider);
    !config["agents"].as_object().is_some_and(|agents| agents.iter()
        .any(|(other, agent)| other != name && tool(&agent["provider"]) == wanted))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_new_account_is_signed_in_and_a_shared_one_is_not_asked_again() {
        let codex = json!({"kind": "command", "program": "codex", "args": [], "account": "work"});
        let usual = json!({"kind": "command", "program": "codex", "args": []});
        let config = json!({"agents": {"a": {"provider": codex}, "b": {"provider": usual}}});
        assert!(new_account(&config, "a", &codex), "its own entry does not count");
        assert!(!new_account(&config, "c", &codex));
        assert!(!new_account(&config, "c", &usual), "the usual sign-in is tested first");
        assert_eq!(fix_for("Codex CLI is installed on the server but is not signed in."), Some(Fix::SignIn));
        assert_eq!(fix_for("Codex CLI was not found on the Hive Mind server."), Some(Fix::Install));
        assert_eq!(fix_for("The free plan does not include it."), None);
    }
}

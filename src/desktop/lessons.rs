//! Collecting lessons into a vault, from a project or from the chat on screen.

use super::chat::{chat_key, Chat};
use super::theme::*;
use super::{App, Call};
use eframe::egui;
use hive_mind::cli::Connector;
use reqwest::Method;
use serde_json::{json, Value};
use std::{sync::mpsc::Receiver, time::{Duration, Instant}};

/// What the Memory page is set to collect from.
#[derive(Default)]
pub(super) struct LearnForm {
    pub(super) folder: String,
    agent: String,
    /// Empty makes a new vault.
    vault: String,
}

/// A collection that is running, or just finished.
pub(super) struct Learning {
    /// The chat it was asked from; none when it came from the Memory page.
    chat: Option<Chat>,
    id: Option<String>,
    pub(super) view: Value,
    request: Option<Receiver<anyhow::Result<(String, Value)>>>,
    next_check: Instant,
    misses: u32,
    stop_wanted: bool,
}

impl Learning {
    pub(super) fn working(&self) -> bool {
        self.view["state"] == "working"
    }

    fn fail(&mut self, why: String) {
        self.view = json!({"state": "failed", "error": why});
    }
}

impl App {
    /// The AIs that can be asked, and whether each can read a project.
    fn writers(&self) -> Vec<(String, bool)> {
        let agents = self.config.as_ref().and_then(|config| config["agents"].as_object());
        agents.into_iter().flatten().map(|(name, agent)| {
            let provider = &agent["provider"];
            let args: Vec<String> = provider["args"].as_array().into_iter().flatten()
                .filter_map(|arg| arg.as_str().map(str::to_owned)).collect();
            let reads = provider["program"].as_str()
                .and_then(|program| Connector::identify(program, &args))
                .is_some_and(|tool| matches!(tool, Connector::Claude | Connector::Codex));
            (name.clone(), reads)
        }).collect()
    }

    fn learn(&mut self, ctx: &egui::Context, body: Value, chat: Option<Chat>) {
        let Some(client) = self.client.clone() else { return };
        let call = Call { tag: "start".into(), method: Method::POST, path: self.path("memory/learn"), body: Some(body) };
        self.learning = Some(Learning {
            chat, id: None, view: json!({"state": "working", "phase": "Starting"}),
            request: Some(App::send(client, ctx, call)), next_check: Instant::now(), misses: 0, stop_wanted: false,
        });
    }

    /// Asks the chat's AI to keep what is worth remembering from it.
    pub(super) fn learn_from_chat(&mut self, ctx: &egui::Context) {
        let chat = (self.with.clone(), self.thread);
        let agent = match self.with.as_str() {
            "team" => self.workspace["head"].as_str().unwrap_or_default().to_owned(),
            one => one.to_owned(),
        };
        let vaults = self.vaults();
        let ticked = self.chat_vaults(&chat_key(&chat), self.section.as_deref());
        // The chat's own vault first, then the one made this way before.
        let into = ticked.iter().find(|id| vaults.iter().any(|(known, _)| known == *id)).cloned()
            .or_else(|| vaults.iter().find(|(_, name)| name == "Lessons").map(|(id, _)| id.clone()));
        let body = json!({"agent": agent, "chat": {"with": chat.0, "thread": chat.1}, "vault": into});
        self.learn(ctx, body, Some(chat));
    }

    fn stop_learning(&mut self, ctx: &egui::Context) {
        let Some(client) = self.client.clone() else { return };
        let id = self.learning.as_ref().and_then(|learning| learning.id.clone());
        let path = id.map(|id| self.path(&format!("turns/{id}/stop")));
        let Some(learning) = self.learning.as_mut() else { return };
        match path {
            Some(path) => {
                let call = Call { tag: "check".into(), method: Method::POST, path, body: None };
                learning.request = Some(App::send(client, ctx, call));
            }
            // Not started yet, so stop it as soon as it is.
            None => learning.stop_wanted = true,
        }
    }

    pub(super) fn poll_learning(&mut self, ctx: &egui::Context) {
        let Some(learning) = self.learning.as_mut() else { return };
        if let Some(receiver) = &learning.request {
            let Ok(result) = receiver.try_recv() else { return };
            learning.request = None;
            learning.next_check = Instant::now() + Duration::from_millis(700);
            match result {
                Ok((tag, value)) if tag == "start" => {
                    learning.id = value["turn"].as_str().map(str::to_owned);
                    if learning.stop_wanted { self.stop_learning(ctx); }
                }
                Ok((_, value)) => {
                    learning.misses = 0;
                    learning.view = value;
                    if !learning.working() { self.learned(ctx); }
                }
                Err(error) => {
                    learning.misses += 1;
                    if learning.id.is_none() || learning.misses > 5 { learning.fail(error.to_string()); }
                }
            }
            return;
        }
        if !learning.working() { return; }
        if learning.id.is_some() && Instant::now() >= learning.next_check {
            let id = learning.id.clone().unwrap_or_default();
            let Some(client) = self.client.clone() else { return };
            let call = Call { tag: "check".into(), method: Method::GET, path: self.path(&format!("turns/{id}")), body: None };
            if let Some(learning) = self.learning.as_mut() {
                learning.request = Some(App::send(client, ctx, call));
            }
        }
        ctx.request_repaint_after(Duration::from_millis(300));
    }

    fn learned(&mut self, ctx: &egui::Context) {
        self.check_usage(ctx);
        // A new vault shows up with the workspace.
        self.refresh_workspace(ctx);
        // The settings say where its folder is, for the button that opens it.
        if self.config.is_none() { self.get(ctx, "config", "config"); }
        let Some(learning) = &self.learning else { return };
        let vault = learning.view["vault"].as_str().unwrap_or_default().to_owned();
        let Some(chat) = learning.chat.clone() else { return };
        // The chat that taught it reads it from now on.
        let key = chat_key(&chat);
        let mut ticked = self.chat_vaults(&key, self.section.as_deref());
        if !vault.is_empty() && !ticked.contains(&vault) {
            ticked.push(vault);
            self.set_chat_vaults(ctx, key, Some(ticked));
        }
    }

    /// Progress or the result, wherever the collection was asked for.
    fn learning_status(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(learning) = &self.learning else { return };
        let (working, view) = (learning.working(), learning.view.clone());
        let (mut stop, mut done, mut open) = (false, false, None);
        ui.horizontal_wrapped(|ui| match view["state"].as_str().unwrap_or_default() {
            "working" => {
                ui.spinner();
                ui.label(view["phase"].as_str().unwrap_or("Working"));
                if let Some(latest) = view["activity"].as_array().and_then(|all| all.last()) {
                    ui.label(egui::RichText::new(latest["what"].as_str().unwrap_or_default()).small().color(MUTED));
                }
                stop = ui.button("Stop").clicked();
            }
            state => {
                let (text, color) = match state {
                    "done" => (view["answer"].as_str().unwrap_or_default(), GOOD),
                    "stopped" => ("Stopped. Nothing was saved.", MUTED),
                    _ => (view["error"].as_str().unwrap_or("It did not work"), DANGER),
                };
                ui.add(egui::Label::new(egui::RichText::new(text).color(color)).wrap().selectable(true));
                if let Some(vault) = view["vault"].as_str().filter(|vault| !vault.is_empty()) {
                    if self.url.starts_with("http://127.0.0.1") && ui.button("Open the notes").clicked() {
                        open = Some(vault.to_owned());
                    }
                }
                done = ui.button("Close").clicked();
            }
        });
        if stop && working { self.stop_learning(ctx); }
        if let Some(vault) = open { self.open_vault(&vault); }
        if done { self.learning = None; }
    }

    /// None when saving lessons is not offered here; otherwise whether it can start now.
    pub(super) fn can_save_lessons(&self) -> Option<bool> {
        if self.workspace["admin"].as_bool() != Some(true) { return None; }
        match &self.learning {
            // Its progress is already on screen.
            Some(learning) if learning.chat.as_ref() == Some(&(self.with.clone(), self.thread)) => None,
            Some(learning) if learning.working() => None,
            _ => Some(!self.replying()),
        }
    }

    /// Progress and the result of saving this chat's lessons.
    pub(super) fn lessons_under_reply(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let current = (self.with.clone(), self.thread);
        if self.learning.as_ref().is_some_and(|learning| learning.chat.as_ref() == Some(&current)) {
            ui.add_space(6.0);
            self.learning_status(ui, ctx);
        }
    }

    /// Opens a vault's folder so its notes can be read and edited.
    fn open_vault(&mut self, vault: &str) {
        let Some(config) = &self.config else { return };
        let mut folder = self.root.clone();
        if self.project != "default" { folder = folder.join("projects").join(&self.project); }
        let folder = folder.join(config["vault"].as_str().unwrap_or_default()).join("Imports").join(vault);
        // The path is built with either kind of slash; Explorer only takes one.
        let folder: std::path::PathBuf = folder.components().collect();
        // Explorer opens some other folder rather than saying one is missing.
        if !folder.is_dir() {
            self.report(format!("The notes are not at {}", folder.display()));
            return;
        }
        let opener = if cfg!(windows) { "explorer" } else if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
        if let Err(error) = std::process::Command::new(opener).arg(&folder).spawn() {
            self.report(format!("Cannot open {}: {error}", folder.display()));
        }
    }

    /// The vaults, each with whether every new chat reads it.
    pub(super) fn vault_list(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let vaults = self.vaults();
        if vaults.is_empty() { return; }
        let here = self.url.starts_with("http://127.0.0.1");
        let (mut open, mut changed) = (None, false);
        ui.add_space(8.0);
        card(ui, |ui| {
            ui.strong("Your vaults");
            for (id, name) in &vaults {
                ui.horizontal(|ui| {
                    ui.label(format!("{}   {name}", egui_phosphor::regular::NOTEBOOK));
                    let mut always = self.sections.always.contains(id);
                    if ui.checkbox(&mut always, "Read in every chat").changed() {
                        self.sections.always.retain(|other| other != id);
                        if always { self.sections.always.push(id.clone()); }
                        changed = true;
                    }
                    if here && ui.button("Open").clicked() { open = Some(id.clone()); }
                });
            }
            ui.label(egui::RichText::new("Or tick one for a single chat with the button under the message box.")
                .color(MUTED).small());
        });
        if changed { self.save_sections(ctx); }
        if let Some(vault) = open { self.open_vault(&vault); }
    }

    pub(super) fn learn_card(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if self.workspace["admin"].as_bool() != Some(true) { return; }
        let readers: Vec<String> = self.writers().into_iter().filter(|(_, reads)| *reads).map(|(name, _)| name).collect();
        let vaults = self.vaults();
        let here = self.url.starts_with("http://127.0.0.1");
        let mut form = std::mem::take(&mut self.learn_form);
        // The orchestrator reads unless another is picked.
        if !readers.contains(&form.agent) {
            let head = self.workspace["head"].as_str().unwrap_or_default();
            form.agent = readers.iter().find(|name| *name == head).or(readers.first()).cloned().unwrap_or_default();
        }
        if !vaults.iter().any(|(id, _)| *id == form.vault) { form.vault.clear(); }
        let (mut github, mut start) = (false, false);
        ui.add_space(8.0);
        card(ui, |ui| {
            ui.strong("Learn from a project");
            ui.add(egui::Label::new("An AI reads the project and its fix history, and writes down preferences, \
                solved problems and code worth reusing.").wrap());
            ui.horizontal_wrapped(|ui| {
                if here {
                    if ui.button("Choose folder…").clicked() {
                        if let Some(path) = rfd::FileDialog::new().pick_folder() { form.folder = path.display().to_string(); }
                    }
                } else {
                    ui.add(egui::TextEdit::singleline(&mut form.folder).hint_text("Folder on the server").desired_width(320.0));
                }
                github = ui.button("From GitHub…").clicked();
                if here && !form.folder.is_empty() { ui.label(&form.folder); }
            });
            if readers.is_empty() {
                ui.label(egui::RichText::new("Add a Claude or ChatGPT AI in AI Providers first.").color(HONEY));
                return;
            }
            ui.horizontal_wrapped(|ui| {
                ui.label("Read by");
                egui::ComboBox::from_id_salt("lesson_agent").selected_text(form.agent.as_str()).show_ui(ui, |ui| {
                    for name in &readers { ui.selectable_value(&mut form.agent, name.clone(), name); }
                });
                ui.label("Save to");
                let chosen = vaults.iter().find(|(id, _)| *id == form.vault).map_or("A new vault", |(_, name)| name);
                egui::ComboBox::from_id_salt("lesson_vault").selected_text(chosen).show_ui(ui, |ui| {
                    ui.selectable_value(&mut form.vault, String::new(), "A new vault");
                    for (id, name) in &vaults { ui.selectable_value(&mut form.vault, id.clone(), name); }
                });
            });
            let free = !self.replying() && !self.learning.as_ref().is_some_and(Learning::working);
            start = ui.add_enabled(free && !form.folder.trim().is_empty(), primary("Collect lessons")).clicked();
            ui.label(egui::RichText::new("It only reads the project. Uses that AI's plan; use projects you trust.")
                .color(MUTED).small());
            if self.learning.as_ref().is_some_and(|learning| learning.chat.is_none()) {
                self.learning_status(ui, ctx);
            }
        });
        let body = json!({"agent": form.agent, "folder": form.folder.trim(),
            "vault": (!form.vault.is_empty()).then_some(form.vault.as_str())});
        self.learn_form = form;
        if github { self.open_github(ctx, true); }
        if start { self.learn(ctx, body, None); }
    }
}

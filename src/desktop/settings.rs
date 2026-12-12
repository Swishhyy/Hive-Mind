//! Connection, connectors, tools, project instructions, memory and advanced settings.

use super::providers::{usage_windows, Kind};
use super::theme::*;
use super::{App, Page};
use anyhow::{bail, Context, Result};
use eframe::egui;
use reqwest::Method;
use serde_json::{json, Value};

/// The server's name for the tool behind a connector card.
fn tool_key(kind: Kind) -> Option<&'static str> {
    match kind {
        Kind::Claude => Some("claude"),
        Kind::Codex => Some("codex"),
        Kind::Grok => Some("grok"),
        Kind::Gemini => Some("gemini"),
        _ => None,
    }
}

/// One line saying who is signed in, and its colour.
fn signed_in(entry: &Value) -> (String, egui::Color32) {
    let account = entry["account"].as_str().map(|name| format!("{name} account: ")).unwrap_or_default();
    let (text, color) = match entry["state"].as_str() {
        Some("in") => {
            let who = entry["email"].as_str().map(|email| format!(" as {email}")).unwrap_or_default();
            let plan = match entry["plan"].as_str() {
                Some("API key") => "  ·  API key".to_owned(),
                Some(plan) => {
                    let mut letters = plan.chars();
                    let first = letters.next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
                    format!("  ·  {first}{} plan", letters.as_str())
                }
                None => String::new(),
            };
            (format!("Signed in{who}{plan}"), GOOD)
        }
        Some("out") => ("Not signed in".to_owned(), HONEY),
        _ if entry["tool"] == "gemini" => ("This tool does not say whether it is signed in.".to_owned(), MUTED),
        _ => ("Could not check the sign-in. Press Refresh to try again.".to_owned(), MUTED),
    };
    (format!("{account}{text}"), color)
}

impl App {
    pub(super) fn connectors_page(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let mut refresh = false;
        header(ui, "AI Connectors", |ui| refresh = ui.button("Refresh").on_hover_text("Check the sign-ins again").clicked());
        if refresh {
            self.accounts = Value::Null;
            self.get(ctx, "accounts", "accounts");
        }
        let here = self.can_open_terminal();
        ui.label(egui::RichText::new("Each company's own tool signs you in and keeps the sign-in. Hive Mind only sends it prompts.").color(MUTED));
        if !here {
            ui.label("Install and sign in as the OS user running Hive Mind's server. For a remote workspace, do this on the server.");
        }

        let connectors = [
            ("Claude Code", Some(Kind::Claude), "claude auth login", "claude auth status",
             "https://code.claude.com/docs/en/overview",
             "Use your own Claude account. Check the authentication method before testing if an API key is also configured."),
            ("ChatGPT via Codex", Some(Kind::Codex), "codex login", "codex login status",
             "https://developers.openai.com/codex/cli",
             "Sign in with your own ChatGPT account through the Codex CLI."),
            ("Grok Build", Some(Kind::Grok), "grok login", "",
             "https://docs.grok.com/build/overview",
             "On a remote host, you can also use grok login --device-auth."),
            ("Gemini via Antigravity", Some(Kind::Gemini), "agy", "",
             "https://antigravity.google/docs/cli/headless/",
             "Google replaced Gemini CLI with Antigravity CLI. Run agy once and sign in with your Google account."),
            ("API keys", Some(Kind::Api), "", "",
             "https://platform.openai.com/api-keys",
             "Pay per use with a key from OpenAI, Anthropic, xAI or Google, or any OpenAI-compatible service."),
        ];

        let mut set_up = None;
        for (name, kind, login, status, docs, description) in connectors {
            card(ui, |ui| {
                ui.strong(name);
                ui.label(egui::RichText::new(description).color(MUTED));
                let missing = !self.detected["tools"].is_null() && kind.is_some_and(|kind| !kind.installed(&self.detected));
                if let Some(tool) = kind.and_then(tool_key).filter(|_| !missing) { self.account_lines(ui, tool); }
                ui.horizontal(|ui| {
                    if let Some(kind) = kind { self.connector_buttons(ui, kind); }
                    if ui.button("Set up in Hive Mind").clicked() {
                        set_up = Some(kind);
                    }
                });
                if !login.is_empty() {
                    egui::CollapsingHeader::new("Do it by hand").id_salt(name).default_open(!here).show(ui, |ui| {
                        ui.hyperlink_to("Official setup guide", docs);
                        for command in [login, status].into_iter().filter(|command| !command.is_empty()) {
                            ui.horizontal_wrapped(|ui| {
                                ui.monospace(command);
                                if ui.button("Copy command").clicked() {
                                    ctx.copy_text(command.to_owned());
                                }
                            });
                        }
                    });
                }
            });
        }
        if let Some(Some(kind)) = set_up {
            self.open_page(ctx, Page::Providers);
            self.provider_form = Some(self.new_form(kind));
        }
    }

    /// Who a tool is signed in as and how much of each account is used.
    fn account_lines(&self, ui: &mut egui::Ui, tool: &str) {
        if self.accounts.is_null() {
            ui.label(egui::RichText::new("Checking sign-in…").color(MUTED).small());
            return;
        }
        let mut entries: Vec<&Value> = self.accounts["accounts"].as_array().into_iter().flatten()
            .filter(|entry| entry["tool"] == tool).collect();
        // The usual sign-in first, then separate accounts by name.
        entries.sort_by_key(|entry| entry["account"].as_str().map(str::to_owned));
        for entry in entries {
            let (text, color) = signed_in(entry);
            ui.label(egui::RichText::new(text).color(color));
            if entry["state"] == "out" { continue; }
            if let Some(windows) = entry["usage"]["windows"].as_array() {
                usage_windows(ui, windows, entry["usage"]["at"].as_u64());
            }
        }
    }

    fn show_output(&mut self, ui: &mut egui::Ui) {
        if !self.output.is_empty() {
            ui.separator();
            ui.add(egui::TextEdit::multiline(&mut self.output).desired_width(f32::INFINITY).interactive(false));
        }
    }

    pub(super) fn instructions_page(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.heading("Project instructions");
        ui.label("Edit hive-mind.md at the project root to set shared rules. Import a Markdown file to add it to that file's sub-agent index.");
        ui.label("Match the filename to an AI's name. For example, reviewer.md supplies instructions for the AI called reviewer.");
        ui.horizontal_wrapped(|ui| {
            if ui.button("Refresh hive-mind.md").clicked() {
                self.get(ctx, "instructions", "instructions");
            }
            if ui.button("Import sub-agent Markdown").clicked() {
                if let Some(path) = rfd::FileDialog::new().add_filter("Markdown", &["md"]).pick_file() {
                    let result = (|| -> Result<(String, String)> {
                        let filename = path.file_name().and_then(|name| name.to_str())
                            .context("Use a UTF-8 Markdown filename")?.to_owned();
                        if std::fs::metadata(&path)?.len() > 128_000 {
                            bail!("Agent instruction file exceeds 128 KB");
                        }
                        Ok((filename, std::fs::read_to_string(path)?))
                    })();
                    match result {
                        Ok((filename, body)) => {
                            let target = self.path("instructions");
                            self.start(ctx, "instructions", Method::POST, target, Some(json!({"filename": filename, "body": body})));
                        }
                        Err(error) => self.report(error),
                    }
                }
            }
        });
        if !self.notice.is_empty() {
            ui.label(&self.notice);
        }
        if !self.instructions.is_empty() {
            ui.add(egui::TextEdit::multiline(&mut self.instructions).code_editor()
                .desired_width(f32::INFINITY).desired_rows(18).interactive(false));
        }
    }

    pub(super) fn memory_page(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        use hive_mind::vault_import::Import;

        ui.heading("Memory");
        ui.label(egui::RichText::new("A chat reads an imported vault only when you tick it for that chat or its section.").color(MUTED));
        let vaults = self.vaults();
        if !vaults.is_empty() {
            ui.add_space(8.0);
            card(ui, |ui| {
                ui.strong("Your vaults");
                for (_, name) in &vaults {
                    ui.label(format!("{}   {name}", egui_phosphor::regular::NOTEBOOK));
                }
                ui.label(egui::RichText::new("Tick one with the button under the message box, or right-click a chat or section.")
                    .color(MUTED).small());
            });
        }
        ui.add_space(8.0);
        let mut import = None;
        card(ui, |ui| {
            ui.strong("Import notes");
            ui.label("Import copies Markdown to the workspace server. Vault imports preserve folders and skip attachments, hidden files, and symlinks.");
            ui.label("Up to 500 notes and 4 MiB per import.");
            ui.horizontal_wrapped(|ui| {
                if ui.button("Import Obsidian vault").clicked() {
                    import = rfd::FileDialog::new().pick_folder().map(|path| Import::from_folder(&path));
                }
                if ui.button("Import Markdown files").clicked() {
                    import = rfd::FileDialog::new().add_filter("Markdown", &["md"])
                        .pick_files().map(|paths| Import::from_files(&paths));
                }
            });
        });
        if let Some(import) = import {
            match import.and_then(|notes| Ok(serde_json::to_value(notes)?)) {
                Ok(body) => {
                    let path = self.path("memory/import");
                    self.start(ctx, "memory_import", Method::POST, path, Some(body));
                }
                Err(error) => self.report(error),
            }
        }
        ui.add_space(12.0);
        ui.strong("Search project memory");
        ui.add(egui::TextEdit::singleline(&mut self.memory_query)
            .hint_text("Search imported notes").desired_width(420.0));
        if ui.add_enabled(!self.memory_query.trim().is_empty() && self.pending.is_none(), egui::Button::new("Search")).clicked() {
            let path = self.path("memory/search");
            self.start(ctx, "memory", Method::POST, path, Some(json!({"query": self.memory_query})));
        }
        self.show_output(ui);
    }

    pub(super) fn connection_page(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.heading("Connection");
        let local = self.local_server_lifetime.is_some() || self.url.starts_with("http://127.0.0.1");
        card(ui, |ui| {
            if self.project.is_empty() {
                ui.label("Not connected.");
            } else if local {
                ui.strong("This computer");
                ui.label("Your chats and settings stay here. It closes with the window, after active work finishes.");
            } else {
                ui.strong(format!("Server at {}", self.url));
            }
            if !self.client_only && (self.project.is_empty() || !local) && ui.add(primary("Use this computer")).clicked() {
                self.local(ctx);
            }
        });
        egui::CollapsingHeader::new("Connect to a server somewhere else").default_open(self.client_only).show(ui, |ui| {
            field(ui, "Server address");
            ui.add(egui::TextEdit::singleline(&mut self.url).desired_width(420.0));
            field(ui, "Access token");
            ui.add(egui::TextEdit::singleline(&mut self.token).password(true).desired_width(420.0));
            ui.label(egui::RichText::new("Remote servers require HTTPS.").color(MUTED).small());
            if ui.button("Connect").clicked() { self.connect(ctx); }
        });
        if !self.client_only {
            egui::CollapsingHeader::new("Let other devices connect to this computer").show(ui, |ui| {
                let id = egui::Id::new("host-bind");
                let mut bind = ui.data_mut(|data| data.get_temp::<String>(id)).unwrap_or_else(|| "127.0.0.1:8787".into());
                field(ui, "Listen on");
                ui.add(egui::TextEdit::singleline(&mut bind).desired_width(260.0));
                field(ui, "Access token (at least 24 characters)");
                ui.add(egui::TextEdit::singleline(&mut self.token).password(true).desired_width(420.0));
                ui.horizontal(|ui| {
                    if ui.button("Generate token").clicked() { self.token = uuid::Uuid::new_v4().simple().to_string(); }
                    if ui.button("Copy token").clicked() { ctx.copy_text(self.token.clone()); }
                    if ui.button("Start server").clicked() {
                        match self.host(&bind) {
                            Ok(()) => self.host_status = "Server process started. See .hive/server.log for status.".into(),
                            Err(error) => self.report(error),
                        }
                    }
                });
                ui.label(&self.host_status);
                ui.data_mut(|data| data.insert_temp(id, bind));
            });
        }
        if !self.project.is_empty() && ui.button("Copy connection details").on_hover_text("Keep these private").clicked() {
            ctx.copy_text(format!("Server: {}\nToken: {}", self.url, self.token));
        }
    }

    pub(super) fn accessibility_page(&mut self, ui: &mut egui::Ui) {
        ui.heading("Accessibility");
        card(ui, |ui| {
            ui.strong("On quit");
            if cfg!(windows) {
                let mut close = !self.close_to_tray;
                if either(ui, "Minimize to tray", "Fully close", &mut close) {
                    self.set_close_to_tray(!close);
                }
                ui.label(egui::RichText::new(if close {
                    "Closing the window ends Hive Mind, after active work finishes."
                } else {
                    "Closing the window keeps Hive Mind running beside the clock. Right-click its icon to quit."
                }).color(MUTED).small());
            } else {
                ui.label(egui::RichText::new("Closing the window ends Hive Mind. The tray option is on Windows only for now.").color(MUTED));
            }
        });
    }

    pub(super) fn advanced_page(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if self.share.is_some() {
            self.share_screen(ui, ctx);
            return;
        }
        ui.heading("Advanced");
        if !self.project.is_empty() {
            card(ui, |ui| self.share_buttons(ui, ctx));
        }
        #[cfg(windows)]
        card(ui, |ui| {
            ui.strong("App updates");
            ui.horizontal(|ui| {
                if ui.add_enabled(self.update_pending.is_none(), egui::Button::new("Check for updates")).clicked() {
                    self.available_update = None;
                    self.transfer_update(ctx, None);
                }
                if self.available_update.is_some()
                    && ui.add_enabled(self.pending.is_none() && self.turn.is_none(), egui::Button::new("Update and restart")).clicked()
                {
                    let update = self.available_update.take();
                    self.transfer_update(ctx, update);
                }
            });
            if !self.update_status.is_empty() { ui.label(&self.update_status); }
        });
        if let Some(draft) = &mut self.config {
            card(ui, |ui| {
                ui.strong("Permissions");
                let mut changed = false;
                for (key, label) in [("allow_command_agents", "Allow command-line AIs"), ("allow_external_api", "Allow API providers"),
                    ("allow_mcp_servers", "Allow MCP servers"), ("allow_mcp_calls", "Allow MCP calls")] {
                    let mut on = draft["autonomy"][key].as_bool().unwrap_or(false);
                    if ui.checkbox(&mut on, label).changed() {
                        draft["autonomy"][key] = json!(on);
                        changed = true;
                    }
                }
                if changed {
                    self.config_text = serde_json::to_string_pretty(draft).unwrap_or_default();
                    ui.label(egui::RichText::new("Press Save below to keep these.").color(MUTED));
                }
            });
        }
        let replying = self.replying();
        let mut save_advanced = None;
        if let Some(draft) = &mut self.config {
            card(ui, |ui| {
                ui.strong("Code optimization");
                ui.horizontal(|ui| {
                    ui.hyperlink_to("PonyTail V5", "https://github.com/dietrichgebert/ponytail");
                    let mut on = draft["team"]["ponytail"].as_bool().unwrap_or(true);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let label = if on { "On" } else { "Off" };
                        if ui.add_enabled(!replying, egui::Button::new(label).selected(on)
                            .corner_radius(14).min_size(egui::vec2(58.0, 26.0))).clicked() {
                            on = !on;
                            if !draft["team"].is_object() { draft["team"] = json!({}); }
                            draft["team"]["ponytail"] = json!(on);
                            self.config_text = serde_json::to_string_pretty(draft).unwrap_or_default();
                            save_advanced = Some(draft.clone());
                        }
                    });
                });
                ui.label(egui::RichText::new("Keep changes small and reuse existing code. Applies to coders, planners and reviewers.").small().color(MUTED));
                ui.collapsing("Ponytail license", |ui| {
                    ui.label(include_str!("../../third-party/ponytail/LICENSE"));
                });
            });
            card(ui, |ui| {
                ui.strong("Parallel development");
                let mut isolate = draft["git_worktrees"].as_bool().unwrap_or(false);
                if ui.add_enabled(!replying, egui::Checkbox::new(&mut isolate, "Isolate CLI developers in Git worktrees")).changed() {
                    draft["git_worktrees"] = json!(isolate);
                    self.config_text = serde_json::to_string_pretty(draft).unwrap_or_default();
                    save_advanced = Some(draft.clone());
                }
                ui.label(egui::RichText::new("Requires a clean repository. Worker checkouts stay in .hive/worktrees for inspection.").small().color(MUTED));
            });
            card(ui, |ui| {
                ui.strong("Usage limits");
                ui.label(egui::RichText::new("Stop using an AI once its account has used this much.").color(MUTED));
                let mut changed = false;
                for (key, label, usual) in [("weekly", "Weekly limit", 85), ("short", "5-hour limit", 90)] {
                    ui.horizontal(|ui| {
                        let mut on = draft["limits"][key].is_u64();
                        let mut percent = draft["limits"][key].as_u64().unwrap_or(usual);
                        let toggled = ui.checkbox(&mut on, label).changed();
                        let moved = ui.add_enabled(on, egui::DragValue::new(&mut percent).range(1..=100).suffix("%")).changed();
                        if toggled || moved {
                            if !draft["limits"].is_object() { draft["limits"] = json!({}); }
                            draft["limits"][key] = if on { json!(percent) } else { Value::Null };
                            changed = true;
                        }
                    });
                }
                ui.label(egui::RichText::new("The next AI with the same role takes over. If there is none, you are asked first.").color(MUTED).small());
                if changed { self.config_text = serde_json::to_string_pretty(draft).unwrap_or_default(); }
                if ui.add_enabled(!replying, egui::Button::new("Save limits")).clicked() { save_advanced = Some(draft.clone()); }
            });
        }
        if let Some(config) = save_advanced {
            let path = self.path("config");
            self.start(ctx, "config_saved", Method::PUT, path, Some(config));
        }
        egui::CollapsingHeader::new("Edit hive.json").show(ui, |ui| {
            ui.add(egui::TextEdit::multiline(&mut self.config_text).code_editor().desired_width(f32::INFINITY).desired_rows(18));
        });
        ui.horizontal(|ui| {
            if ui.button("Reload").clicked() { self.get(ctx, "config", "config"); }
            if ui.add_enabled(!replying, primary("Save")).clicked() {
                match serde_json::from_str::<Value>(&self.config_text) {
                    Ok(value) => {
                        let path = self.path("config");
                        self.start(ctx, "config_saved", Method::PUT, path, Some(value));
                    }
                    Err(error) => self.report(error),
                }
            }
        });
        if !self.notice.is_empty() { ui.label(egui::RichText::new(&self.notice).color(GOOD)); }
    }
}

#[cfg(test)]
mod account_tests {
    use super::*;

    #[test]
    fn the_sign_in_line_says_who_or_that_nobody_is() {
        let line = |entry: Value| signed_in(&entry).0;
        assert_eq!(line(json!({"state": "in", "email": "sa•••@e•••.org", "plan": "max"})),
            "Signed in as sa•••@e•••.org  ·  Max plan");
        assert_eq!(line(json!({"state": "in", "account": "work", "plan": "API key"})), "work account: Signed in  ·  API key");
        assert_eq!(line(json!({"state": "out"})), "Not signed in");
        assert!(line(json!({"state": "unknown", "tool": "gemini"})).contains("does not say"));
        assert!(line(json!({"state": "unknown", "tool": "codex"})).starts_with("Could not check"));
    }
}

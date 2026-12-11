//! Connection, connectors, tools, project instructions, memory and advanced settings.

use super::providers::Kind;
use super::theme::*;
use super::{App, Page};
use anyhow::{bail, Context, Result};
use eframe::egui;
use reqwest::Method;
use serde_json::{json, Value};

impl App {
    pub(super) fn connectors_page(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.heading("AI Connectors");
        ui.label("Install and sign in as the OS user running Hive-Mind's server. For a remote workspace, do this on the server.");
        ui.label("The official tools manage their own sign-in. Hive-Mind runs them to send prompts and read replies.");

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
                ui.label(description);
                if !login.is_empty() { ui.hyperlink_to("Official setup guide", docs); }
                for command in [login, status].into_iter().filter(|command| !command.is_empty()) {
                    ui.horizontal_wrapped(|ui| {
                        ui.monospace(command);
                        if ui.button("Copy command").clicked() {
                            ctx.copy_text(command.to_owned());
                        }
                    });
                }
                if ui.button("Set up in Hive-Mind").clicked() {
                    set_up = Some(kind);
                }
            });
        }
        if let Some(Some(kind)) = set_up {
            self.open_page(ctx, Page::Providers);
            self.provider_form = Some(self.new_form(kind));
        }
    }

    pub(super) fn tools_page(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.heading("Tools & MCP");
        if ui.button("Discover tools").clicked() {
            self.get(ctx, "tools", "tools");
        }
        field(ui, "Configured MCP server");
        ui.text_edit_singleline(&mut self.mcp_server);
        field(ui, "Tool name (leave blank to list tools)");
        ui.text_edit_singleline(&mut self.mcp_tool);
        field(ui, "Arguments");
        ui.text_edit_multiline(&mut self.mcp_args);
        ui.checkbox(&mut self.mcp_approved, "Approve MCP operation");
        if ui.add_enabled(!self.mcp_server.trim().is_empty(), egui::Button::new("Invoke")).clicked() {
            match serde_json::from_str::<Value>(&self.mcp_args) {
                Ok(arguments) => {
                    let tool = (!self.mcp_tool.trim().is_empty()).then(|| self.mcp_tool.trim());
                    let request = json!({"server": self.mcp_server.trim(), "tool": tool, "arguments": arguments, "approved": self.mcp_approved});
                    self.output.clear();
                    self.mcp_approved = false;
                    let path = self.path("mcp");
                    self.start(ctx, "mcp", Method::POST, path, Some(request));
                }
                Err(error) => self.report(error),
            }
        }
        self.show_output(ui);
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
        ui.label(egui::RichText::new("Notes in this vault are available to your assistants as project context.").color(MUTED));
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
        ui.heading("Advanced");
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
            ui.label(&self.update_status);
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
        egui::CollapsingHeader::new("Edit hive.json").show(ui, |ui| {
            ui.add(egui::TextEdit::multiline(&mut self.config_text).code_editor().desired_width(f32::INFINITY).desired_rows(18));
        });
        let replying = self.replying();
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

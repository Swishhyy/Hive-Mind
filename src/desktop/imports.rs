//! Local preview. Only the item explicitly approved is sent to the project server.
use super::{App, Page, theme::*};
mod archive;
use anyhow::{bail, Context, Result};
use eframe::egui;
use reqwest::Method;
use serde_json::{Value, json};
use std::{fs, path::Path};

const PROMPT: &str = r#"Prepare a portable handoff for Hive-Mind from the project information you can actually access. Output only /hive-import followed by one JSON object like this:
{"skills":[{"name":"project-context","body":"Compact Markdown covering goals, decisions, conventions, tests and unfinished work"}],"mcpServers":{}}
Include other reusable skills as name/body pairs only if I own or may share them. Names use letters, digits, hyphens or underscores. For known MCP servers include only command and args OR a plain url, keyed by name. Leave unavailable information out. Never include credentials, headers, tokens, secrets, private messages, environment values, hooks or machine-specific paths. Do not install or run anything."#;

#[derive(Default)]
pub(super) struct Import {
    pub(super) open: bool,
    draft: String,
    repo: String,
    pending: Option<std::sync::mpsc::Receiver<Result<Vec<Value>>>>,
    items: Vec<String>,
    notice: String,
}

fn read(path: &Path) -> Result<String> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.len() > 1_000_000 { bail!("Choose a regular file under 1 MB"); }
    Ok(fs::read_to_string(path)?)
}

fn from_toml(raw: &str) -> Result<Value> {
    let doc = raw.parse::<toml_edit::DocumentMut>().map_err(|_| anyhow::anyhow!("Invalid TOML"))?;
    let servers = doc.get("mcp_servers").and_then(|v| v.as_table_like()).context("No mcp_servers table")?;
    let mut result = json!({"mcpServers":{}});
    for (name, item) in servers.iter() {
        let Some(table) = item.as_table_like() else { continue };
        if table.get("enabled").and_then(|v| v.as_bool()) == Some(false) { continue; }
        let mut entry = json!({});
        for key in ["command", "url"] {
            if let Some(value) = table.get(key).and_then(|v| v.as_str()) { entry[key] = json!(value); }
        }
        if let Some(args) = table.get("args").and_then(|v| v.as_array()) {
            entry["args"] = json!(args.iter().map(|v| v.as_str().context("Use string arguments")).collect::<Result<Vec<_>>>()?);
        }
        result["mcpServers"][name] = entry;
    }
    Ok(result)
}

fn portable(value: &Value) -> Result<Vec<Value>> {
    let mut items = Vec::new();
    for skill in value["skills"].as_array().into_iter().flatten() {
        if let (Some(name), Some(body)) = (skill["name"].as_str(), skill["body"].as_str()) {
            items.push(json!({"kind":"skill","name":name,"body":body}));
        }
    }
    let servers = ["mcpServers","mcp_servers","servers"].iter().find_map(|k| value[*k].as_object())
        .or_else(|| value.as_object().filter(|map| !map.is_empty() && map.values().all(|item|
            item["command"].is_string() || item["url"].is_string() || item["httpUrl"].is_string())));
    if let Some(servers) = servers {
        for (name, server) in servers {
            if server["disabled"] == true || server["enabled"] == false { continue; }
            if let Some(url) = server["url"].as_str().or(server["httpUrl"].as_str()) {
                let Ok(address) = reqwest::Url::parse(url) else { continue };
                if address.query().is_some() || address.fragment().is_some() || !address.username().is_empty()
                    || address.password().is_some() || !matches!(address.scheme(), "http" | "https") { continue; }
                items.push(json!({"kind":"mcp","name":name,"url":url}));
            } else if let Some(cmd) = server["command"].as_str() {
                let args = server.get("args").cloned().unwrap_or(json!([]));
                items.push(json!({"kind":"mcp","name":name,"command":cmd,"args":args}));
            }
        }
    }
    if items.is_empty() { bail!("No portable skills or supported MCP definitions found"); }
    Ok(items)
}

fn scan(path: &Path) -> Result<Vec<Value>> {
    if path.is_file() {
        if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")) { return archive::local(path); }
        let raw = read(path)?;
        return match path.extension().and_then(|s| s.to_str()) {
            Some("toml") => portable(&from_toml(&raw)?),
            Some("md") => {
                let name = if path.ends_with("SKILL.md") { path.parent().and_then(Path::file_name) } else { path.file_stem() };
                Ok(vec![json!({"kind":"skill","name":name.and_then(|n| n.to_str()).unwrap_or("imported"),"body":raw})])
            }
            _ => portable(&serde_json::from_str(&raw).context("Expected JSON, TOML or Markdown")?),
        };
    }
    let mut found = Vec::new();
    for name in ["SKILL.md", ".mcp.json", "mcp.json", "mcp_config.json", "settings.json", "config.toml", "config.json"] {
        let file = path.join(name);
        if file.is_file() {
            if let Ok(items) = scan(&file) { found.extend(items); }
        }
    }
    let nested = path.join("skills");
    let root = if nested.is_dir() { nested.as_path() } else { path };
    if fs::symlink_metadata(root)?.is_dir() {
        for entry in fs::read_dir(root)?.take(256).flatten() {
            if !entry.file_type()?.is_dir() { continue; }
            let file = entry.path().join("SKILL.md");
            if file.is_file() {
                if let Ok(items) = scan(&file) { found.extend(items); }
            }
            if found.len() >= 64 { break; }
        }
    }
    if found.is_empty() { bail!("No portable entries found. Choose the skills directory or an MCP configuration file."); }
    Ok(found)
}

impl Import {
    fn preview(&mut self, result: Result<Vec<Value>>) {
        self.items.clear();
        self.notice = match result {
            Ok(items) => {
                self.items = items.iter().take(64).map(|item| serde_json::to_string_pretty(item).unwrap()).collect();
                format!("{} entries shown (up to 64). Review each before installing.", self.items.len())
            }
            Err(e) => e.to_string(),
        };
    }

    fn paste(&mut self) {
        self.pending = None;
        let text = self.draft.trim().trim_start_matches("```json").trim_start_matches("```")
            .trim().trim_start_matches("/hive-import").trim().trim_end_matches("```").trim();
        let result = serde_json::from_str(text).context("Paste the JSON handoff from your AI").and_then(|v| portable(&v));
        if result.is_ok() { self.draft.clear(); }
        self.preview(result);
    }
}

impl App {
    pub(super) fn review_import(&mut self, ctx: &egui::Context) -> bool {
        let text = self.input.trim_start().trim_start_matches("```json").trim_start_matches("```").trim_start();
        if !text.starts_with("/hive-import") { return false; }
        self.importer.pending = None;
        self.importer.open = true;
        self.importer.draft = std::mem::take(&mut self.input);
        self.importer.paste();
        self.open_page(ctx, Page::Advanced);
        true
    }

    pub(super) fn plugins_page(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.heading("Plugins");
        ui.label("Install portable components in this workspace. Provider apps and their settings stay unchanged.");
        card(ui, |ui| self.import_panel(ui, ctx));
        card(ui, |ui| {
            ui.strong("Workspace components");
            let skills: Vec<_> = self.skills.iter().filter(|s| s["built_in"] != true)
                .filter_map(|s| s["id"].as_str()).collect();
            ui.label(if skills.is_empty() { "No custom skills yet".into() } else { skills.join(" · ") });
            if ui.button("Manage skills").clicked() { self.open_page(ctx, Page::Skills); }
            if let Some(servers) = self.config.as_ref().and_then(|v| v["mcp_servers"].as_object()) {
                for name in servers.keys() { ui.label(format!("MCP · {name}")); }
            }
            if ui.button("Manage MCP connections").clicked() { self.open_page(ctx, Page::Tools); }
        });
    }

    pub(super) fn import_panel(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let ready = !self.replying() && self.pending.is_none() && !self.project.is_empty();
        let form = &mut self.importer;
        let mut selected = None;
        if let Some(rx) = &form.pending {
            match rx.try_recv() {
                Ok(result) => { form.pending = None; form.preview(result); }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    form.pending = None;
                    form.notice = "Download stopped".into();
                }
                Err(_) => ctx.request_repaint_after(std::time::Duration::from_millis(250)),
            }
        }
        let mut header = egui::CollapsingHeader::new("Import from AI platforms");
        if std::mem::take(&mut form.open) { header = header.open(Some(true)); }
        header.show(ui, |ui| {
            ui.label("Claude Code, Codex, Gemini / Antigravity and Grok Build");
            if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
                ui.horizontal_wrapped(|ui| {
                    for (name, dir) in [("Claude", ".claude"), ("Codex", ".codex"), ("Gemini", ".gemini"), ("Grok", ".grok")] {
                        let path = Path::new(&home).join(dir);
                        if path.is_dir() && ui.small_button(format!("Scan {name}")).on_hover_text(path.display().to_string()).clicked() {
                            form.pending = None;
                            form.preview(scan(&path));
                        }
                    }
                });
            }
            ui.label("Choose a plugin folder, a skills folder, Markdown, JSON or Codex config.toml. Scripts, hooks, headers and environment settings are excluded.");
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut form.repo).hint_text("https://github.com/owner/plugin"));
                if ui.add_enabled(form.pending.is_none(), egui::Button::new("Preview GitHub")).clicked() {
                    let (tx, rx) = std::sync::mpsc::channel();
                    form.pending = Some(rx);
                    form.items.clear();
                    form.notice = "Reading public repository…".into();
                    let url = form.repo.clone();
                    Self::runtime().spawn(async move {
                        let result = archive::download(url).await.and_then(archive::unpack);
                        let _ = tx.send(result);
                    });
                }
            });
            ui.horizontal_wrapped(|ui| {
                if ui.button("Choose folder").clicked() {
                    form.pending = None;
                    if let Some(path) = rfd::FileDialog::new().pick_folder() { form.preview(scan(&path)); }
                }
                if ui.button("Choose file or ZIP").clicked() {
                    form.pending = None;
                    if let Some(path) = rfd::FileDialog::new().add_filter("Skills and MCP", &["md","json","toml","zip"]).pick_file() { form.preview(scan(&path)); }
                }
                if ui.button("Copy handoff prompt").clicked() {
                    ctx.copy_text(PROMPT.to_owned());
                    form.notice = "Paste into your previous chat, then bring the reply back here or to Hive-Mind chat.".into();
                }
            });
            ui.add(egui::TextEdit::multiline(&mut form.draft).hint_text("Paste a handoff here").desired_rows(3).desired_width(f32::INFINITY));
            ui.horizontal(|ui| {
                if ui.button("Preview").clicked() { form.paste(); }
                if ui.button("Clear").clicked() { *form = Import::default(); }
            });
            ui.label(&form.notice);
            if !form.items.is_empty() {
                ui.label(egui::RichText::new("Check text and arguments for secrets. Only install trusted items. MCP commands can run when connected.").color(HONEY));
                ui.label(format!("Destination: {} on {}", self.project, if self.client_only { "connected server" } else { "this workspace" }));
            }
            for (index, raw) in form.items.iter_mut().enumerate() {
                let name = serde_json::from_str::<Value>(raw).unwrap_or_default();
                let label = format!("{} · {}", name["kind"].as_str().unwrap_or("Edit"), name["name"].as_str().unwrap_or("Invalid JSON"));
                egui::CollapsingHeader::new(label).id_salt(("import", index)).show(ui, |ui| {
                    ui.add(egui::TextEdit::multiline(raw).code_editor().desired_width(f32::INFINITY));
                    if ui.add_enabled(ready && name.is_object(), egui::Button::new("Install in Hive-Mind")).clicked() { selected = Some(name); }
                });
            }
        });
        if let Some(item) = selected {
            self.start(ctx, "platform_import", Method::POST, self.path("imports"), Some(item));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn flat_mcp_files_and_pasted_context_are_portable() {
        let items = portable(&json!({"docs":{"command":"docs"},"old":{"command":"old","disabled":true}})).unwrap();
        assert_eq!(items.len(), 1);
        let mut form = Import::default();
        form.draft = r#"/hive-import {"skills":[{"name":"project-context","body":"Run tests"}]}"#.into();
        form.paste();
        assert_eq!(form.items.len(), 1);
        assert!(form.draft.is_empty());
    }

    #[test]
    fn import_only_picks_portable_configuration() {
        let v = from_toml("[mcp_servers.docs]\ncommand='docs'\nargs=['read']\nenv={TOKEN='private'}").unwrap();
        let items = portable(&v).unwrap();
        assert_eq!(items[0]["args"][0], "read");
        assert!(!items[0].to_string().contains("private"));
        let v = json!({"mcpServers":{"x":{"httpUrl":"https://example.org/mcp","headers":{"Authorization":"private"}}}});
        assert!(!portable(&v).unwrap()[0].to_string().contains("private"));
        assert!(portable(&json!({"mcpServers":{"x":{"url":"https://example.org/?token=private"}}})).is_err());
    }
}

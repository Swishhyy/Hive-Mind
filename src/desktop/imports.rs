//! Local preview. Only the item explicitly approved is sent to the project server.
use super::{App, Page, theme::*};
mod archive;
use anyhow::{bail, Context, Result};
use eframe::egui;
use reqwest::Method;
use serde_json::{Value, json};
use std::{collections::HashSet, fs, path::Path};

const PROMPT: &str = r#"Prepare a portable handoff for Hive-Mind from the project information you can actually access. Output only /hive-import followed by one JSON object like this:
{"skills":[{"name":"project-context","body":"Compact Markdown covering goals, decisions, conventions, tests and unfinished work"}],"mcpServers":{}}
Include other reusable skills as name/body pairs only if I own or may share them. Names use letters, digits, hyphens or underscores. For known MCP servers include only command and args OR a plain url, keyed by name. Leave unavailable information out. Never include credentials, headers, tokens, secrets, private messages, environment values, hooks or machine-specific paths. Do not install or run anything."#;

#[derive(Default)]
pub(super) struct Import {
    pub(super) open: bool,
    draft: String,
    repo: String,
    pending: Option<std::sync::mpsc::Receiver<Result<Found>>>,
    items: Vec<String>,
    notes: Vec<String>,
    notice: String,
    /// Where the previewed entries came from: source, revision and license.
    from: [String; 3],
}

/// What a source offered, and what was left out of it and why.
#[derive(Default)]
struct Found {
    items: Vec<Value>,
    notes: Vec<String>,
    source: String,
    revision: String,
    license: String,
}

fn is_license(path: &Path) -> bool {
    path.file_stem().and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("license") || name.eq_ignore_ascii_case("copying"))
}

/// A license file's heading says which license it is.
fn first_line(text: &str) -> String {
    text.lines().map(|line| line.trim_matches(['#', ' ', '\t'])).find(|line| !line.is_empty())
        .unwrap_or_default().chars().take(80).collect()
}

const FILE_MAX: u64 = 1_000_000;
const SHOWN: usize = 64;
const LEFT_OUT: [&str; 7] = ["env", "env_vars", "headers", "http_headers", "env_http_headers", "bearer_token_env_var", "cwd"];
const ADDRESS: [&str; 3] = ["serverUrl", "httpUrl", "url"];

fn read(path: &Path, max: u64) -> Result<String> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.len() > max { bail!("Choose a regular file under {} MB", max / 1_000_000); }
    Ok(fs::read_to_string(path)?)
}

/// Codex and Grok tables, in the JSON shape the rest of the importer reads.
fn from_toml(raw: &str) -> Result<Value> {
    let doc = raw.parse::<toml_edit::DocumentMut>().map_err(|_| anyhow::anyhow!("Invalid TOML"))?;
    let mut result = json!({});
    let Some(servers) = doc.get("mcp_servers").and_then(|v| v.as_table_like()) else { return Ok(result) };
    for (name, item) in servers.iter() {
        let Some(table) = item.as_table_like() else { continue };
        let mut entry = json!({});
        for key in ["command", "url"] {
            if let Some(value) = table.get(key).and_then(|v| v.as_str()) { entry[key] = json!(value); }
        }
        if let Some(args) = table.get("args").and_then(|v| v.as_array()) {
            entry["args"] = args.iter().map(|v| v.as_str().map_or(Value::Null, |s| json!(s))).collect();
        }
        if table.get("enabled").and_then(|v| v.as_bool()) == Some(false) { entry["enabled"] = json!(false); }
        // Only that these exist is passed on, so the note can say they were left out.
        for key in LEFT_OUT {
            if table.get(key).is_some() { entry[key] = json!(true); }
        }
        result["mcpServers"][name] = entry;
    }
    Ok(result)
}

fn looks_secret(arg: &str) -> bool {
    let arg = arg.to_ascii_lowercase();
    ["token", "secret", "password", "apikey", "api_key", "api-key", "bearer "].iter().any(|word| arg.contains(word))
        || ["sk-", "ghp_", "github_pat_"].iter().any(|start| arg.starts_with(start))
}

/// `gemini`: in Gemini's settings.json a plain `url` means the older SSE transport.
fn portable(value: &Value, gemini: bool, found: &mut Found) {
    for skill in value["skills"].as_array().into_iter().flatten() {
        match (skill["name"].as_str(), skill["body"].as_str()) {
            (Some(name), Some(body)) => found.items.push(json!({"kind":"skill","name":name,"body":body})),
            _ => found.notes.push("A skill without a name and body was skipped".into()),
        }
    }
    let servers = ["mcpServers","mcp_servers","servers"].iter().find_map(|k| value[*k].as_object())
        // A bare map of servers. `type: command` is a status line or hook in a settings file, not a server.
        .or_else(|| value.as_object().filter(|map| !map.is_empty() && map.values().all(|item|
            item["type"] != "command" && (item["command"].is_string() || ADDRESS.iter().any(|k| item[*k].is_string())))));
    for (name, server) in servers.into_iter().flatten() {
        let excluded = value["mcp"]["excluded"].as_array().is_some_and(|list| list.iter().any(|v| v == name.as_str()));
        if excluded || server["disabled"] == true || server["enabled"] == false {
            found.notes.push(format!("{name}: disabled where it came from, not imported"));
            continue;
        }
        let item = if let Some(url) = ADDRESS.iter().find_map(|k| server[*k].as_str()) {
            let plain = reqwest::Url::parse(url).is_ok_and(|a| a.query().is_none() && a.fragment().is_none()
                && a.username().is_empty() && a.password().is_none() && matches!(a.scheme(), "http" | "https"));
            if !plain {
                found.notes.push(format!("{name}: not a plain http(s) address (it may carry credentials), not imported"));
                continue;
            }
            let mut item = json!({"kind":"mcp","name":name,"url":url});
            if server["type"] == "sse" || (gemini && server["type"].is_null() && server["url"].is_string() && server["httpUrl"].is_null()) {
                item["sse"] = json!(true);
            }
            item
        } else if let Some(command) = server["command"].as_str() {
            let args = server.get("args").cloned().unwrap_or(json!([]));
            let Some(list) = args.as_array().filter(|list| list.iter().all(Value::is_string)) else {
                found.notes.push(format!("{name}: arguments must be a list of text, not imported"));
                continue;
            };
            if list.iter().filter_map(Value::as_str).any(looks_secret) {
                found.notes.push(format!("{name}: an argument looks like a secret. Remove it before installing"));
            }
            json!({"kind":"mcp","name":name,"command":command,"args":args})
        } else {
            found.notes.push(format!("{name}: no command or address, not imported"));
            continue;
        };
        if LEFT_OUT.iter().any(|k| !server[*k].is_null()) {
            found.notes.push(format!("{name}: environment, header and folder settings were left out. Set them under Tools & MCP"));
        }
        found.items.push(item);
    }
}

/// One text file, whether it came from disk or an archive.
fn parse(path: &Path, raw: &str, found: &mut Found) -> Result<()> {
    let is = |ext: &str| path.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext));
    let leaf = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let folder = path.parent().and_then(Path::file_name).and_then(|n| n.to_str());
    if is("md") {
        let name = if leaf.eq_ignore_ascii_case("SKILL.md") { folder } else { path.file_stem().and_then(|n| n.to_str()) };
        found.items.push(json!({"kind":"skill","name":name.unwrap_or("imported"),"body":raw}));
    } else if is("toml") {
        portable(&from_toml(raw)?, false, found);
    } else if is("json") {
        let value = serde_json::from_str(raw).context("Invalid JSON")?;
        portable(&value, leaf == "settings.json" && folder == Some(".gemini"), found);
    } else {
        bail!("Expected JSON, TOML or Markdown");
    }
    Ok(())
}

/// Reads one file found in a folder. A bad one is reported and the rest carry on.
fn add(base: &Path, file: &Path, max: u64, found: &mut Found) -> Option<String> {
    if !file.is_file() { return None; }
    read(file, max).and_then(|raw| { parse(file, &raw, found)?; Ok(raw) })
        .map_err(|error| found.notes.push(format!("{}: {error}", file.strip_prefix(base).unwrap_or(file).display())))
        .ok()
}

fn folder(path: &Path, found: &mut Found) -> Result<()> {
    for name in ["SKILL.md", ".mcp.json", "mcp.json", "mcp_config.json", "config/mcp_config.json",
        "settings.json", "config.toml", "config.json"] {
        add(path, &path.join(name), FILE_MAX, found);
    }
    for name in ["hooks", "commands", "agents"] {
        if path.join(name).is_dir() { found.notes.push(format!("{name}/ is not imported: only skills and MCP definitions are")); }
    }
    if path.join("SKILL.md").is_file() && fs::read_dir(path)?.count() > 1 {
        found.notes.push("Only SKILL.md is installed. The skill's other files are left out".into());
    }
    let nested = path.join("skills");
    let root = if nested.is_dir() { nested.as_path() } else { path };
    for (index, entry) in fs::read_dir(root)?.flatten().enumerate() {
        if index == 256 { found.notes.push("Only the first 256 skill folders were read".into()); break; }
        let file = entry.path().join("SKILL.md");
        if !file.is_file() { continue; }
        let name = entry.file_name().to_string_lossy().into_owned();
        if !entry.file_type()?.is_dir() {
            found.notes.push(format!("{name}: linked folder, not followed. Choose it directly"));
            continue;
        }
        add(path, &file, FILE_MAX, found);
        if fs::read_dir(entry.path())?.count() > 1 {
            found.notes.push(format!("{name}: only SKILL.md is installed, its other files are left out"));
        }
    }
    Ok(())
}

fn scan(path: &Path) -> Result<Found> {
    // Only the name is kept: the rest of the path belongs to this computer.
    let source = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    if path.is_file() && path.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")) {
        return archive::local(path).map(|found| Found { source, ..found });
    }
    let mut found = Found { source, ..Default::default() };
    if path.is_file() { parse(path, &read(path, FILE_MAX)?, &mut found)?; }
    else {
        folder(path, &mut found)?;
        found.license = ["LICENSE", "LICENSE.md", "LICENSE.txt", "COPYING"].iter()
            .find_map(|name| read(&path.join(name), FILE_MAX).ok()).map(|text| first_line(&text)).unwrap_or_default();
    }
    Ok(found)
}

/// Where each tool keeps user-wide skills and servers, relative to the home folder.
const PROFILES: [(&str, &[&str]); 4] = [
    ("Claude", &[".claude", ".claude.json"]),
    ("Codex", &[".codex", ".agents"]),
    ("Gemini", &[".gemini", ".agents"]),
    ("Grok", &[".grok", ".agents"]),
];

fn profile(home: &Path, places: &[&str]) -> Result<Found> {
    let mut found = Found::default();
    for place in places {
        let path = home.join(place);
        if path.is_dir() { folder(&path, &mut found)?; continue; }
        // Claude's file also holds history, so it can be far larger than a settings file.
        let value: Value = add(home, &path, 16 * FILE_MAX, &mut found)
            .and_then(|raw| serde_json::from_str(&raw).ok()).unwrap_or_default();
        if value["projects"].as_object().into_iter().flatten()
            .any(|(_, project)| project["mcpServers"].as_object().is_some_and(|m| !m.is_empty())) {
            found.notes.push("Claude servers added for a single project are not imported. Paste them or choose that project's .mcp.json".into());
        }
    }
    Ok(found)
}

/// Strips the opening of a Markdown code fence.
fn unfence(text: &str) -> &str {
    let text = text.trim_start();
    match text.strip_prefix("```") {
        Some(rest) => rest.split_once(['\n', ' ']).map_or(rest, |(_, body)| body).trim_start(),
        None => text,
    }
}

/// What follows `/hive-import`, wherever an AI's reply put it. Anything found here must not reach a model.
fn envelope(text: &str) -> Option<&str> {
    unfence(text).strip_prefix("/hive-import").or_else(|| text.match_indices("/hive-import")
        .map(|(at, marker)| &text[at + marker.len()..])
        // The marker may be written as code, bold or a label.
        .find(|rest| unfence(rest.trim_start_matches(['`', '*', ':'])).starts_with('{')))
}

/// Skill names are folders, which Windows treats as the same in any case.
fn key(item: &Value) -> String {
    let name = item["name"].as_str().unwrap_or("");
    match item["kind"].as_str() {
        Some("skill") => format!("skill/{}", name.to_ascii_lowercase()),
        _ => format!("mcp/{name}"),
    }
}

/// The text the server would keep for this entry, to compare with what is installed.
fn installable(item: &Value) -> String {
    if item["kind"] == "skill" { return item["body"].as_str().unwrap_or_default().to_owned(); }
    let url = item["url"].as_str();
    serde_json::to_string_pretty(&json!({"program": item["command"].as_str().unwrap_or_default(),
        "args": item.get("args").cloned().unwrap_or_else(|| json!([])), "url": url,
        "sse": item["sse"] == true && url.is_some()})).unwrap_or_default()
}

/// What an update would change: '-' goes, '+' arrives and ' ' stays.
fn diff<'a>(old: &'a str, new: &'a str) -> Vec<(char, &'a str)> {
    let (old, new): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let same_start = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let same_end = old[same_start..].iter().rev().zip(new[same_start..].iter().rev()).take_while(|(a, b)| a == b).count();
    let (a, b) = (&old[same_start..old.len() - same_end], &new[same_start..new.len() - same_end]);
    let mut lines: Vec<(char, &str)> = old[..same_start].iter().rev().take(2).rev().map(|line| (' ', *line)).collect();
    if a.len().saturating_mul(b.len()) > 4_000_000 {
        lines.extend(a.iter().map(|line| ('-', *line)).chain(b.iter().map(|line| ('+', *line))));
    } else {
        // Longest common run of lines, filled from the end so it can be walked from the start.
        let mut kept = vec![0u32; (a.len() + 1) * (b.len() + 1)];
        let at = |i: usize, j: usize| i * (b.len() + 1) + j;
        for i in (0..a.len()).rev() {
            for j in (0..b.len()).rev() {
                kept[at(i, j)] = if a[i] == b[j] { kept[at(i + 1, j + 1)] + 1 }
                    else { kept[at(i + 1, j)].max(kept[at(i, j + 1)]) };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < a.len() || j < b.len() {
            if i < a.len() && j < b.len() && a[i] == b[j] { lines.push((' ', a[i])); i += 1; j += 1; }
            else if i < a.len() && (j == b.len() || kept[at(i + 1, j)] >= kept[at(i, j + 1)]) { lines.push(('-', a[i])); i += 1; }
            else { lines.push(('+', b[j])); j += 1; }
        }
    }
    lines.extend(old[old.len() - same_end..].iter().take(2).map(|line| (' ', *line)));
    lines
}

/// Why the server would refuse this entry, checked against the text as edited.
fn problem(item: &Value, taken: &HashSet<String>) -> Option<&'static str> {
    if !hive_mind::team::library::valid_id(item["name"].as_str().unwrap_or("")) {
        return Some("rename: 1–64 letters, digits, - or _");
    }
    taken.contains(&key(item)).then_some("name already in use")
}

impl Import {
    /// Reads away from the window, so a large or slow folder does not freeze it.
    fn load(&mut self, read: impl FnOnce() -> Result<Found> + Send + 'static) {
        let (tx, rx) = std::sync::mpsc::channel();
        self.pending = Some(rx);
        self.items.clear();
        self.notes.clear();
        self.notice = "Reading…".into();
        std::thread::spawn(move || { let _ = tx.send(read()); });
    }

    fn preview(&mut self, result: Result<Found>) {
        self.items.clear();
        self.notes.clear();
        self.notice = match result {
            Ok(found) => {
                let total = found.items.len();
                self.from = [found.source, found.revision, found.license];
                self.items = found.items.iter().take(SHOWN).map(|item| serde_json::to_string_pretty(item).unwrap()).collect();
                self.notes = found.notes;
                match total {
                    0 => "No portable skills or supported MCP definitions found".into(),
                    n if n > SHOWN => format!("Showing {SHOWN} of {n} entries. Choose a smaller folder for the rest."),
                    n => format!("{n} entries. Review each before installing."),
                }
            }
            Err(e) => e.to_string(),
        };
    }

    fn paste(&mut self) {
        self.pending = None;
        // Plain JSON is taken whole, even when a skill inside it mentions the command.
        let plain = unfence(&self.draft).starts_with('{');
        let text = envelope(&self.draft).filter(|_| !plain).unwrap_or(&self.draft);
        let json = &text[text.find('{').unwrap_or(0)..];
        let result = serde_json::Deserializer::from_str(json).into_iter::<Value>().next()
            .and_then(Result::ok).context("Paste the JSON handoff from your AI")
            .map(|value| {
                let mut found = Found { source: "pasted handoff".into(), ..Default::default() };
                portable(&value, false, &mut found);
                found
            });
        if result.as_ref().is_ok_and(|found| !found.items.is_empty()) { self.draft.clear(); }
        self.preview(result);
    }
}

impl App {
    pub(super) fn review_import(&mut self, ctx: &egui::Context) -> bool {
        if envelope(&self.input).is_none() { return false; }
        self.importer.pending = None;
        self.importer.open = true;
        self.importer.draft = std::mem::take(&mut self.input);
        self.importer.paste();
        self.open_page(ctx, Page::Plugins);
        true
    }

    pub(super) fn plugins_page(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.heading("Plugins");
        intro(ui, "Bring in skills and tool servers from other AI apps. Those apps and their settings stay unchanged.");
        card(ui, |ui| self.import_panel(ui, ctx));
        card(ui, |ui| {
            ui.strong("Workspace components");
            let skills: Vec<_> = self.skills.iter().filter(|s| s["built_in"] != true)
                .filter_map(|s| s["id"].as_str()).collect();
            ui.label(if skills.is_empty() { "No custom skills yet".into() } else { skills.join(" · ") });
            self.imported(ui, ctx);
            if ui.button("Manage skills").clicked() { self.open_page(ctx, Page::Skills); }
            if let Some(servers) = self.config.as_ref().and_then(|v| v["mcp_servers"].as_object()) {
                for name in servers.keys() { ui.label(format!("MCP · {name}")); }
            }
            if ui.button("Manage MCP connections").clicked() { self.open_page(ctx, Page::Tools); }
        });
    }

    /// What was imported, where from, and what can be done with it.
    fn imported(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if self.plugins.is_empty() { return; }
        let agents: Vec<String> = self.agents().into_iter().map(|(id, _)| id).collect();
        let ready = !self.replying();
        let mut wanted = None;
        for plugin in &self.plugins {
            let key = plugin["key"].as_str().unwrap_or_default();
            let Some((kind, name)) = key.split_once('/') else { continue };
            let off = plugin["off"] == true;
            let off_for: Vec<&str> = plugin["off_for"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            let switch = |off: bool, off_for: &[&str]| json!({"action":"switch","key":key,"off":off,"off_for":off_for});
            ui.separator();
            ui.strong(format!("{} · {name}", if kind == "mcp" { "MCP" } else { "Skill" }));
            let text = |field: &str, none: &'static str| plugin[field].as_str().filter(|v| !v.is_empty()).unwrap_or(none);
            ui.label(egui::RichText::new(format!("From {} · {} · {}", text("source", "an unnamed source"),
                text("revision", "?").chars().take(12).collect::<String>(), text("license", "license not stated")))
                .color(MUTED).small());
            match plugin["status"].as_str() {
                Some("edited") => { ui.colored_label(HONEY, "Changed since it was installed"); }
                Some("missing") => { ui.colored_label(HONEY, "No longer there"); }
                _ => {}
            }
            ui.add_enabled_ui(ready, |ui| ui.horizontal_wrapped(|ui| {
                if kind == "skill" {
                    let mut on = !off;
                    if ui.checkbox(&mut on, "On").changed() { wanted = Some(switch(!on, &off_for)); }
                    ui.menu_button("AIs that may use it", |ui| {
                        for agent in &agents {
                            let mut may = !off_for.contains(&agent.as_str());
                            if ui.checkbox(&mut may, agent).changed() {
                                let mut list: Vec<&str> = off_for.iter().copied().filter(|other| other != agent).collect();
                                if !may { list.push(agent); }
                                wanted = Some(switch(off, &list));
                            }
                        }
                    });
                }
                if plugin["previous"] == true && plugin["status"] == "ok" && ui.button("Roll back").clicked() {
                    wanted = Some(json!({"action":"rollback","key":key}));
                }
                ui.menu_button("Remove", |ui| {
                    if ui.button(format!("Remove {name}")).on_hover_text("A copy you changed is kept").clicked() {
                        wanted = Some(json!({"action":"remove","key":key}));
                        ui.close_menu();
                    }
                });
            }));
        }
        if !self.notice.is_empty() { ui.label(egui::RichText::new(&self.notice).color(GOOD)); }
        if let Some(change) = wanted {
            self.start(ctx, "plugin_changed", Method::POST, self.path("plugins"), Some(change));
        }
    }

    pub(super) fn import_panel(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let ready = !self.replying() && self.pending.is_none() && !self.project.is_empty();
        let mut taken: HashSet<String> = self.skills.iter().filter_map(|s| s["id"].as_str())
            .map(|name| key(&json!({"kind":"skill","name":name})))
            .chain(self.config.iter().filter_map(|c| c["mcp_servers"].as_object()).flat_map(|servers| servers.keys())
                .map(|name| key(&json!({"kind":"mcp","name":name}))))
            .collect();
        let plugins = &self.plugins;
        let form = &mut self.importer;
        let mut selected = None;
        if let Some(rx) = &form.pending {
            match rx.try_recv() {
                Ok(result) => { form.pending = None; form.preview(result); }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    form.pending = None;
                    form.notice = "Reading stopped".into();
                }
                Err(_) => ctx.request_repaint_after(std::time::Duration::from_millis(250)),
            }
        }
        let mut header = egui::CollapsingHeader::new("Import from AI platforms");
        if std::mem::take(&mut form.open) { header = header.open(Some(true)); }
        header.show(ui, |ui| {
            ui.label("Claude Code, Codex, Gemini / Antigravity and Grok Build");
            if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
                let home = Path::new(&home);
                ui.horizontal_wrapped(|ui| {
                    for (name, places) in PROFILES {
                        let paths: Vec<_> = places.iter().map(|place| home.join(place)).filter(|path| path.exists()).collect();
                        // .agents is shared, so it alone does not show that this tool is installed.
                        if !places.iter().any(|place| *place != ".agents" && home.join(place).exists()) { continue; }
                        let hover = paths.iter().map(|path| path.display().to_string()).collect::<Vec<_>>().join("\n");
                        if ui.small_button(format!("Scan {name}")).on_hover_text(hover).clicked() {
                            let (home, source) = (home.to_owned(), format!("{name} settings"));
                            form.load(move || profile(&home, places).map(|found| Found { source, ..found }));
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
                    form.notes.clear();
                    form.notice = "Reading public repository…".into();
                    let url = form.repo.trim().trim_end_matches('/').trim_end_matches(".git").to_owned();
                    Self::runtime().spawn(async move {
                        let result = archive::download(url.clone()).await.and_then(archive::unpack)
                            .map(|found| Found { source: url, ..found });
                        let _ = tx.send(result);
                    });
                }
            });
            ui.horizontal_wrapped(|ui| {
                if ui.button("Choose folder").clicked() {
                    if let Some(path) = rfd::FileDialog::new().pick_folder() { form.load(move || scan(&path)); }
                }
                if ui.button("Choose file or ZIP").clicked() {
                    if let Some(path) = rfd::FileDialog::new().add_filter("Skills and MCP", &["md","json","toml","zip"]).pick_file() { form.load(move || scan(&path)); }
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
            if !form.notes.is_empty() {
                egui::CollapsingHeader::new(format!("Left out or needs attention ({})", form.notes.len()))
                    .id_salt("import-notes").default_open(true).show(ui, |ui| {
                        egui::ScrollArea::vertical().id_salt("import-notes-list").max_height(140.0)
                            .show(ui, |ui| for note in &form.notes { ui.label(note); });
                    });
            }
            if !form.items.is_empty() {
                ui.label(egui::RichText::new("Check text and arguments for secrets. Only install trusted items. MCP commands can run when connected.").color(HONEY));
                ui.label(format!("Destination: {} on {}", self.project, if self.client_only { "connected server" } else { "this workspace" }));
            }
            for (index, raw) in form.items.iter_mut().enumerate() {
                let item = serde_json::from_str::<Value>(raw).unwrap_or_default();
                let mut label = format!("{} · {}", item["kind"].as_str().unwrap_or("Edit"), item["name"].as_str().unwrap_or("Invalid JSON"));
                if item["sse"] == true { label.push_str(" · SSE"); }
                let mut problem = item.is_object().then(|| problem(&item, &taken)).flatten();
                // The same source offering something it installed before is an update.
                let installed = plugins.iter().find(|plugin| plugin["source"] == form.from[0].as_str()
                    && plugin["key"].as_str().is_some_and(|other| other.eq_ignore_ascii_case(&key(&item))));
                let mut update = None;
                if let Some(plugin) = installed {
                    let old = plugin["current"].as_str().unwrap_or_default();
                    problem = match plugin["status"].as_str() {
                        Some("ok") if old == installable(&item) => Some("up to date"),
                        Some("ok") => { update = Some(old.to_owned()); Some("update available") }
                        _ => Some("you changed it, so it is not updated"),
                    };
                }
                match problem {
                    Some(problem) => label = format!("{label} — {problem}"),
                    None if item.is_object() => { taken.insert(key(&item)); }
                    None => {}
                }
                egui::CollapsingHeader::new(label).id_salt(("import", index)).show(ui, |ui| {
                    ui.add(egui::TextEdit::multiline(raw).code_editor().desired_width(f32::INFINITY));
                    if let Some(old) = &update {
                        ui.strong("What the update changes");
                        egui::ScrollArea::vertical().id_salt(("diff", index)).max_height(220.0).show(ui, |ui| {
                            let new = installable(&item);
                            for (mark, line) in diff(old, &new) {
                                let color = match mark { '-' => DANGER, '+' => GOOD, _ => MUTED };
                                ui.label(egui::RichText::new(format!("{mark} {line}")).color(color).monospace().small());
                            }
                        });
                    }
                    let allowed = ready && item.is_object() && (problem.is_none() || update.is_some());
                    let action = if update.is_some() { "Update" } else { "Install in Hive-Mind" };
                    if ui.add_enabled(allowed, egui::Button::new(action)).clicked() {
                        let [source, revision, license] = form.from.clone();
                        let mut chosen = item.clone();
                        (chosen["source"], chosen["revision"], chosen["license"]) = (json!(source), json!(revision), json!(license));
                        if update.is_some() { chosen["update"] = json!(true); }
                        selected = Some(chosen);
                    }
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

    fn found(value: Value) -> Found {
        let mut found = Found::default();
        portable(&value, false, &mut found);
        found
    }

    #[test]
    fn an_update_shows_what_changes() {
        assert_eq!(diff("a\nb\nc\nd", "a\nb\nC\nd\ne"),
            [(' ', "a"), (' ', "b"), ('-', "c"), ('+', "C"), (' ', "d"), ('+', "e")]);
        assert!(diff("same", "same").iter().all(|(mark, _)| *mark == ' '));
        let item = json!({"kind":"mcp","name":"docs","command":"docs"});
        assert!(installable(&item).contains("\"args\": []") && installable(&item).contains("\"url\": null"));
    }

    #[test]
    fn flat_mcp_files_and_pasted_context_are_portable() {
        let items = found(json!({"docs":{"command":"docs"},"old":{"command":"old","disabled":true}}));
        assert_eq!(items.items.len(), 1);
        assert!(items.notes[0].starts_with("old: disabled"));
        let mut form = Import::default();
        form.draft = r#"/hive-import {"skills":[{"name":"project-context","body":"Run tests"}]}"#.into();
        form.paste();
        assert_eq!(form.items.len(), 1);
        assert!(form.draft.is_empty());
    }

    #[test]
    fn a_handoff_is_recognised_however_the_reply_wraps_it() {
        let body = r#"{"skills":[{"name":"a","body":"Use /hive-import later"}]}"#;
        for text in [format!("/hive-import {body}"), format!("```json\n/hive-import\n{body}\n```"),
            format!("Here is your handoff:\n\n```text\n/hive-import {body}\n```\nAnything else?"),
            format!("Sure.\n/hive-import\n```json\n{body}\n```"), "/hive-import oops".into(),
            format!("Reply: `/hive-import`\n```json\n{body}\n```"), format!("**/hive-import**\n{body}"),
            format!("Paste this /hive-import:\n{body}")] {
            assert!(envelope(&text).is_some(), "{text}");
        }
        for text in ["What does /hive-import do?", PROMPT, "hello"] {
            assert!(envelope(text).is_none(), "{text}");
        }
        let mut form = Import::default();
        form.draft = format!("Here you go:\n```\n/hive-import {body}\n```\nDone.");
        form.paste();
        assert_eq!(form.items.len(), 1);
        form.draft = r#"{"skills":[{"name":"a","body":"Paste /hive-import {json} here"}]}"#.into();
        form.paste();
        assert_eq!(form.items.len(), 1);
        assert!(found(json!({"statusLine":{"type":"command","command":"status"}})).items.is_empty());
    }

    #[test]
    fn import_only_picks_portable_configuration() {
        let docs = found(from_toml("[mcp_servers.docs]\ncommand='docs'\nargs=['read']\nenv={TOKEN='private'}\n[mcp_servers.off]\ncommand='x'\nenabled=false").unwrap());
        assert_eq!(docs.items.len(), 1);
        assert_eq!(docs.items[0]["args"][0], "read");
        assert!(docs.notes.iter().any(|note| note.starts_with("docs: environment")));
        let headers = found(json!({"mcpServers":{"x":{"httpUrl":"https://example.org/mcp","headers":{"Authorization":"private"}}}}));
        let unsafe_url = found(json!({"mcpServers":{"x":{"url":"https://example.org/?token=private"}}}));
        let bad_args = found(json!({"mcpServers":{"x":{"command":"a","args":[1]}}}));
        assert!(unsafe_url.items.is_empty() && bad_args.items.is_empty());
        for part in [&docs, &headers, &unsafe_url] {
            assert!(!format!("{:?}{:?}", part.items, part.notes).contains("private"));
        }
        let secret = found(json!({"mcpServers":{"x":{"command":"a","args":["--api-key=abc123"]}}}));
        assert!(secret.notes[0].contains("looks like a secret") && !secret.notes[0].contains("abc123"));
    }

    #[test]
    fn each_tools_remote_keys_keep_their_transport() {
        let item = |server: Value, gemini| {
            let mut found = Found::default();
            portable(&json!({"mcpServers":{"x":server}}), gemini, &mut found);
            found.items.remove(0)
        };
        let url = "https://example.org/mcp";
        assert_eq!(item(json!({"serverUrl":url}), false)["url"], url);
        assert_eq!(item(json!({"type":"sse","url":url}), false)["sse"], true);
        assert_eq!(item(json!({"url":url}), true)["sse"], true);
        assert!(item(json!({"httpUrl":url}), true)["sse"].is_null());
        assert!(item(json!({"url":url}), false)["sse"].is_null());
        let mut excluded = Found::default();
        portable(&json!({"mcpServers":{"x":{"command":"a"}},"mcp":{"excluded":["x"]}}), true, &mut excluded);
        assert!(excluded.items.is_empty());
    }

    #[test]
    fn profile_folders_are_read_and_problems_reported() {
        let home = std::env::temp_dir().join(format!("hive-import-{}", uuid::Uuid::new_v4()));
        let write = |file: &str, text: &str| {
            let path = home.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        write(".claude/skills/review/SKILL.md", "Review");
        write(".claude/skills/review/scripts/run.sh", "echo");
        write(".claude/hooks/start.sh", "echo");
        write(".claude/settings.json", "{}");
        write(".claude.json", r#"{"mcpServers":{"docs":{"command":"docs"}},"projects":{"a":{"mcpServers":{"local":{"command":"l"}}}}}"#);
        write(".codex/config.toml", "[mcp_servers.build]\ncommand='build'");
        write(".agents/skills/shared/SKILL.md", "Shared");
        write(".gemini/settings.json", "not json");
        write(".gemini/config/mcp_config.json", r#"{"mcpServers":{"anti":{"serverUrl":"https://example.org/mcp"}}}"#);
        let names = |tool: &str| {
            let places = PROFILES.iter().find(|(name, _)| *name == tool).unwrap().1;
            let found = profile(&home, places).unwrap();
            let mut names: Vec<_> = found.items.iter().map(|item| item["name"].as_str().unwrap().to_owned()).collect();
            names.sort();
            (names.join(","), found.notes.join("|"))
        };
        let (claude, notes) = names("Claude");
        assert_eq!(claude, "docs,review");
        for expected in ["hooks/", "review: only SKILL.md", "single project"] { assert!(notes.contains(expected), "{notes}"); }
        assert_eq!(names("Codex").0, "build,shared");
        let (gemini, notes) = names("Gemini");
        assert_eq!(gemini, "anti,shared");
        assert!(notes.contains("settings.json: Invalid JSON"), "{notes}");
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn names_the_server_would_refuse_are_flagged_before_installing() {
        let taken = HashSet::from(["skill/debugging".to_owned(), "mcp/docs".to_owned()]);
        let item = |kind: &str, name: &str| json!({"kind":kind,"name":name});
        assert!(problem(&item("skill", "Debugging"), &taken).is_some());
        assert!(problem(&item("mcp", "docs"), &taken).is_some());
        assert!(problem(&item("skill", "my notes"), &taken).is_some());
        assert!(problem(&item("mcp", "debugging"), &taken).is_none());
    }
}

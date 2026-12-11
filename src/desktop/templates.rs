//! Sharing a setup as `hivemind-template.md`, and offering one on first start.

use super::theme::*;
use super::{icons, App, Page};
use eframe::egui;
use hive_mind::{library, model::Config, template::{self, Ai, Skill, Template}};
use reqwest::Method;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Share {
    importing: bool,
    /// The setup offered by the app itself, which needs no warning.
    built_in: bool,
    template: Template,
    /// Items the user has left unticked, as "ai:name", "role:id" and so on.
    off: BTreeSet<String>,
    /// Why an item is as it is, shown under it.
    notes: BTreeMap<String, String>,
    /// AIs that cannot run here.
    blocked: BTreeSet<String>,
    /// Whether the ticks have been set from what this computer has.
    looked: bool,
}

/// What importing one AI would do here: the model to use, a note, and whether it can run,
/// and whether it starts ticked.
fn fit(ai: &Ai, detected: &Value) -> (String, Option<String>, bool, bool) {
    let has = |name: &str| detected["tools"].as_array().is_some_and(|tools| tools.iter().any(|tool| tool == name));
    let model = ai.model.clone();
    if ai.is_command() {
        let found = match ai.uses.as_str() {
            "gemini" => has("agy"),
            "grok" => has("grok") || has("grok-build"),
            other => has(other),
        };
        return (model, (!found).then(|| "Not installed on this computer".into()), found, found);
    }
    if let Some(service) = ai.service() {
        let keyed = detected["keys"].as_array().is_some_and(|keys| keys.iter().any(|key| key == service.key));
        return (model, (!keyed).then(|| format!("Needs your key in {}", service.key)), true, keyed);
    }
    let installed: Vec<&str> = detected["ollama_models"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    if installed.contains(&model.as_str()) {
        return (model, None, true, true);
    }
    // The same family of model if there is one, otherwise whatever is there.
    let family = |name: &str| name.split([':', '.']).next().unwrap_or_default().trim_end_matches(|c: char| c.is_ascii_digit()).to_owned();
    match installed.iter().find(|other| family(other) == family(&model)).or(installed.first()) {
        Some(other) => ((*other).to_owned(), Some(format!("Uses your {other}; the template names {model}")), true, true),
        None => {
            let why = if has("ollama") { format!("No local model yet. Run: ollama pull {model}") }
                else { "Ollama is not installed on this computer".into() };
            (model, Some(why), false, false)
        }
    }
}

/// The template with only what is ticked.
fn ticked(share: &Share) -> Template {
    let on = |kind: &str, id: &str| !share.off.contains(&format!("{kind}:{id}"));
    let mut template = share.template.clone();
    template.ais.retain(|ai| on("ai", &ai.name) && !share.blocked.contains(&ai.name));
    template.roles.retain(|entry| on("role", &entry.id));
    template.rules.retain(|entry| on("rule", &entry.id));
    template.skills.retain(|skill| on("skill", &skill.id));
    let kept: BTreeSet<&str> = template.ais.iter().map(|ai| ai.name.as_str()).collect();
    template.team.preferred.retain(|_, who| kept.contains(who.as_str()));
    if !on("team", "setup") { template.team = Default::default(); }
    template
}

fn tick(ui: &mut egui::Ui, share: &mut Share, key: String, label: &str, usable: bool) {
    let mut on = usable && !share.off.contains(&key);
    if ui.add_enabled(usable, egui::Checkbox::new(&mut on, label)).changed() {
        if on { share.off.remove(&key); } else { share.off.insert(key.clone()); }
    }
    if let Some(note) = share.notes.get(&key) {
        ui.indent(&key, |ui| ui.label(egui::RichText::new(note).small().color(MUTED)));
    }
}

impl App {
    /// Marks the first-start question as answered on this computer.
    pub(super) fn answered_template(&mut self) {
        self.template_asked = true;
        self.set_preference("template_asked", json!(true));
    }

    fn open_import(&mut self, ctx: &egui::Context, template: Template, built_in: bool) {
        self.share = Some(Share {
            importing: true, built_in, template, off: BTreeSet::new(), notes: BTreeMap::new(),
            blocked: BTreeSet::new(), looked: false,
        });
        self.notice.clear();
        self.get(ctx, "config", "config");
        self.get(ctx, "roles", "library/roles");
        self.get(ctx, "rules", "library/rules");
        self.get(ctx, "detect", "detect");
    }

    fn pick_template(&mut self, ctx: &egui::Context) {
        let Some(file) = rfd::FileDialog::new().add_filter("Hive Mind template", &["md"]).pick_file() else { return };
        let read = (|| -> anyhow::Result<Template> {
            if std::fs::metadata(&file)?.len() > 2_000_000 { anyhow::bail!("This template is too large"); }
            template::parse(&std::fs::read_to_string(&file)?)
        })();
        match read {
            Ok(template) => self.open_import(ctx, template, false),
            Err(error) => self.report(error),
        }
    }

    /// Gathers everything an export may contain. The last request opens the screen.
    fn begin_export(&mut self, ctx: &egui::Context) {
        self.notice.clear();
        self.export_skills.clear();
        self.get(ctx, "config", "config");
        self.get(ctx, "roles", "library/roles");
        self.get(ctx, "rules", "library/rules");
        let own: Vec<String> = self.skills.iter().filter(|skill| skill["built_in"] != true)
            .filter_map(|skill| skill["id"].as_str().map(str::to_owned)).collect();
        for id in own {
            self.get(ctx, "export_skill", &format!("skills/{id}"));
        }
        self.get(ctx, "export_ready", "skills");
    }

    pub(super) fn export_skill(&mut self, value: &Value) {
        if let (Some(id), Some(body)) = (value["id"].as_str(), value["body"].as_str()) {
            self.export_skills.push(Skill { id: id.into(), body: body.into() });
        }
    }

    pub(super) fn export_ready(&mut self) {
        let Some(config) = self.config.clone() else { return };
        let config: Config = match serde_json::from_value(config) {
            Ok(config) => config,
            Err(error) => return self.report(error),
        };
        let entries = |list: &[Value]| list.iter().filter_map(|value| serde_json::from_value(value.clone()).ok()).collect();
        let (template, left_out) = template::export(&config, entries(&self.roles), entries(&self.rules),
            std::mem::take(&mut self.export_skills));
        let mut notes = BTreeMap::new();
        if !left_out.is_empty() {
            notes.insert("left".into(), format!("Left out, because a custom command or address cannot be shared: {}", left_out.join(", ")));
        }
        self.share = Some(Share {
            importing: false, built_in: false, template, off: BTreeSet::new(), notes, blocked: BTreeSet::new(), looked: true,
        });
    }

    /// Sets the ticks once it is known what this computer has.
    fn look(&mut self) {
        let Some(share) = &mut self.share else { return };
        if share.looked || self.config.is_none() || self.detected["tools"].is_null() || self.pending.is_some() { return; }
        share.looked = true;
        let config = self.config.as_ref().cloned().unwrap_or_default();
        let mine = |list: &[Value], id: &str| list.iter().any(|entry| entry["id"] == id && entry["built_in"] != true);
        for ai in &mut share.template.ais {
            let key = format!("ai:{}", ai.name);
            let (model, note, usable, on) = fit(ai, &self.detected);
            ai.model = model;
            let replaces = config["agents"].get(&ai.name).is_some();
            let note = if replaces { Some("You already have an AI with this name. Ticking replaces it.".to_owned()) } else { note };
            if let Some(note) = note { share.notes.insert(key.clone(), note); }
            if !usable { share.blocked.insert(ai.name.clone()); }
            if !on || replaces { share.off.insert(key); }
        }
        let existing: Vec<(String, bool)> = share.template.roles.iter().map(|e| (format!("role:{}", e.id), mine(&self.roles, &e.id)))
            .chain(share.template.rules.iter().map(|e| (format!("rule:{}", e.id), mine(&self.rules, &e.id))))
            .chain(share.template.skills.iter().map(|s| (format!("skill:{}", s.id), mine(&self.skills, &s.id))))
            .collect();
        for (key, have) in existing {
            if have {
                share.notes.insert(key.clone(), "You already have one with this name. Ticking replaces it.".into());
                share.off.insert(key);
            }
        }
    }

    /// The list of ticks, for saving a template or taking one in.
    pub(super) fn share_screen(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        self.look();
        let Some(mut share) = self.share.take() else { return };
        ui.heading(if share.importing { "Use this setup" } else { "Export my setup" });
        if !share.looked {
            ui.horizontal(|ui| { ui.spinner(); ui.label("Checking this computer…"); });
            if ui.button("Cancel").clicked() { return; }
            self.share = Some(share);
            return;
        }
        ui.label(egui::RichText::new(if share.importing { "Tick what you want." }
            else { "Tick what to put in the file. Accounts, keys, folders and MCP servers are never included." }).color(MUTED));

        let ais = share.template.ais.clone();
        if !ais.is_empty() { group(ui, "AIs"); }
        for ai in &ais {
            let model = if ai.model.is_empty() { String::new() } else { format!(", {}", ai.model) };
            let label = format!("{}  ·  {}{model}  ·  {}", ai.name, ai.kind(), ai.roles.join(", "));
            let usable = !share.blocked.contains(&ai.name);
            tick(ui, &mut share, format!("ai:{}", ai.name), &label, usable);
        }
        for (heading, kind, entries) in [("ROLES", "role", share.template.roles.clone()), ("RULES", "rule", share.template.rules.clone())] {
            if entries.is_empty() { continue; }
            group(ui, heading);
            for entry in entries { tick(ui, &mut share, format!("{kind}:{}", entry.id), &entry.title, true); }
        }
        if !share.template.skills.is_empty() { group(ui, "SKILLS"); }
        for id in share.template.skills.iter().map(|skill| skill.id.clone()).collect::<Vec<_>>() {
            tick(ui, &mut share, format!("skill:{id}"), &format!("/{id}"), true);
        }
        if share.template.team != Default::default() {
            group(ui, "TEAM");
            tick(ui, &mut share, "team:setup".into(), "Who goes first for each role, and whether work is checked", true);
        }
        if let Some(left) = share.notes.get("left") {
            ui.label(egui::RichText::new(left).small().color(MUTED));
        }

        let chosen = ticked(&share);
        if share.importing && !share.built_in {
            ui.add_space(8.0);
            ui.label(egui::RichText::new(format!("{}  Only use templates from people you trust. Their instructions are given to your AIs.", icons::WARNING)).color(HONEY));
            egui::CollapsingHeader::new("Read the instructions in this template").show(ui, |ui| {
                let texts = chosen.ais.iter().map(|ai| (ai.name.clone(), ai.instructions.clone()))
                    .chain(chosen.roles.iter().chain(&chosen.rules).map(|e: &library::Entry| (e.title.clone(), format!("{}\n{}", e.body, e.instructions))))
                    .chain(chosen.skills.iter().map(|s| (format!("/{}", s.id), s.body.clone())));
                for (name, text) in texts.filter(|(_, text)| !text.trim().is_empty()) {
                    ui.label(egui::RichText::new(name).strong());
                    ui.add(egui::Label::new(egui::RichText::new(text.trim()).small()).wrap().selectable(true));
                }
            });
        }
        if share.importing {
            if ais.iter().all(|ai| share.blocked.contains(&ai.name)) && !ais.is_empty() {
                ui.label("None of these AIs can run on this computer yet. You can connect one next.");
            }
            let runs: Vec<String> = chosen.ais.iter().filter(|ai| ai.is_command()).map(Ai::kind).collect();
            if !runs.is_empty() {
                let signs_in = if self.can_open_terminal() { " If one is not signed in, its sign-in window opens." } else { "" };
                ui.label(egui::RichText::new(format!("Importing lets {} run on this computer.{signs_in}", runs.join(" and "))).color(MUTED));
            }
            if chosen.ais.iter().any(|ai| ai.service().is_some()) {
                ui.label(egui::RichText::new("API AIs send your messages to that company and are billed to your key.").color(MUTED));
            }
        }

        ui.add_space(8.0);
        let (mut go, mut cancel) = (false, false);
        let anything = !(chosen.ais.is_empty() && chosen.roles.is_empty() && chosen.rules.is_empty() && chosen.skills.is_empty());
        let first_run = self.page == Page::Chat;
        ui.horizontal(|ui| {
            let label = if !share.importing { "Save file…" } else if first_run && chosen.ais.is_empty() { "Continue" } else { "Import" };
            go = ui.add_enabled(anything || first_run, primary(label)).clicked();
            cancel = ui.button("Back").clicked();
        });
        if cancel { return; }
        if !go {
            self.share = Some(share);
        } else if share.importing {
            self.import(ctx, &chosen);
        } else if !self.save_template(&chosen) {
            self.share = Some(share);
        }
    }

    fn save_template(&mut self, chosen: &Template) -> bool {
        let Some(file) = rfd::FileDialog::new().set_file_name(template::FILE_NAME)
            .add_filter("Hive Mind template", &["md"]).save_file() else { return false };
        match template::render(chosen).and_then(|text| Ok(std::fs::write(&file, text)?)) {
            Ok(()) => {
                self.notice = format!("Saved to {}", file.display());
                true
            }
            Err(error) => {
                self.report(error);
                false
            }
        }
    }

    /// Saves through the same routes as doing it by hand, so the same checks apply.
    fn import(&mut self, ctx: &egui::Context, chosen: &Template) {
        let Some(mut config) = self.config.clone() else { return };
        for (kind, entries) in [("rules", &chosen.rules), ("roles", &chosen.roles)] {
            for entry in entries {
                let path = self.path(&format!("library/{kind}/{}", entry.id));
                let body = json!({"title": entry.title, "body": entry.body, "instructions": entry.instructions, "rules": entry.rules});
                self.start(ctx, "saved", Method::PUT, path, Some(body));
            }
        }
        for skill in &chosen.skills {
            let path = self.path(&format!("skills/{}", skill.id));
            self.start(ctx, "saved", Method::PUT, path, Some(json!({"body": skill.body})));
        }
        if !chosen.ais.is_empty() {
            if let Err(error) = template::apply(&mut config, chosen, true) {
                return self.report(error);
            }
            self.config = Some(config.clone());
            let path = self.path("config");
            let imported = chosen.ais.iter().filter(|ai| ai.is_command())
                .map(|ai| config["agents"][ai.name.as_str()]["provider"].clone()).collect();
            self.start(ctx, "config_saved", Method::PUT, path, Some(config));
            self.sign_in_missing(imported);
        }
        self.get(ctx, "skills", "skills");
        self.get(ctx, "roles", "library/roles");
        self.answered_template();
    }

    /// The buttons on the Advanced page.
    pub(super) fn share_buttons(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        field(ui, "Your setup");
        ui.label(egui::RichText::new("Your AIs, their roles and your skills, as a file you can keep or hand to someone.").color(MUTED));
        let ready = self.config.is_some() && self.pending.is_none();
        let (mut export, mut import) = (false, false);
        ui.horizontal(|ui| {
            export = ui.add_enabled(ready, egui::Button::new(format!("{}  Export…", icons::EXPORT))).clicked();
            import = ui.add_enabled(ready, egui::Button::new(format!("{}  Import…", icons::DOWNLOAD_SIMPLE))).clicked();
        });
        if !self.notice.is_empty() { ui.label(egui::RichText::new(&self.notice).color(GOOD)); }
        if export { self.begin_export(ctx); }
        if import { self.pick_template(ctx); }
    }

    /// The question asked before the first AI is connected.
    pub(super) fn template_question(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.label(egui::RichText::new("How do you want to start?").size(25.0).strong());
        ui.label(egui::RichText::new("A template sets up AIs and their roles for you. You can change everything later.").color(MUTED));
        ui.add_space(18.0);
        if choice(ui, "Use the Hive Mind setup", "Claude Code, ChatGPT and a local model, with roles").clicked() {
            match template::parse(template::STARTER) {
                Ok(starter) => self.open_import(ctx, starter, true),
                Err(error) => self.report(error),
            }
        }
        ui.add_space(6.0);
        if choice(ui, "Use someone else's template", "Open a hivemind-template.md file").clicked() {
            self.pick_template(ctx);
        }
        ui.add_space(6.0);
        if choice(ui, "Start without a template", "Connect your AIs one by one").clicked() {
            self.answered_template();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_import_fits_itself_to_the_computer() {
        let starter = template::parse(template::STARTER).unwrap();
        let [local, claude, chatgpt] = &starter.ais[..] else { panic!("three AIs") };
        let here = json!({"tools": ["claude", "ollama"], "ollama_models": ["llama3:8b", "qwen3:8b"], "keys": []});
        assert_eq!(fit(claude, &here), ("sonnet".into(), None, true, true));
        assert!(!fit(chatgpt, &here).2);
        let (model, note, usable, on) = fit(local, &here);
        assert!(model == "qwen3:8b" && note.unwrap().contains("qwen3.5:4b") && usable && on);
        let bare = json!({"tools": [], "ollama_models": [], "keys": []});
        assert!(starter.ais.iter().all(|ai| !fit(ai, &bare).2));
        let paid = Ai { name: "a".into(), uses: "openai".into(), model: "m".into(), at_once: 1, ..Ai::default() };
        assert!(fit(&paid, &bare).2 && !fit(&paid, &bare).3);
    }
}

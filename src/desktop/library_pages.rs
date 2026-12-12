//! Roles, rules and skills: each a list with a button to add to it.

use super::theme::*;
use super::{providers::roles_of, App};
use anyhow::{bail, Result};
use eframe::egui;
use reqwest::Method;
use hive_mind::library::{ADVISOR, ORCHESTRATOR};
use serde_json::{json, Value};

pub(super) struct EntryForm {
    /// "roles" or "rules"
    kind: &'static str,
    id: Option<String>,
    title: String,
    body: String,
    instructions: String,
    rules: Vec<String>,
}

pub(super) struct SkillForm {
    pub(super) id: String,
    pub(super) body: String,
    pub(super) new: bool,
}

const NEW_SKILL: &str = "---\nname: my-skill\ndescription: When to use this skill\n---\n\n# Instructions\n";

/// A file name made from a title.
fn slug(title: &str) -> String {
    let mut out = String::new();
    for c in title.trim().chars() {
        if c.is_ascii_alphanumeric() { out.push(c.to_ascii_lowercase()); }
        else if !out.is_empty() && !out.ends_with('-') { out.push('-'); }
        if out.len() >= 48 { break; }
    }
    out.trim_end_matches('-').to_owned()
}

/// The AIs that have a role, or that follow a rule themselves or through one of their roles.
fn used_by(config: &Value, roles: &[Value], kind: &str, id: &Value) -> Vec<String> {
    let listed = |list: &Value| list.as_array().is_some_and(|list| list.contains(id));
    config["agents"].as_object().into_iter().flatten().filter(|(_, agent)| {
        let held = roles_of(agent);
        if kind == "roles" { return held.iter().any(|role| id == role.as_str()); }
        listed(&agent["rule_files"]) || roles.iter()
            .any(|role| listed(&role["rules"]) && held.iter().any(|name| role["id"] == name.as_str()))
    }).map(|(name, _)| name.clone()).collect()
}

fn from_entry(kind: &'static str, entry: &Value) -> EntryForm {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    EntryForm {
        kind, id: Some(text(&entry["id"])), title: text(&entry["title"]), body: text(&entry["body"]),
        instructions: text(&entry["instructions"]),
        rules: entry["rules"].as_array().into_iter().flatten().map(text).collect(),
    }
}

impl App {
    pub(super) fn roles_page(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if self.entry_form.is_some() {
            self.entry_editor(ui, ctx);
            return;
        }
        // Roles and rules look alike, so only one list is on screen at a time.
        let id = egui::Id::new("library-tab");
        let mut rules = ui.data_mut(|data| data.get_temp::<bool>(id)).unwrap_or(false);
        let mut add = false;
        ui.horizontal(|ui| {
            ui.selectable_value(&mut rules, false, egui::RichText::new("Roles").size(19.0));
            ui.selectable_value(&mut rules, true, egui::RichText::new("Rules").size(19.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                add = ui.add(primary(if rules { "+  New rule" } else { "+  New role" })).clicked();
            });
        });
        ui.data_mut(|data| data.insert_temp(id, rules));
        let kind = if rules { "rules" } else { "roles" };
        ui.label(egui::RichText::new(if rules {
            "A rule is a habit. Tick it on one AI, or attach it to a role."
        } else {
            "A role is the job an AI has. The orchestrator hands out work by it."
        }).color(MUTED));
        let mut open = add.then(|| EntryForm {
            kind, id: None, title: String::new(), body: String::new(), instructions: String::new(), rules: Vec::new(),
        });
        let entries = if rules { &self.rules } else { &self.roles };
        let leads = |entry: &Value| !rules && (entry["id"] == ORCHESTRATOR || entry["id"] == ADVISOR);
        let own = |entry: &Value| entry["built_in"].as_bool() != Some(true);
        let mut team: Vec<&Value> = entries.iter().filter(|e| leads(e)).collect();
        team.sort_by_key(|entry| entry["id"] != ORCHESTRATOR);
        let mine: Vec<&Value> = entries.iter().filter(|e| !leads(e) && own(e)).collect();
        let ready: Vec<&Value> = entries.iter().filter(|e| !leads(e) && !own(e)).collect();
        for (label, list, accent) in [("LEADS THE TEAM", team, true), ("YOUR OWN", mine, false), ("READY-MADE", ready, false)] {
            if list.is_empty() { continue; }
            group(ui, label);
            for entry in list {
                let title = entry["title"].as_str().unwrap_or_default();
                let body = entry["body"].as_str().unwrap_or_default().lines().next().unwrap_or_default();
                let used = self.config.as_ref().map(|config| used_by(config, &self.roles, kind, &entry["id"]));
                let tag = match used { None => String::new(), Some(used) if used.is_empty() => "Not used".into(),
                    Some(used) => format!("Used by {}", used.join(", ")) };
                if list_row(ui, title, body, &tag, accent).clicked() {
                    open = Some(from_entry(kind, entry));
                }
            }
        }
        if !self.notice.is_empty() { ui.label(egui::RichText::new(&self.notice).color(GOOD)); }
        if open.is_some() {
            self.notice.clear();
            self.entry_form = open;
        }
    }

    fn entry_editor(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(mut form) = self.entry_form.take() else { return };
        let role = form.kind == "roles";
        let noun = if role { "role" } else { "rule" };
        ui.heading(if form.id.is_some() { format!("Edit {noun}") } else { format!("New {noun}") });
        field(ui, "Name");
        ui.add(egui::TextEdit::singleline(&mut form.title).desired_width(360.0));
        field(ui, if role { "What it is good at (the orchestrator picks by this)" } else { "The rule" });
        ui.add(egui::TextEdit::multiline(&mut form.body).desired_width(f32::INFINITY).desired_rows(if role { 2 } else { 5 }));
        if role {
            field(ui, "Instructions it always follows (optional)");
            ui.add(egui::TextEdit::multiline(&mut form.instructions).desired_width(f32::INFINITY).desired_rows(6));
            field(ui, "Rules that come with this role");
            for entry in &self.rules {
                let (Some(id), Some(title)) = (entry["id"].as_str(), entry["title"].as_str()) else { continue };
                let mut on = form.rules.iter().any(|rule| rule == id);
                if ui.checkbox(&mut on, title).changed() {
                    form.rules.retain(|rule| rule != id);
                    if on { form.rules.push(id.to_owned()); }
                }
            }
        }
        let id = form.id.clone().unwrap_or_else(|| slug(&form.title));
        let list = if role { &self.roles } else { &self.rules };
        let taken = form.id.is_none() && list.iter().any(|entry| entry["id"] == id.as_str());
        if taken { ui.label(egui::RichText::new("That name is already used.").color(MUTED)); }
        ui.add_space(6.0);
        let (mut save, mut cancel) = (false, false);
        ui.horizontal(|ui| {
            let ready = !taken && !id.is_empty() && !form.title.trim().is_empty() && !form.body.trim().is_empty();
            save = ui.add_enabled(ready, primary("Save")).clicked();
            cancel = ui.button("Cancel").clicked();
        });
        if save {
            let path = self.path(&format!("library/{}/{id}", form.kind));
            let body = json!({"title": form.title.trim(), "body": form.body, "instructions": form.instructions, "rules": form.rules});
            self.start(ctx, "library_saved", Method::PUT, path, Some(body));
        }
        if !cancel {
            self.entry_form = Some(form);
        }
    }

    pub(super) fn skills_page(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if self.skill_form.is_some() {
            self.skill_editor(ui, ctx);
            return;
        }
        let (mut add, mut import) = (false, false);
        header(ui, "Skills", |ui| {
            add = ui.add(primary("+  New skill")).clicked();
            import = ui.button("Import").on_hover_text("Import a Markdown file").clicked();
        });
        ui.label(egui::RichText::new("Type / and a skill's name at the start of a message to use it.").color(MUTED));
        if add {
            self.skill_form = Some(SkillForm { id: String::new(), body: NEW_SKILL.into(), new: true });
        }
        if import {
            if let Some(file) = rfd::FileDialog::new().add_filter("Markdown", &["md"]).pick_file() {
                let result = (|| -> Result<String> {
                    if std::fs::metadata(&file)?.len() > hive_mind::library::MAX_SKILL_BYTES as u64 { bail!("Skill file exceeds 256 KB"); }
                    Ok(std::fs::read_to_string(&file)?)
                })();
                match result {
                    Ok(body) => {
                        let name = file.file_stem().and_then(|s| s.to_str()).map(slug).unwrap_or_default();
                        self.skill_form = Some(SkillForm { id: name, body, new: true });
                    }
                    Err(error) => self.report(error),
                }
            }
        }
        let mut open = None;
        let own = |item: &Value| item["built_in"].as_bool() != Some(true);
        for (label, mine) in [("YOUR OWN", true), ("STARTERS", false)] {
            let list: Vec<&Value> = self.skills.iter().filter(|item| own(item) == mine).collect();
            if list.is_empty() { continue; }
            group(ui, label);
            for item in list {
                let Some(id) = item["id"].as_str() else { continue };
                let title = item["title"].as_str().filter(|title| *title != id).unwrap_or_default();
                if list_row(ui, &format!("/{id}"), "", title, false).clicked() { open = Some(id.to_owned()); }
            }
        }
        if !self.notice.is_empty() { ui.label(egui::RichText::new(&self.notice).color(GOOD)); }
        if let Some(id) = open {
            self.notice.clear();
            self.get(ctx, "skill_open", &format!("skills/{id}"));
        }
    }

    fn skill_editor(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(mut form) = self.skill_form.take() else { return };
        ui.heading(if form.new { "New skill".into() } else { format!("/{}", form.id) });
        if form.new {
            field(ui, "Name used after the /");
            ui.add(egui::TextEdit::singleline(&mut form.id).desired_width(360.0));
        }
        let replaces = form.new && replaces_own(&self.skills, form.id.trim());
        if replaces {
            ui.colored_label(HONEY, format!("You already have a skill called /{}. Saving replaces it.", form.id.trim()));
        }
        field(ui, "SKILL.md");
        ui.add(egui::TextEdit::multiline(&mut form.body).code_editor().desired_width(f32::INFINITY).desired_rows(16));
        let (mut save, mut cancel) = (false, false);
        ui.horizontal(|ui| {
            let ready = hive_mind::library::valid_id(form.id.trim()) && !form.body.trim().is_empty();
            save = ui.add_enabled(ready, primary(if replaces { "Replace it" } else { "Save to project" })).clicked();
            cancel = ui.button("Back").clicked();
        });
        if save {
            let path = self.path(&format!("skills/{}", form.id.trim()));
            self.start(ctx, "skill_saved", Method::PUT, path, Some(json!({"body": form.body})));
        }
        if !cancel {
            self.skill_form = Some(form);
        }
    }
}

/// Starters may be overridden on purpose; your own skill should not be lost by accident.
fn replaces_own(skills: &[Value], name: &str) -> bool {
    skills.iter().any(|item| item["built_in"].as_bool() != Some(true)
        && item["id"].as_str().is_some_and(|id| id.eq_ignore_ascii_case(name)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saving_over_your_own_skill_is_noticed() {
        let skills = [json!({"id": "review", "built_in": true}), json!({"id": "deploy"})];
        assert!(replaces_own(&skills, "Deploy") && !replaces_own(&skills, "review") && !replaces_own(&skills, "new"));
    }

    #[test]
    fn a_rule_is_used_by_who_follows_it_directly_or_through_a_role() {
        let config = json!({"agents": {"a": {"role": "coder"}, "b": {"role": "writer", "rule_files": ["short"]}, "c": {}}});
        let roles = [json!({"id": "coder", "rules": ["short"]})];
        assert_eq!(used_by(&config, &roles, "rules", &json!("short")), ["a", "b"]);
        assert_eq!(used_by(&config, &roles, "roles", &json!("writer")), ["b"]);
        assert!(used_by(&config, &roles, "rules", &json!("evidence")).is_empty());
    }

    #[test]
    fn titles_become_safe_file_names() {
        assert_eq!(slug("  Lua / Roblox coder! "), "lua-roblox-coder");
        assert_eq!(slug("../.."), "");
    }
}

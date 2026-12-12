//! The left side: chats grouped into sections, or the settings menu.

use super::chat::{chat_key, Chat};
use super::theme::*;
use super::{App, Page};
use eframe::egui;
use egui_phosphor::regular as icons;
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;

pub(super) const ISSUES: &str = "https://github.com/Swishhyy/Hive-Mind/issues";

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Section {
    pub(super) id: String,
    pub(super) name: String,
    /// The AIs the head may use here. Empty means all of them.
    #[serde(default)]
    pub(super) members: Vec<String>,
    /// The imported vaults its chats read. Empty means none.
    #[serde(default)]
    pub(super) vaults: Vec<String>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Sections {
    #[serde(default)]
    pub(super) sections: Vec<Section>,
    /// Chat key to section id.
    #[serde(default)]
    pub(super) chats: BTreeMap<String, String>,
    /// Chat key to the vaults picked for that chat, in place of its section's.
    #[serde(default)]
    pub(super) vaults: BTreeMap<String, Vec<String>>,
    /// Vaults every chat reads, unless the chat has its own choice.
    #[serde(default)]
    pub(super) always: Vec<String>,
    /// Chats put away out of the list.
    #[serde(default)]
    pub(super) archived: Vec<String>,
}

/// A tick box for each vault. Returns the new list when one is ticked or unticked.
pub(super) fn vault_ticks(ui: &mut egui::Ui, vaults: &[(String, String)], on: &[String]) -> Option<Vec<String>> {
    let mut changed = None;
    for (id, name) in vaults {
        let mut ticked = on.contains(id);
        if ui.checkbox(&mut ticked, name).changed() {
            let mut list: Vec<String> = on.iter().filter(|other| *other != id).cloned().collect();
            if ticked { list.push(id.clone()); }
            changed = Some(list);
        }
    }
    changed
}

enum Do {
    NewChat(Option<String>),
    NewSection(Option<String>),
    Open(Chat),
    File(String, Option<String>),
    Rename(String, String),
    Remove(String),
    Toggle(String, String),
    ChatVaults(String, Option<Vec<String>>),
    SectionVaults(String, Vec<String>),
    Archive(String, bool),
    AskDelete(Chat, String),
    Export(Chat),
    Summary,
}

impl App {
    pub(super) fn save_sections(&mut self, ctx: &egui::Context) {
        if !self.sections_loaded {
            self.report("Your chat folders have not loaded yet, so this change was not saved. Try again in a moment.");
            self.get(ctx, "sections", "sections");
            return;
        }
        let path = self.path("sections");
        self.start(ctx, "saved_sections", Method::PUT, path, Some(json!(self.sections)));
    }

    /// The imported vaults the server has: each folder and what to call it.
    pub(super) fn vaults(&self) -> Vec<(String, String)> {
        self.workspace["vaults"].as_array().into_iter().flatten()
            .filter_map(|vault| Some((vault["id"].as_str()?.to_owned(), vault["name"].as_str()?.to_owned())))
            .collect()
    }

    /// What a chat reads: its own choice, otherwise its section's and those read everywhere.
    pub(super) fn chat_vaults(&self, key: &str, section: Option<&str>) -> Vec<String> {
        self.sections.vaults.get(key).cloned().unwrap_or_else(|| {
            let mut list = section.and_then(|id| self.sections.sections.iter().find(|s| s.id == id))
                .map(|s| s.vaults.clone()).unwrap_or_default();
            let new: Vec<String> = self.sections.always.iter().filter(|id| !list.contains(id)).cloned().collect();
            list.extend(new);
            list
        })
    }

    /// Sets a chat's own choice, or with None goes back to its section's.
    pub(super) fn set_chat_vaults(&mut self, ctx: &egui::Context, key: String, vaults: Option<Vec<String>>) {
        match vaults {
            Some(vaults) => { self.sections.vaults.insert(key, vaults); }
            None => { self.sections.vaults.remove(&key); }
        }
        self.save_sections(ctx);
    }

    /// Switching AI starts a new chat, which keeps the vaults picked for the one on screen.
    pub(super) fn carry_vaults(&mut self, ctx: &egui::Context, old: &str, unsent: bool) {
        let Some(picked) = self.sections.vaults.get(old).cloned() else { return };
        if unsent { self.sections.vaults.remove(old); }
        let key = chat_key(&(self.with.clone(), self.thread));
        self.set_chat_vaults(ctx, key, Some(picked));
    }

    /// Puts a chat in a section, or back under recent chats.
    pub(super) fn file_chat(&mut self, ctx: &egui::Context, key: String, section: Option<String>) {
        let changed = match section {
            Some(section) => self.sections.chats.insert(key, section.clone()) != Some(section),
            None => self.sections.chats.remove(&key).is_some(),
        };
        if changed {
            self.save_sections(ctx);
        }
    }

    pub(super) fn new_chat(&mut self, section: Option<String>) {
        self.section = section;
        let members = self.section.as_ref()
            .and_then(|id| self.sections.sections.iter().find(|s| s.id == *id))
            .map(|s| s.members.clone()).unwrap_or_default();
        // One attached AI is who you talk to; several are a team.
        match members.as_slice() {
            [only] => self.with = only.clone(),
            [_, ..] => self.with = "team".into(),
            [] => self.with = self.default_ai(),
        }
        self.new_thread();
        self.page = Page::Chat;
    }

    pub(super) fn sidebar(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("nav").exact_width(236.0).resizable(false)
            .frame(egui::Frame::new().fill(SIDEBAR).inner_margin(12))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                ui.horizontal(|ui| {
                    ui.add_space(6.0);
                    logo(ui, 28.0);
                    ui.label(egui::RichText::new("Hive Mind").strong().size(17.0));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let working = self.turn.as_ref().is_some_and(|turn| turn.view["state"] == "working");
                        if self.pending.is_some() || working { ui.spinner(); }
                    });
                });
                ui.add_space(12.0);
                if self.page == Page::Chat {
                    self.chat_list(ui, ctx);
                } else {
                    self.settings_menu(ui, ctx);
                }
            });
    }

    fn settings_menu(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if nav_icon(ui, icons::ARROW_LEFT, "Back to chat", false).clicked() {
            self.open_page(ctx, Page::Chat);
            return;
        }
        ui.add_space(10.0);
        egui::ScrollArea::vertical().show(ui, |ui| {
            for (group, pages) in [
                ("AI", &[Page::Providers, Page::Team, Page::Roles, Page::Skills, Page::Plugins, Page::Connectors, Page::Tools][..]),
                ("Workspace", &[Page::Git, Page::Instructions, Page::Memory, Page::Connection][..]),
                ("App", &[Page::Accessibility, Page::Advanced, Page::Support][..]),
            ] {
                ui.label(egui::RichText::new(group).color(MUTED).small());
                for &page in pages {
                    if nav_icon(ui, page.icon(), page.title(), self.page == page).clicked() {
                        self.open_page(ctx, page);
                    }
                }
                ui.add_space(12.0);
            }
        });
    }

    fn chat_list(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("nav-footer").show_separator_line(false)
            .frame(egui::Frame::new()).show_inside(ui, |ui| {
                // Only a server hosting several projects needs a way to switch.
                if self.projects.len() > 1 {
                    ui.horizontal(|ui| {
                        ui.add_space(6.0);
                        ui.label(egui::RichText::new("Project").color(MUTED).small());
                        let before = self.project.clone();
                        egui::ComboBox::from_id_salt("project").selected_text(&self.project).width(140.0)
                            .show_ui(ui, |ui| for p in &self.projects {
                                ui.selectable_value(&mut self.project, p.clone(), p);
                            });
                        if before != self.project { self.open_project(ctx); }
                    });
                }
                if nav_icon(ui, icons::BUG, "Report a bug", false).on_hover_text("Opens the project's issues on GitHub").clicked() {
                    ctx.open_url(egui::OpenUrl::new_tab(ISSUES));
                }
                if nav_icon(ui, icons::GEAR, "Settings", false).clicked() {
                    let page = if self.project.is_empty() { Page::Connection } else { Page::Providers };
                    self.open_page(ctx, page);
                }
            });
        let mut action = None;
        if ui.add_enabled(!self.project.is_empty(), primary(&format!("{}  New chat", icons::PLUS))
            .min_size(egui::vec2(ui.available_width(), 36.0))).clicked()
        {
            action = Some(Do::NewChat(None));
        }
        ui.add_space(10.0);
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let (rows, away): (Vec<Row>, Vec<Row>) = self.rows().into_iter()
                .partition(|row| !self.sections.archived.contains(&chat_key(&row.chat)));
            let sections = self.sections.sections.clone();
            for section in &sections {
                self.section_block(ui, section, &rows, &mut action);
            }
            let loose: Vec<&Row> = rows.iter()
                .filter(|row| !self.sections.chats.get(&chat_key(&row.chat))
                    .is_some_and(|id| sections.iter().any(|s| s.id == *id)))
                .collect();
            ui.add_space(6.0);
            ui.label(egui::RichText::new("Recent chats").color(MUTED).small());
            for row in loose {
                self.chat_row(ui, row, &sections, &mut action);
            }
            if !away.is_empty() {
                ui.add_space(6.0);
                let title = egui::RichText::new(format!("Archived ({})", away.len())).color(MUTED).small();
                egui::CollapsingHeader::new(title).id_salt("archived-chats").show(ui, |ui| {
                    for row in &away {
                        self.chat_row(ui, row, &sections, &mut action);
                    }
                });
            }
            // Right-clicking the empty space below also offers the two basics.
            let rest = ui.available_size().max(egui::vec2(0.0, 40.0));
            ui.allocate_response(rest, egui::Sense::click()).context_menu(|ui| {
                menu(ui);
                if menu_item(ui, icons::PLUS, "New chat", TEXT) { action = Some(Do::NewChat(None)); }
                if menu_item(ui, icons::FOLDER_PLUS, "New section", TEXT) { action = Some(Do::NewSection(None)); }
                if menu_item(ui, icons::FILE_TEXT, "Summary of the last day…", TEXT) { action = Some(Do::Summary); }
            });
        });
        if let Some(action) = action {
            self.apply(ctx, action);
        }
    }

    /// Saved chats, with a chat that is still being answered for the first time on top.
    fn rows(&self) -> Vec<Row> {
        let mut rows: Vec<Row> = self.chats.iter().map(|chat| {
            let with = chat["assistant"].as_str().unwrap_or_default().to_owned();
            let thread = chat["thread"].as_str().and_then(|id| uuid::Uuid::parse_str(id).ok());
            Row { chat: (with, thread), title: chat["title"].as_str().unwrap_or("Conversation").to_owned() }
        }).collect();
        if let Some(turn) = &self.turn {
            if !rows.iter().any(|row| row.chat == turn.chat) {
                rows.insert(0, Row { chat: turn.chat.clone(), title: turn.message.clone() });
            }
        }
        rows
    }

    fn chat_row(&self, ui: &mut egui::Ui, row: &Row, sections: &[Section], action: &mut Option<Do>) {
        let selected = self.with == row.chat.0 && self.thread == row.chat.1;
        let working = self.turn.as_ref().is_some_and(|turn| turn.chat == row.chat);
        let title = if working { format!("…  {}", row.title) } else { row.title.clone() };
        let response = nav_item(ui, &title, selected).on_hover_text(&row.title);
        if response.clicked() {
            *action = Some(Do::Open(row.chat.clone()));
        }
        let key = chat_key(&row.chat);
        let vaults = self.vaults();
        response.context_menu(|ui| {
            menu(ui);
            menu_note(ui, &row.title);
            let section = self.sections.chats.get(&key);
            if !vaults.is_empty() {
                ui.menu_button(format!("{}   Vaults", icons::NOTEBOOK), |ui| {
                    menu(ui);
                    let on = self.chat_vaults(&key, section.map(String::as_str));
                    if let Some(list) = vault_ticks(ui, &vaults, &on) {
                        *action = Some(Do::ChatVaults(key.clone(), Some(list)));
                    }
                    if section.is_some() && self.sections.vaults.contains_key(&key)
                        && menu_item(ui, icons::ARROW_COUNTER_CLOCKWISE, "Same as the section", TEXT)
                    {
                        *action = Some(Do::ChatVaults(key.clone(), None));
                    }
                });
            }
            if !sections.is_empty() {
                ui.menu_button(format!("{}   Move to", icons::ARROW_BEND_UP_RIGHT), |ui| {
                    menu(ui);
                    for target in sections {
                        if menu_item(ui, icons::FOLDER_SIMPLE, &target.name, TEXT) {
                            *action = Some(Do::File(key.clone(), Some(target.id.clone())));
                        }
                    }
                });
            }
            if menu_item(ui, icons::FOLDER_PLUS, "New section with this chat", TEXT) {
                *action = Some(Do::NewSection(Some(key.clone())));
            }
            if section.is_some() && menu_item(ui, icons::MINUS_CIRCLE, "Remove from section", TEXT) {
                *action = Some(Do::File(key.clone(), None));
            }
            ui.separator();
            let archived = self.sections.archived.contains(&key);
            let (icon, label) = if archived { (icons::TRAY_ARROW_UP, "Unarchive") } else { (icons::ARCHIVE, "Archive") };
            if menu_item(ui, icon, label, TEXT) { *action = Some(Do::Archive(key.clone(), !archived)); }
            if menu_item(ui, icons::FILE_TEXT, "Export handoff…", TEXT) { *action = Some(Do::Export(row.chat.clone())); }
            // A reply still being written would only save the chat again.
            if !working && menu_item(ui, icons::TRASH, "Delete chat", DANGER) {
                *action = Some(Do::AskDelete(row.chat.clone(), row.title.clone()));
            }
            ui.separator();
            if menu_item(ui, icons::PLUS, "New chat", TEXT) { *action = Some(Do::NewChat(None)); }
        });
    }

    fn section_block(&mut self, ui: &mut egui::Ui, section: &Section, rows: &[Row], action: &mut Option<Do>) {
        if let Some((id, name)) = self.renaming.as_mut().filter(|(id, _)| *id == section.id) {
            let field = ui.add(egui::TextEdit::singleline(name).desired_width(f32::INFINITY).char_limit(60));
            if field.lost_focus() {
                *action = Some(Do::Rename(id.clone(), name.clone()));
            } else {
                field.request_focus();
            }
            return;
        }
        let agents = self.agents();
        let vaults = self.vaults();
        let reads: Vec<&str> = vaults.iter().filter(|(id, _)| section.vaults.contains(id)).map(|(_, name)| name.as_str()).collect();
        let sections = self.sections.sections.clone();
        let header = egui::CollapsingHeader::new(egui::RichText::new(&section.name).strong())
            .id_salt(&section.id).default_open(true).show(ui, |ui| {
                if !section.members.is_empty() {
                    ui.label(egui::RichText::new(section.members.join(", ")).color(MUTED).small());
                }
                if !reads.is_empty() {
                    ui.label(egui::RichText::new(format!("{}  {}", icons::NOTEBOOK, reads.join(", "))).color(MUTED).small());
                }
                for row in rows.iter().filter(|row| self.sections.chats.get(&chat_key(&row.chat)) == Some(&section.id)) {
                    self.chat_row(ui, row, &sections, action);
                }
                if nav_item(ui, "+  New chat here", false).clicked() {
                    *action = Some(Do::NewChat(Some(section.id.clone())));
                }
            });
        header.header_response.context_menu(|ui| {
            menu(ui);
            menu_note(ui, &section.name);
            if menu_item(ui, icons::PLUS, "New chat here", TEXT) {
                *action = Some(Do::NewChat(Some(section.id.clone())));
            }
            if !vaults.is_empty() {
                ui.menu_button(format!("{}   Vaults", icons::NOTEBOOK), |ui| {
                    menu(ui);
                    if let Some(list) = vault_ticks(ui, &vaults, &section.vaults) {
                        *action = Some(Do::SectionVaults(section.id.clone(), list));
                    }
                    menu_note(ui, "Used by chats in this section");
                });
            }
            ui.menu_button(format!("{}   AIs in this section", icons::USERS_THREE), |ui| {
                menu(ui);
                for (id, _) in &agents {
                    let mut on = section.members.contains(id);
                    if ui.checkbox(&mut on, id).changed() {
                        *action = Some(Do::Toggle(section.id.clone(), id.clone()));
                    }
                }
                menu_note(ui, "None ticked means all of them");
            });
            if menu_item(ui, icons::PENCIL_SIMPLE, "Rename", TEXT) {
                self.renaming = Some((section.id.clone(), section.name.clone()));
            }
            if menu_item(ui, icons::FOLDER_PLUS, "New section", TEXT) { *action = Some(Do::NewSection(None)); }
            ui.separator();
            if menu_item(ui, icons::TRASH, "Delete section", DANGER) {
                *action = Some(Do::Remove(section.id.clone()));
            }
            menu_note(ui, "Its chats are kept");
        });
    }

    fn apply(&mut self, ctx: &egui::Context, action: Do) {
        match action {
            Do::NewChat(section) => self.new_chat(section),
            Do::Open(chat) => self.open_chat(ctx, chat),
            Do::NewSection(chat) => {
                let id = uuid::Uuid::new_v4().simple().to_string();
                self.sections.sections.push(Section { id: id.clone(), name: "New section".into(), ..Section::default() });
                if let Some(chat) = chat {
                    self.sections.chats.insert(chat, id.clone());
                }
                self.renaming = Some((id, "New section".into()));
                self.save_sections(ctx);
            }
            Do::File(key, section) => self.file_chat(ctx, key, section),
            Do::Rename(id, name) => {
                self.renaming = None;
                if let Some(section) = self.sections.sections.iter_mut().find(|s| s.id == id) {
                    if !name.trim().is_empty() { section.name = name.trim().to_owned(); }
                }
                self.save_sections(ctx);
            }
            Do::Remove(id) => {
                self.sections.sections.retain(|s| s.id != id);
                self.sections.chats.retain(|_, section| *section != id);
                if self.section.as_ref() == Some(&id) { self.section = None; }
                self.save_sections(ctx);
            }
            Do::Toggle(id, agent) => {
                if let Some(section) = self.sections.sections.iter_mut().find(|s| s.id == id) {
                    match section.members.iter().position(|m| *m == agent) {
                        Some(index) => { section.members.remove(index); }
                        None => section.members.push(agent),
                    }
                }
                self.save_sections(ctx);
            }
            Do::Archive(key, away) => {
                self.sections.archived.retain(|other| *other != key);
                if away {
                    // Putting away the chat on screen leaves a fresh one in its place.
                    if key == chat_key(&(self.with.clone(), self.thread)) { self.new_chat(None); }
                    self.sections.archived.push(key);
                }
                self.save_sections(ctx);
            }
            Do::AskDelete(chat, title) => self.deleting = Some((chat, title)),
            Do::Export(chat) => self.export_handoff(ctx, &chat),
            Do::Summary => self.get(ctx, "handoff", "summary"),
            Do::ChatVaults(key, vaults) => self.set_chat_vaults(ctx, key, vaults),
            Do::SectionVaults(id, vaults) => {
                if let Some(section) = self.sections.sections.iter_mut().find(|s| s.id == id) {
                    section.vaults = vaults;
                }
                self.save_sections(ctx);
            }
        }
    }
}

impl App {
    /// Deleting cannot be undone, so it is asked about first.
    pub(super) fn delete_window(&mut self, ctx: &egui::Context) {
        let Some((chat, title)) = self.deleting.clone() else { return };
        let (mut delete, mut keep) = (false, false);
        let shown = egui::Modal::new(egui::Id::new("delete-chat")).show(ctx, |ui| {
            ui.set_width(340.0);
            ui.label(egui::RichText::new("Delete this chat?").strong().size(17.0));
            ui.add(egui::Label::new(egui::RichText::new(&title).color(MUTED)).truncate());
            ui.label("This cannot be undone. Archive it instead to just put it away.");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                delete = ui.add(egui::Button::new(egui::RichText::new("Delete").color(DANGER))).clicked();
                keep = ui.button("Cancel").clicked();
            });
        });
        if delete { self.delete_chat(ctx, chat); }
        if delete || keep || shown.should_close() { self.deleting = None; }
    }

    fn delete_chat(&mut self, ctx: &egui::Context, chat: Chat) {
        let key = chat_key(&chat);
        let path = self.path(&format!("chats/{key}"));
        self.start(ctx, "chat_deleted", Method::DELETE, path, None);
        self.chats.retain(|saved| saved["assistant"].as_str() != Some(chat.0.as_str())
            || saved["thread"].as_str().and_then(|id| uuid::Uuid::parse_str(id).ok()) != chat.1);
        if (self.with.clone(), self.thread) == chat {
            self.chat_error = None;
            self.new_chat(None);
        }
        self.sections.chats.remove(&key);
        self.sections.vaults.remove(&key);
        self.sections.archived.retain(|other| *other != key);
        self.save_sections(ctx);
        // In case the server refused, the list shows what is really there.
        self.get(ctx, "chat_list", "chats");
    }
}

struct Row {
    chat: Chat,
    title: String,
}

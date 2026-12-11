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

const ISSUES: &str = "https://github.com/Swishhyy/Hive-Mind/issues";

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Section {
    pub(super) id: String,
    pub(super) name: String,
    /// The AIs the head may use here. Empty means all of them.
    #[serde(default)]
    pub(super) members: Vec<String>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Sections {
    #[serde(default)]
    pub(super) sections: Vec<Section>,
    /// Chat key to section id.
    #[serde(default)]
    pub(super) chats: BTreeMap<String, String>,
}

enum Do {
    NewChat(Option<String>),
    NewSection(Option<String>),
    Open(Chat),
    File(String, Option<String>),
    Rename(String, String),
    Remove(String),
    Toggle(String, String),
}

impl App {
    fn save_sections(&mut self, ctx: &egui::Context) {
        let path = self.path("sections");
        self.start(ctx, "saved_sections", Method::PUT, path, Some(json!(self.sections)));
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
                    logo(ui, 22.0);
                    ui.label(egui::RichText::new("Hive-Mind").strong().size(17.0));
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
                ("AI", &[Page::Providers, Page::Team, Page::Roles, Page::Skills, Page::Connectors, Page::Tools][..]),
                ("Workspace", &[Page::Git, Page::Instructions, Page::Memory, Page::Connection][..]),
                ("App", &[Page::Accessibility, Page::Advanced][..]),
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
            let rows = self.rows();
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
            // Right-clicking the empty space below also offers the two basics.
            let rest = ui.available_size().max(egui::vec2(0.0, 40.0));
            ui.allocate_response(rest, egui::Sense::click()).context_menu(|ui| {
                if ui.button("New chat").clicked() { action = Some(Do::NewChat(None)); ui.close_menu(); }
                if ui.button("New section").clicked() { action = Some(Do::NewSection(None)); ui.close_menu(); }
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
        response.context_menu(|ui| {
            if ui.button("New chat").clicked() { *action = Some(Do::NewChat(None)); ui.close_menu(); }
            if ui.button("New section with this chat").clicked() {
                *action = Some(Do::NewSection(Some(key.clone())));
                ui.close_menu();
            }
            if !sections.is_empty() {
                ui.menu_button("Move to", |ui| {
                    for section in sections {
                        if ui.button(&section.name).clicked() {
                            *action = Some(Do::File(key.clone(), Some(section.id.clone())));
                            ui.close_menu();
                        }
                    }
                });
            }
            if self.sections.chats.contains_key(&key) && ui.button("Remove from section").clicked() {
                *action = Some(Do::File(key.clone(), None));
                ui.close_menu();
            }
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
        let sections = self.sections.sections.clone();
        let header = egui::CollapsingHeader::new(egui::RichText::new(&section.name).strong())
            .id_salt(&section.id).default_open(true).show(ui, |ui| {
                if !section.members.is_empty() {
                    ui.label(egui::RichText::new(section.members.join(", ")).color(MUTED).small());
                }
                for row in rows.iter().filter(|row| self.sections.chats.get(&chat_key(&row.chat)) == Some(&section.id)) {
                    self.chat_row(ui, row, &sections, action);
                }
                if nav_item(ui, "+  New chat here", false).clicked() {
                    *action = Some(Do::NewChat(Some(section.id.clone())));
                }
            });
        header.header_response.context_menu(|ui| {
            if ui.button("New chat here").clicked() {
                *action = Some(Do::NewChat(Some(section.id.clone())));
                ui.close_menu();
            }
            ui.menu_button("AIs in this section", |ui| {
                for (id, _) in &agents {
                    let mut on = section.members.contains(id);
                    if ui.checkbox(&mut on, id).changed() {
                        *action = Some(Do::Toggle(section.id.clone(), id.clone()));
                    }
                }
                ui.label(egui::RichText::new("None ticked means all of them").color(MUTED).small());
            });
            if ui.button("Rename").clicked() {
                self.renaming = Some((section.id.clone(), section.name.clone()));
                ui.close_menu();
            }
            if ui.button("New section").clicked() { *action = Some(Do::NewSection(None)); ui.close_menu(); }
            if ui.button("Delete section (keeps its chats)").clicked() {
                *action = Some(Do::Remove(section.id.clone()));
                ui.close_menu();
            }
        });
    }

    fn apply(&mut self, ctx: &egui::Context, action: Do) {
        match action {
            Do::NewChat(section) => self.new_chat(section),
            Do::Open(chat) => self.open_chat(ctx, chat),
            Do::NewSection(chat) => {
                let id = uuid::Uuid::new_v4().simple().to_string();
                self.sections.sections.push(Section { id: id.clone(), name: "New section".into(), members: Vec::new() });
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
        }
    }
}

struct Row {
    chat: Chat,
    title: String,
}

//! Help for common problems, and where to ask for more.

use super::sidebar::ISSUES;
use super::theme::*;
use super::App;
use eframe::egui;
use egui_phosphor::regular as icons;

const DISCORD: &str = "https://discord.gg/J7TyUuZkH9";

/// Each question with its answer, one point to a line.
const QUESTIONS: &[(&str, &[&str])] = &[
    ("Why can't I connect this AI?", &[
        "Its official command-line tool has to be installed on this computer. Sign-ins on the AIs page shows what was found.",
        "You have to be signed in to that tool. Sign-ins on the AIs page can start the sign-in.",
        "\"Allow command-line AIs\" has to be on in Settings, Advanced. For an API provider it is \"Allow API providers\".",
    ]),
    ("It says an AI is past my usage limit", &[
        "That is the limit you set in Settings, AIs, or the one on your plan.",
        "Raise your limit, pick another AI, or use \"Go past the limit once\" under the message.",
    ]),
    ("Why won't the AI change my files?", &[
        "Choose a folder with the folder button under the message box, and set it to \"can edit\".",
        "With \"No folder\" or \"read only\" it can answer but not change anything.",
    ]),
    ("Why can't it see my picture?", &[
        "Only Claude and ChatGPT AIs can look at pictures. Pick one of those for that message.",
    ]),
    ("Voice does not hear me", &[
        "It uses the microphone Windows is set to. Its name shows while Hive Mind is listening.",
        "Pick another in Windows Settings under System, then Sound.",
        "Under Privacy & security, Microphone, desktop apps must be allowed to use it.",
        "Voice is on Windows only for now.",
    ]),
    ("A tool under Tools & MCP says disconnected", &[
        "The program it belongs to, such as Roblox Studio or Unity, has to be open with its MCP option switched on.",
        "Open the page again to check once more.",
    ]),
    ("Where are my chats and settings?", &[
        "On this computer, in %LOCALAPPDATA%\\Hive-Mind\\Workspace on Windows. Updates and reinstalls leave them alone.",
    ]),
    ("Does Hive Mind see my passwords?", &[
        "You sign in to Claude, ChatGPT, Gemini and Grok plans inside each company's own tool. Hive Mind is not given the password.",
    ]),
    ("How do I update?", &[
        "On Windows the app checks when it starts. You can also use Settings, App, Check for updates.",
    ]),
];

impl App {
    pub(super) fn support_page(&mut self, ui: &mut egui::Ui) {
        ui.heading("Support");
        intro(ui, "Get help, and read what common errors mean.");
        card(ui, |ui| {
            ui.strong("Get help");
            ui.horizontal_wrapped(|ui| {
                if ui.add(primary(&format!("{}  Join the Discord", icons::DISCORD_LOGO))).clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(DISCORD));
                }
                if ui.button(format!("{}  Report a bug", icons::BUG)).on_hover_text("Opens the project's issues on GitHub").clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(ISSUES));
                }
            });
        });
        ui.add_space(8.0);
        card(ui, |ui| {
            ui.strong("Common questions");
            for (question, answer) in QUESTIONS {
                egui::CollapsingHeader::new(*question).show(ui, |ui| {
                    for line in *answer {
                        ui.add(egui::Label::new(*line).wrap());
                    }
                });
            }
        });
    }
}

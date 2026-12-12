//! A small, per-chat toolbar. Commands create drafts and never send without the user.
use super::theme::*;
use eframe::egui;
use serde_json::Value;

#[derive(Default)]
pub(super) struct Band {
    pub level: Option<&'static str>,
    pub compact: bool,
    collapsed: bool,
    board: bool,
    calls: u64,
    prices: u64,
    reports: u64,
    tokens: u64,
    dollars: f64,
    millis: u64,
    recent: std::collections::VecDeque<String>,
}

impl Band {
    pub fn record(&mut self, t: &Value) {
        let n = |key: &str| t[key].as_u64().unwrap_or_default();
        if n("calls") == 0 { return; }
        self.calls += n("calls");
        self.prices += n("prices");
        self.reports += n("reports");
        self.tokens = self.tokens.saturating_add(n("tokens"));
        self.millis += n("agent_ms");
        self.dollars += t["cost_usd"].as_f64().unwrap_or_default();
        let tokens = if n("reports") == 0 { "—".into() } else { n("tokens").to_string() };
        self.recent.push_front(format!("{} calls  ·  {} tokens  ·  {:.1}s", n("calls"), tokens, n("agent_ms") as f64 / 1000.0));
        self.recent.truncate(8);
    }

    fn summary(&self) -> String {
        // A sum that leaves calls out says so.
        let part = |reported: u64| if reported < self.calls { format!(" ({reported} of {} calls)", self.calls) } else { String::new() };
        let cost = if self.prices == 0 { "—".into() } else { format!("$ {:.2}{}", self.dollars, part(self.prices)) };
        let tokens = if self.reports == 0 { "—".into() } else { format!("{}{}", self.tokens, part(self.reports)) };
        format!("Cost {cost}    ·    Tokens {tokens}    ·    Agent time {:.1}s    ·    {} calls",
            self.millis as f64 / 1000.0, self.calls)
    }

    pub fn show(&mut self, ui: &mut egui::Ui, enabled: bool, input: &mut String) {
        if self.collapsed {
            if ui.small_button("Show PonyTail").clicked() { self.collapsed = false; }
            return;
        }
        let current = self.level.unwrap_or(if enabled { "full" } else { "off" });
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new("PonyTail").small().color(HONEY));
            for level in ["off", "lite", "full", "ultra"] {
                if ui.selectable_label(current == level, level).on_hover_text("Override for this chat session").clicked() {
                    self.level = Some(level);
                }
            }
            if self.level.is_some() && ui.small_button("Reset").clicked() { self.level = None; }
            ui.separator();
            if ui.small_button("Copy").on_hover_text("Copy usage summary").clicked() { ui.ctx().copy_text(self.summary()); }
            for (title, draft) in [
                ("Review", "Review the current Git diff. Report concrete defects, missing tests and unnecessary complexity with file references. Do not edit files."),
                ("Audit", "Audit this repository for correctness, reliability, performance and unnecessary complexity. Rank findings by impact and include evidence. Do not edit files.")
            ] {
                if ui.small_button(title).on_hover_text("Prepare a request for you to edit and send").clicked() {
                    if !input.is_empty() { input.push_str("\n\n"); }
                    input.push_str(draft);
                }
            }
            ui.toggle_value(&mut self.board, "Board");
            ui.toggle_value(&mut self.compact, "Compact").on_hover_text("Use one quarter of the normal chat history budget on future turns. Saved messages stay intact.");
            if ui.small_button("Hide").clicked() { self.collapsed = true; }
        });
        ui.label(egui::RichText::new(self.summary()).small().color(MUTED))
            .on_hover_text(format!("Session totals for finished replies. Agent time sums parallel calls. Reported tokens: {}/{} calls. Reported cost: {}/{} calls. This is not a subscription bill.",
                self.reports, self.calls, self.prices, self.calls));
        if self.board {
            egui::ScrollArea::vertical().id_salt("turn-usage").max_height(96.0).show(ui, |ui| {
                ui.small("Recent replies · newest first");
                for line in &self.recent { ui.small(line); }
            });
        }
    }
}

#[test]
fn missing_price_is_not_free() {
    let mut band = Band::default();
    band.record(&serde_json::json!({"calls":1,"agent_ms":3000}));
    assert!(band.summary().contains("Cost —"));
    band.record(&serde_json::json!({"calls":2,"prices":1,"cost_usd":0.2,"tokens":42,"reports":1}));
    assert_eq!((band.calls,band.reports,band.tokens), (3,1,42));
    assert!(band.summary().contains("Tokens 42 (1 of 3 calls)") && band.summary().contains("$ 0.20 (1 of 3 calls)"), "{}", band.summary());
}

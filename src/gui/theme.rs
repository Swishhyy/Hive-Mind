//! Colors, text sizes and the few painted widgets the default egui style does not cover.

use eframe::egui::{self, pos2, vec2, Color32, CornerRadius, FontId, Sense, Stroke, TextStyle};

pub const HONEY: Color32 = Color32::from_rgb(248, 185, 64);
pub const CANVAS: Color32 = Color32::from_rgb(24, 24, 26);
pub const SIDEBAR: Color32 = Color32::from_rgb(18, 18, 20);
pub const FIELD: Color32 = Color32::from_rgb(32, 32, 36);
pub const SURFACE: Color32 = Color32::from_rgb(42, 42, 47);
pub const EDGE: Color32 = Color32::from_rgb(70, 68, 74);
pub const TEXT: Color32 = Color32::from_rgb(234, 232, 228);
pub const MUTED: Color32 = Color32::from_rgb(168, 164, 157);
pub const DANGER: Color32 = Color32::from_rgb(240, 120, 108);
pub const SELECTED: Color32 = Color32::from_rgb(72, 54, 24);
pub const OWN_MESSAGE: Color32 = Color32::from_rgb(63, 50, 29);

pub fn apply(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (TextStyle::Heading, FontId::proportional(22.0)),
            (TextStyle::Body, FontId::proportional(15.0)),
            (TextStyle::Button, FontId::proportional(14.5)),
            (TextStyle::Small, FontId::proportional(12.5)),
            (TextStyle::Monospace, FontId::monospace(13.5)),
        ].into();
        style.spacing.item_spacing = vec2(8.0, 8.0);
        style.spacing.button_padding = vec2(12.0, 6.0);
        style.spacing.interact_size.y = 32.0;
        style.spacing.icon_width = 18.0;
        style.spacing.icon_width_inner = 10.0;

        let visuals = &mut style.visuals;
        visuals.panel_fill = CANVAS;
        visuals.window_fill = FIELD;
        visuals.window_stroke = Stroke::new(1.0_f32, EDGE);
        // Text fields use this fill, so it has to stand apart from the page.
        visuals.extreme_bg_color = FIELD;
        visuals.hyperlink_color = Color32::from_rgb(130, 180, 255);
        visuals.selection.bg_fill = SELECTED;
        visuals.selection.stroke = Stroke::new(1.0_f32, HONEY);
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT);
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, EDGE);
        let hover = Color32::from_rgb(54, 53, 59);
        for (widget, fill, edge) in [
            (&mut visuals.widgets.inactive, SURFACE, EDGE),
            (&mut visuals.widgets.hovered, hover, Color32::from_rgb(125, 117, 104)),
            (&mut visuals.widgets.active, hover, HONEY),
            (&mut visuals.widgets.open, SURFACE, EDGE),
        ] {
            widget.bg_fill = fill;
            widget.weak_bg_fill = fill;
            widget.bg_stroke = Stroke::new(1.0_f32, edge);
            widget.fg_stroke = Stroke::new(1.0_f32, TEXT);
            widget.corner_radius = CornerRadius::same(5);
        }
    });
}

/// The one button on a screen that does the main thing.
pub fn primary(label: &str) -> egui::Button<'_> {
    egui::Button::new(egui::RichText::new(label).color(CANVAS).strong()).fill(HONEY).stroke(Stroke::NONE)
}

/// A left-aligned, full-width sidebar row. Long labels are cut to fit.
pub fn nav_item(ui: &mut egui::Ui, label: &str, selected: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, enabled, selected, label));
    if selected || response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect, 8.0, if selected { SELECTED } else { SURFACE });
    }
    let color = if selected { HONEY } else { TEXT };
    let mut job = egui::text::LayoutJob::simple_singleline(
        label.replace('\n', " "), TextStyle::Button.resolve(ui.style()), color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 20.0);
    let text = ui.fonts(|fonts| fonts.layout_job(job));
    ui.painter().galley(pos2(rect.left() + 10.0, rect.center().y - text.size().y / 2.0), text, color);
    response
}

/// A large two-line choice, clickable anywhere.
pub fn choice(ui: &mut egui::Ui, title: &str, detail: &str) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width().min(380.0), 70.0), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, title));
    let lit = response.hovered() || response.has_focus();
    ui.painter().rect(rect, 12.0, if lit { SURFACE } else { FIELD },
        Stroke::new(1.0_f32, if lit { HONEY } else { EDGE }), egui::StrokeKind::Inside);
    ui.painter().text(rect.left_top() + vec2(18.0, 14.0), egui::Align2::LEFT_TOP, title,
        FontId::proportional(17.0), TEXT);
    ui.painter().text(rect.left_top() + vec2(18.0, 42.0), egui::Align2::LEFT_TOP, detail,
        FontId::proportional(13.0), MUTED);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The built-in fonts have no hexagon, so the mark is painted.
pub fn logo(ui: &mut egui::Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let points = (0..6).map(|corner| {
        let angle = (60.0 * corner as f32 - 90.0).to_radians();
        rect.center() + vec2(angle.cos(), angle.sin()) * size * 0.45
    }).collect();
    ui.painter().add(egui::Shape::closed_line(points, Stroke::new((size / 11.0).max(1.8_f32), HONEY)));
}

/// A round send button with a painted arrow, for the same reason as the logo.
pub fn send_button(ui: &mut egui::Ui, enabled: bool) -> egui::Response {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(vec2(34.0, 34.0), sense);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, "Send message"));
    let fill = match (enabled, response.hovered()) {
        (false, _) => EDGE,
        (true, false) => HONEY,
        (true, true) => Color32::from_rgb(255, 204, 102),
    };
    let center = rect.center();
    ui.painter().circle_filled(center, 17.0, fill);
    let ink = Stroke::new(2.4_f32, if enabled { CANVAS } else { MUTED });
    let tip = center + vec2(0.0, -7.0);
    ui.painter().line_segment([center + vec2(0.0, 8.0), tip], ink);
    ui.painter().line_segment([center + vec2(-6.5, -0.5), tip], ink);
    ui.painter().line_segment([center + vec2(6.5, -0.5), tip], ink);
    response
}

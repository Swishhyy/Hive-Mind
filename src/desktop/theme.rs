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
/// Behind white words that cannot be missed.
pub const ALARM: Color32 = Color32::from_rgb(168, 44, 38);
pub const GOOD: Color32 = Color32::from_rgb(134, 205, 130);
pub const LINK: Color32 = Color32::from_rgb(130, 180, 255);

/// The font replies are written in, and its heavier face for bold text.
pub fn reply_font(size: f32, bold: bool) -> FontId {
    FontId::new(size, egui::FontFamily::Name(if bold { "reply-bold" } else { "reply" }.into()))
}

/// Windows' own text font reads better than the built-in one and has a bold face. Elsewhere
/// replies keep the built-in font, and bold is only brighter.
fn reply_fonts(fonts: &mut egui::FontDefinitions) {
    let built_in = fonts.families.get(&egui::FontFamily::Proportional).cloned().unwrap_or_default();
    let windows = std::env::var_os("SystemRoot").filter(|_| cfg!(windows)).map(std::path::PathBuf::from);
    for (name, file) in [("reply", "segoeui.ttf"), ("reply-bold", "seguisb.ttf")] {
        let mut faces = built_in.clone();
        if let Some(bytes) = windows.as_ref().and_then(|root| std::fs::read(root.join("Fonts").join(file)).ok()) {
            fonts.font_data.insert(name.into(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
            faces.insert(0, name.into());
        }
        fonts.families.insert(egui::FontFamily::Name(name.into()), faces);
    }
}

/// Room and rhythm shared by every right-click menu and its submenus.
pub fn menu(ui: &mut egui::Ui) {
    ui.set_min_width(220.0);
    let spacing = ui.spacing_mut();
    spacing.item_spacing.y = 2.0;
    spacing.button_padding = vec2(10.0, 6.0);
    spacing.interact_size.y = 30.0;
}

/// One choice in a menu, which closes when it is picked.
pub fn menu_item(ui: &mut egui::Ui, icon: &str, label: &str, color: Color32) -> bool {
    let clicked = ui.add(egui::Button::new(egui::RichText::new(format!("{icon}   {label}")).color(color))).clicked();
    if clicked { ui.close_menu(); }
    clicked
}

/// A quiet line at the top of a menu or under a list, saying what it is about.
pub fn menu_note(ui: &mut egui::Ui, text: &str) {
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        ui.add(egui::Label::new(egui::RichText::new(hive_mind::memory::truncate(text, 34)).small().color(MUTED)).extend());
    });
}

pub fn apply(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    let mut fonts = egui::FontDefinitions::default();
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    reply_fonts(&mut fonts);
    ctx.set_fonts(fonts);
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
        style.spacing.menu_margin = egui::Margin::same(6);

        let visuals = &mut style.visuals;
        visuals.panel_fill = CANVAS;
        visuals.window_fill = FIELD;
        visuals.window_stroke = Stroke::new(1.0_f32, EDGE);
        visuals.menu_corner_radius = CornerRadius::same(10);
        visuals.popup_shadow = egui::Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(130) };
        // Text fields use this fill, so it has to stand apart from the page.
        visuals.extreme_bg_color = FIELD;
        visuals.hyperlink_color = LINK;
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
    nav_icon(ui, "", label, selected)
}

/// A sidebar row with an icon in its own column, so the labels line up.
pub fn nav_icon(ui: &mut egui::Ui, icon: &str, label: &str, selected: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, enabled, selected, label));
    if selected || response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect, 8.0, if selected { SELECTED } else { SURFACE });
    }
    let color = if selected { HONEY } else { TEXT };
    let mut job = egui::text::LayoutJob::simple_singleline(
        label.replace('\n', " "), TextStyle::Button.resolve(ui.style()), color);
    let start = if icon.is_empty() { 10.0 } else { 36.0 };
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - start - 10.0);
    let text = ui.fonts(|fonts| fonts.layout_job(job));
    ui.painter().galley(pos2(rect.left() + start, rect.center().y - text.size().y / 2.0), text, color);
    if !icon.is_empty() {
        ui.painter().text(pos2(rect.left() + 19.0, rect.center().y), egui::Align2::CENTER_CENTER, icon,
            FontId::proportional(17.0), if selected { HONEY } else { MUTED });
    }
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

/// A page or list title with its actions against the right edge.
pub fn header(ui: &mut egui::Ui, title: &str, actions: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.heading(title);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), actions);
    });
}

/// The one plain line under a page or section heading saying what it is for.
pub fn intro(ui: &mut egui::Ui, text: &str) {
    ui.add(egui::Label::new(egui::RichText::new(text).color(MUTED)).wrap());
    ui.add_space(6.0);
}

/// A full-width panel holding one item of a list.
pub fn card(ui: &mut egui::Ui, contents: impl FnOnce(&mut egui::Ui)) {
    edged_card(ui, EDGE, contents);
}

/// A card whose border says something about it.
pub fn edged_card(ui: &mut egui::Ui, edge: Color32, contents: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new().fill(FIELD).stroke(Stroke::new(1.0_f32, edge)).corner_radius(10).inner_margin(12)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            contents(ui);
        });
}

/// One entry of a list as its own panel: a name, a line about it and an optional tag.
/// `accent` marks entries of a special kind.
pub fn list_row(ui: &mut egui::Ui, title: &str, detail: &str, tag: &str, accent: bool) -> egui::Response {
    status_row(ui, title, detail, tag, accent, None)
}

/// A `list_row` with a coloured dot and word under the tag, saying how the entry is doing.
pub fn status_row(ui: &mut egui::Ui, title: &str, detail: &str, tag: &str, accent: bool,
    status: Option<(&str, Color32)>) -> egui::Response {
    let height = if detail.is_empty() { 40.0 } else { 56.0 };
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, title));
    let lit = response.hovered() || response.has_focus();
    ui.painter().rect(rect, 10.0, if lit { SURFACE } else { FIELD },
        Stroke::new(1.0_f32, if lit { HONEY } else { EDGE }), egui::StrokeKind::Inside);
    if accent {
        let bar = egui::Rect::from_min_size(rect.left_top() + vec2(1.0, 9.0), vec2(3.0, height - 18.0));
        ui.painter().rect_filled(bar, 2.0, HONEY);
    }
    let line = |ui: &egui::Ui, text: &str, size: f32, color: Color32, width: f32| {
        let mut job = egui::text::LayoutJob::simple_singleline(text.replace('\n', " "), FontId::proportional(size), color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(width);
        ui.fonts(|fonts| fonts.layout_job(job))
    };
    let tag = (!tag.is_empty()).then(|| line(ui, tag, 12.5, if accent { HONEY } else { MUTED }, rect.width() / 2.0));
    let room = rect.width() - 28.0 - tag.as_ref().map_or(0.0, |text| text.size().x + 12.0);
    let name = line(ui, title, 15.5, if accent { HONEY } else { TEXT }, room);
    let left = rect.left() + 14.0;
    let top = if detail.is_empty() { rect.center().y - name.size().y / 2.0 } else { rect.top() + 9.0 };
    ui.painter().galley(pos2(left, top), name, TEXT);
    if let Some(tag) = tag {
        ui.painter().galley(pos2(rect.right() - 14.0 - tag.size().x, top + 1.0), tag, MUTED);
    }
    let status = status.map(|(text, color)| (line(ui, text, 12.5, color, rect.width() / 2.0), color));
    if !detail.is_empty() {
        let taken = status.as_ref().map_or(0.0, |(text, _)| text.size().x + 26.0);
        let about = line(ui, detail, 13.0, MUTED, rect.width() - 28.0 - taken);
        ui.painter().galley(pos2(left, rect.top() + 32.0), about, MUTED);
    }
    if let Some((text, color)) = status {
        let at = pos2(rect.right() - 14.0 - text.size().x, rect.top() + 32.0);
        ui.painter().circle_filled(pos2(at.x - 8.0, at.y + text.size().y / 2.0), 3.5, color);
        ui.painter().galley(at, text, color);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A switch between two named choices. `right` is true when the one on the right is chosen.
/// Returns true if it was changed.
pub fn either(ui: &mut egui::Ui, left: &str, right_label: &str, right: &mut bool) -> bool {
    let before = *right;
    ui.horizontal(|ui| {
        let name = |ui: &mut egui::Ui, text: &str, on: bool| {
            let color = if on { HONEY } else { MUTED };
            ui.add(egui::Label::new(egui::RichText::new(text).color(color).strong()).sense(Sense::click())).clicked()
        };
        if name(ui, left, !*right) { *right = false; }
        let (rect, response) = ui.allocate_exact_size(vec2(46.0, 24.0), Sense::click());
        response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, *right, right_label));
        if response.clicked() { *right = !*right; }
        let along = ui.ctx().animate_bool(response.id, *right);
        let lit = response.hovered() || response.has_focus();
        ui.painter().rect(rect, 12.0, SURFACE, Stroke::new(1.0_f32, if lit { HONEY } else { EDGE }), egui::StrokeKind::Inside);
        let center = pos2(egui::lerp((rect.left() + 12.0)..=(rect.right() - 12.0), along), rect.center().y);
        ui.painter().circle_filled(center, 8.0, HONEY);
        if name(ui, right_label, *right) { *right = true; }
    });
    before != *right
}

/// A small heading that splits a list into kinds.
pub fn group(ui: &mut egui::Ui, label: &str) {
    ui.add_space(10.0);
    ui.label(egui::RichText::new(label).small().strong().color(MUTED));
}

/// The label above a form field.
pub fn field(ui: &mut egui::Ui, label: &str) {
    ui.add_space(6.0);
    ui.label(egui::RichText::new(label).strong());
}

/// The app icon's honeycomb, painted so it stays sharp at any size. The shape matches
/// `honeycomb_icon`, which draws the window and tray icon.
pub fn logo(ui: &mut egui::Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let unit = size / 64.0;
    ui.painter().rect_filled(rect, CornerRadius::same((12.0 * unit).round() as u8), Color32::from_rgb(24, 22, 20));
    for (x, y) in [(32.0, 18.0), (19.0, 41.0), (45.0, 41.0)] {
        let points = (0..6).map(|corner| {
            let angle = (60.0 * corner as f32 - 90.0).to_radians();
            rect.left_top() + vec2(x, y) * unit + vec2(angle.cos(), angle.sin()) * 10.75 * unit
        }).collect();
        ui.painter().add(egui::Shape::closed_line(points, Stroke::new((3.9 * unit).max(1.6_f32), HONEY)));
    }
}

/// A round send button with a painted arrow, for the same reason as the logo.
/// Starts a new line when a menu button with this label would not fit on this one.
pub fn wrap_before(ui: &mut egui::Ui, label: &str) {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let width = ui.painter().layout_no_wrap(label.to_owned(), font, TEXT).size().x + 2.0 * ui.spacing().button_padding.x;
    if width > ui.available_size_before_wrap().x { ui.end_row(); }
}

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

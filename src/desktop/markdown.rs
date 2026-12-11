//! Shows the Markdown that AIs write: headings, lists, bold, code and tables.

use super::theme::*;
use eframe::egui::{self, pos2, text::LayoutJob, vec2, Color32, FontId, Sense, Stroke, TextFormat};

const SIZE: f32 = 15.5;
const BRIGHT: Color32 = Color32::from_rgb(255, 255, 255);
const CODE: Color32 = Color32::from_rgb(255, 214, 140);

#[derive(Debug, PartialEq)]
enum Block {
    Paragraph(String),
    Heading(usize, String),
    /// A list item. `number` is empty for a bullet.
    Item { depth: usize, number: String, text: String },
    Quote(String),
    Rule,
    Table(Vec<Vec<String>>),
    Code { language: String, code: String },
}

#[derive(Debug, Default, PartialEq, Clone)]
struct Span {
    text: String,
    bold: bool,
    italic: bool,
    code: bool,
    link: bool,
}

fn heading(line: &str) -> Option<(usize, &str)> {
    let level = line.bytes().take_while(|b| *b == b'#').count();
    let rest = line.get(level..)?.strip_prefix(' ')?;
    (1..=6).contains(&level).then(|| (level, rest.trim().trim_end_matches('#').trim_end()))
}

fn rule(line: &str) -> bool {
    let marks: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    marks.len() >= 3 && ['-', '*', '_'].iter().any(|mark| marks.chars().all(|c| c == *mark))
}

/// The number (empty for a bullet) and text of a list item.
fn item(line: &str) -> Option<(String, &str)> {
    for bullet in ["- ", "* ", "+ ", "• "] {
        if let Some(rest) = line.strip_prefix(bullet) { return Some((String::new(), rest)); }
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if !(1..=3).contains(&digits) { return None; }
    let rest = line[digits..].strip_prefix(". ").or_else(|| line[digits..].strip_prefix(") "))?;
    Some((format!("{}.", &line[..digits]), rest))
}

fn cells(line: &str) -> Vec<String> {
    let line = line.trim();
    let line = line.strip_prefix('|').unwrap_or(line);
    let line = line.strip_suffix('|').unwrap_or(line);
    line.split('|').map(|cell| cell.trim().to_owned()).collect()
}

/// The line under a table's headings, such as `|---|:--:|`.
fn divider(line: &str) -> bool {
    let line = line.trim();
    line.contains('-') && line.contains('|') && line.chars().all(|c| "|-: ".contains(c))
}

fn blocks(message: &str) -> Vec<Block> {
    fn flush(open: &mut Vec<&str>, found: &mut Vec<Block>) {
        if !open.is_empty() { found.push(Block::Paragraph(open.join("\n"))); }
        open.clear();
    }
    let mut found = Vec::new();
    let mut open = Vec::new();
    let mut lines = message.lines().peekable();
    while let Some(line) = lines.next() {
        let plain = line.trim();
        if let Some(language) = plain.strip_prefix("```") {
            flush(&mut open, &mut found);
            let indent = line.len() - line.trim_start().len();
            let mut code = Vec::new();
            // A reply cut off inside a fence is still code.
            for line in lines.by_ref() {
                if line.trim_start().strip_prefix("```").is_some_and(|rest| rest.trim().is_empty()) { break; }
                // A fence inside a list is indented, and so is everything in it.
                let extra = line.bytes().take(indent).take_while(|b| *b == b' ').count();
                code.push(&line[extra..]);
            }
            found.push(Block::Code { language: language.trim().to_owned(), code: code.join("\n") });
        } else if plain.is_empty() {
            flush(&mut open, &mut found);
        } else if let Some((level, text)) = heading(plain) {
            flush(&mut open, &mut found);
            found.push(Block::Heading(level, text.to_owned()));
        } else if rule(plain) {
            flush(&mut open, &mut found);
            found.push(Block::Rule);
        } else if plain.starts_with('|') && lines.peek().is_some_and(|next| divider(next)) {
            flush(&mut open, &mut found);
            lines.next();
            let mut rows = vec![cells(plain)];
            while let Some(row) = lines.next_if(|next| next.trim().starts_with('|')) { rows.push(cells(row)); }
            found.push(Block::Table(rows));
        } else if let Some((number, text)) = item(plain) {
            flush(&mut open, &mut found);
            let indent = line.chars().take_while(|c| c.is_whitespace()).map(|c| if c == '\t' { 4 } else { 1 }).sum::<usize>();
            found.push(Block::Item { depth: (indent / 2).min(3), number, text: text.to_owned() });
        } else if let Some(text) = plain.strip_prefix('>') {
            flush(&mut open, &mut found);
            let text = text.strip_prefix(' ').unwrap_or(text);
            match found.last_mut() {
                Some(Block::Quote(quote)) => { quote.push('\n'); quote.push_str(text); }
                _ => found.push(Block::Quote(text.to_owned())),
            }
        } else {
            match found.last_mut() {
                // An indented line carries on the list item above it.
                Some(Block::Item { text, .. }) if open.is_empty() && line.starts_with([' ', '\t']) => {
                    text.push('\n');
                    text.push_str(plain);
                }
                _ => open.push(line.trim_end()),
            }
        }
    }
    flush(&mut open, &mut found);
    found
}

/// Where `mark` closes, looking past anything in backticks.
fn closing(text: &[char], from: usize, mark: &[char]) -> Option<usize> {
    let mut at = from;
    let mut code = false;
    while at < text.len() {
        if text[at] == '`' { code = !code; }
        else if !code && text[at..].starts_with(mark) && at > from && !text[at - 1].is_whitespace() {
            // A single star is not the first half of a double one.
            if mark.len() == 1 && text.get(at + 1) == Some(&mark[0]) { at += 2; continue; }
            return Some(at);
        }
        at += 1;
    }
    None
}

/// Splits a line into runs of one style. Marks without a partner are left as written.
fn spans(source: &str) -> Vec<Span> {
    fn push(found: &mut Vec<Span>, style: &Span, text: &str) {
        match found.last_mut() {
            Some(last) if (last.bold, last.italic, last.code, last.link) == (style.bold, style.italic, style.code, style.link) => {
                last.text.push_str(text);
            }
            _ => found.push(Span { text: text.to_owned(), ..style.clone() }),
        }
    }
    let text: Vec<char> = source.chars().collect();
    let (mut found, mut style) = (Vec::new(), Span::default());
    let (mut bold_end, mut italic_end) = (None, None);
    let mut at = 0;
    while at < text.len() {
        let next = text.get(at + 1).copied();
        if bold_end == Some(at) {
            style.bold = false;
            bold_end = None;
            at += 2;
        } else if italic_end == Some(at) {
            style.italic = false;
            italic_end = None;
            at += 1;
        } else if text[at] == '\\' && next.is_some_and(|c| "\\`*_[]()#".contains(c)) {
            push(&mut found, &style, &text[at + 1].to_string());
            at += 2;
        } else if text[at] == '`' {
            match text[at + 1..].iter().position(|c| *c == '`') {
                Some(length) if length > 0 => {
                    let code: String = text[at + 1..at + 1 + length].iter().collect();
                    push(&mut found, &Span { code: true, ..style.clone() }, &code);
                    at += length + 2;
                }
                _ => { push(&mut found, &style, "`"); at += 1; }
            }
        } else if text[at..].starts_with(&['*', '*']) {
            let end = (bold_end.is_none() && text.get(at + 2).is_some_and(|c| !c.is_whitespace()))
                .then(|| closing(&text, at + 2, &['*', '*'])).flatten();
            match end {
                Some(end) => { style.bold = true; bold_end = Some(end); }
                None => push(&mut found, &style, "**"),
            }
            at += 2;
        } else if text[at] == '*' {
            // Not a multiplication sign or a file pattern.
            let opens = italic_end.is_none() && next.is_some_and(|c| !c.is_whitespace())
                && (at == 0 || !text[at - 1].is_alphanumeric());
            match opens.then(|| closing(&text, at + 1, &['*'])).flatten() {
                Some(end) => { style.italic = true; italic_end = Some(end); }
                None => push(&mut found, &style, "*"),
            }
            at += 1;
        } else if let Some((label, url, length)) = (text[at] == '[').then(|| link(&text[at..])).flatten() {
            push(&mut found, &Span { link: true, ..style.clone() }, &label);
            // The address stays visible, so a link cannot pass for somewhere else.
            if label != url { push(&mut found, &style, &format!(" ({url})")); }
            at += length;
        } else {
            push(&mut found, &style, &text[at].to_string());
            at += 1;
        }
    }
    found
}

/// `[label](address)`: both parts, and how many characters they took.
fn link(text: &[char]) -> Option<(String, String, usize)> {
    let middle = text.iter().position(|c| *c == ']')?;
    if text.get(middle + 1) != Some(&'(') { return None; }
    let end = middle + text[middle..].iter().position(|c| *c == ')')?;
    let label: String = text[1..middle].iter().collect();
    let url: String = text[middle + 2..end].iter().collect();
    let usable = !label.is_empty() && !url.is_empty() && !url.contains(char::is_whitespace);
    usable.then(|| (label.replace('`', ""), url, end + 1))
}

fn job(source: &str, size: f32, color: Color32, strong: bool) -> LayoutJob {
    let mut job = LayoutJob::default();
    for span in spans(source) {
        let bold = strong || span.bold;
        let font = if span.code { FontId::monospace(size - 1.5) } else { reply_font(size, bold) };
        let color = if span.code { CODE } else if span.link { LINK } else if bold { BRIGHT } else { color };
        job.append(&span.text, 0.0, TextFormat {
            font_id: font,
            color,
            italics: span.italic,
            background: if span.code { SURFACE } else { Color32::TRANSPARENT },
            line_height: Some(size * 1.45),
            valign: egui::Align::Center,
            ..Default::default()
        });
    }
    job
}

fn text(ui: &mut egui::Ui, job: LayoutJob) {
    ui.add(egui::Label::new(job).wrap().selectable(true));
}

/// Draws a whole reply. The caller gives each reply its own id.
pub(super) fn show(ui: &mut egui::Ui, message: &str) {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 5.0;
        // Rows are as tall as their text, not as tall as a button.
        ui.spacing_mut().interact_size.y = 0.0;
        let mut previous_item = false;
        for (index, block) in blocks(message).into_iter().enumerate() {
            let is_item = matches!(block, Block::Item { .. });
            if index > 0 && !(is_item && previous_item) { ui.add_space(6.0); }
            previous_item = is_item;
            match block {
                Block::Paragraph(source) => text(ui, job(&source, SIZE, TEXT, false)),
                Block::Heading(level, source) => {
                    if index > 0 { ui.add_space(6.0); }
                    let size = match level { 1 => 20.0, 2 => 18.0, _ => 16.5 };
                    text(ui, job(&source, size, BRIGHT, true));
                }
                Block::Item { depth, number, text: source } => list_item(ui, depth, &number, &source),
                Block::Quote(source) => {
                    let inner = egui::Frame::new().inner_margin(egui::Margin { left: 14, ..Default::default() })
                        .show(ui, |ui| text(ui, job(&source, SIZE, MUTED, false)));
                    let rect = inner.response.rect;
                    ui.painter().rect_filled(egui::Rect::from_min_size(rect.left_top(), vec2(3.0, rect.height())), 2.0, EDGE);
                }
                Block::Rule => { ui.separator(); }
                Block::Table(rows) => table(ui, index, &rows),
                Block::Code { language, code } => code_block(ui, index, &language, &code),
            }
        }
    });
}

fn list_item(ui: &mut egui::Ui, depth: usize, number: &str, source: &str) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(4.0 + 20.0 * depth as f32);
        let (rect, _) = ui.allocate_exact_size(vec2(24.0, SIZE * 1.45), Sense::hover());
        if number.is_empty() {
            let center = pos2(rect.left() + 6.0, rect.center().y);
            if depth == 0 { ui.painter().circle_filled(center, 2.8, HONEY); }
            else { ui.painter().circle_stroke(center, 2.5, Stroke::new(1.2_f32, HONEY)); }
        } else {
            ui.painter().text(pos2(rect.right() - 7.0, rect.center().y), egui::Align2::RIGHT_CENTER, number,
                reply_font(SIZE - 1.0, true), HONEY);
        }
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            text(ui, job(source, SIZE, TEXT, false));
        });
    });
}

fn table(ui: &mut egui::Ui, index: usize, rows: &[Vec<String>]) {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
    let width = ((ui.available_width() - 24.0) / columns as f32 - 16.0).max(60.0);
    egui::Frame::new().fill(FIELD).stroke(Stroke::new(1.0_f32, EDGE)).corner_radius(10).inner_margin(12).show(ui, |ui| {
        egui::ScrollArea::horizontal().id_salt(("table", index)).show(ui, |ui| {
            egui::Grid::new(("grid", index)).num_columns(columns).max_col_width(width).spacing(vec2(16.0, 8.0))
                .show(ui, |ui| for (number, row) in rows.iter().enumerate() {
                    for column in 0..columns {
                        let cell = row.get(column).map_or("", String::as_str);
                        text(ui, job(cell, SIZE - 1.0, TEXT, number == 0));
                    }
                    ui.end_row();
                });
        });
    });
}

fn code_block(ui: &mut egui::Ui, index: usize, language: &str, code: &str) {
    egui::Frame::new().fill(SIDEBAR).stroke(Stroke::new(1.0_f32, EDGE)).corner_radius(10).inner_margin(12).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(language).small().color(MUTED));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let copy = egui::Button::new(egui::RichText::new("Copy code").small().color(MUTED)).frame(false);
                if ui.add(copy).clicked() { ui.ctx().copy_text(code.to_owned()); }
            });
        });
        egui::ScrollArea::horizontal().id_salt(("code", index)).show(ui, |ui| {
            ui.add(egui::Label::new(egui::RichText::new(code).monospace()).extend().selectable(true));
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(language: &str, code: &str) -> Block {
        Block::Code { language: language.into(), code: code.into() }
    }

    fn paragraph(text: &str) -> Block {
        Block::Paragraph(text.into())
    }

    /// Each run as its text, with a letter for its style.
    fn runs(source: &str) -> Vec<(String, &'static str)> {
        spans(source).into_iter().map(|span| {
            let style = if span.code { "code" } else if span.link { "link" } else if span.bold { "bold" }
                else if span.italic { "italic" } else { "" };
            (span.text, style)
        }).collect()
    }

    #[test]
    fn separates_code_from_prose() {
        assert_eq!(blocks("Before\n\n```lua\nlocal a\n\n  return a\n```\nAfter"),
            vec![paragraph("Before"), code("lua", "local a\n\n  return a"), paragraph("After")]);
        assert_eq!(blocks("```\nunfinished"), vec![code("", "unfinished")]);
        assert_eq!(blocks("  ```sh\n  ls\n    -a\n  ```"), vec![code("sh", "ls\n  -a")]);
        assert_eq!(blocks("plain\nstill plain"), vec![paragraph("plain\nstill plain")]);
    }

    #[test]
    fn reads_headings_lists_quotes_and_tables() {
        let item = |depth, number: &str, text: &str| Block::Item { depth, number: number.into(), text: text.into() };
        let reply = "## Plan\n**1. Identify needs (Sonnet)**\n1. Look\n   at the code\n2. Fix\n  - one part\n\n> careful\n> here\n\n---\n| AI | Job |\n|----|:---:|\n| Claude | review |\n2026 was a year.";
        assert_eq!(blocks(reply), vec![
            Block::Heading(2, "Plan".into()),
            paragraph("**1. Identify needs (Sonnet)**"),
            item(0, "1.", "Look\nat the code"),
            item(0, "2.", "Fix"),
            item(1, "", "one part"),
            Block::Quote("careful\nhere".into()),
            Block::Rule,
            Block::Table(vec![vec!["AI".into(), "Job".into()], vec!["Claude".into(), "review".into()]]),
            paragraph("2026 was a year."),
        ]);
        assert_eq!(blocks("#hashtag"), vec![paragraph("#hashtag")]);
    }

    #[test]
    fn styles_only_marks_that_have_a_partner() {
        let run = |text: &str, style| (text.to_owned(), style);
        assert_eq!(runs("Use **AQML** with `a**b` now"),
            vec![run("Use ", ""), run("AQML", "bold"), run(" with ", ""), run("a**b", "code"), run(" now", "")]);
        assert_eq!(runs("**1. Pick (Sonnet)**"), vec![run("1. Pick (Sonnet)", "bold")]);
        assert_eq!(runs("an *important* step"), vec![run("an ", ""), run("important", "italic"), run(" step", "")]);
        for plain in ["2 * 3 * 4", "snake_case_name and __init__", "**never closed", "a ` tick", "[1] note", "src/*.rs and *.md"] {
            assert_eq!(runs(plain), vec![run(plain, "")], "{plain}");
        }
        assert_eq!(runs("see [the docs](https://example.com/a)"),
            vec![run("see ", ""), run("the docs", "link"), run(" (https://example.com/a)", "")]);
        assert_eq!(runs(r"\*literal\*"), vec![run("*literal*", "")]);
    }
}

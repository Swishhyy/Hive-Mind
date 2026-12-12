//! The team's flow as a chart on the Team page: boxes to drag, and a panel for the picked one.
//! Everything the chart does can also be done from the box list and that panel, by keyboard.

use super::{providers::{add_role, chosen, holders, is_lead, set_preferred, Kind as Tool}, theme::*, App, Page};
use eframe::egui::{self, pos2, vec2, Color32, Pos2, Rect, Stroke};
use hive_mind::{flow::{Edge, Flow, Kind, Node, When}, library::ORCHESTRATOR};
use serde_json::{json, Value};

const BOX: egui::Vec2 = egui::Vec2::new(150.0, 56.0);
const HEIGHT: f32 = 340.0;
/// Below this window width the panel sits under the chart instead of beside it.
const WIDE: f32 = 1100.0;

#[derive(Default)]
pub(super) struct Editor {
    /// Changes not kept yet: a box being dragged, words being typed, or a flow that cannot
    /// run as drawn.
    draft: Option<Flow>,
    pub(super) picked: Option<String>,
    /// The part of the chart in view. None fits everything.
    view: Option<Rect>,
    /// Where the chart was last drawn, which layout tests leave out.
    pub(super) area: Option<Rect>,
    arrow_when: When,
    arrow_to: String,
    confirm_delete: bool,
    /// A suggested flow is being looked at; true lets a local model lead.
    pub(super) proposal: Option<bool>,
}

fn title(node: &Node) -> String {
    match node.kind {
        Kind::Step => node.role.clone(),
        Kind::Checks => "Checks".into(),
        Kind::Done => "Done".into(),
    }
}

/// A name no other box has, made from what the box is.
fn free_id(flow: &Flow, from: &str) -> String {
    let base: String = from.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c.to_ascii_lowercase() } else { '-' }).take(40).collect();
    let base = if base.is_empty() { "box".to_owned() } else { base };
    std::iter::once(base.clone()).chain((2..).map(|n| format!("{base}-{n}")))
        .find(|id| flow.node(id).is_none()).unwrap_or_default()
}

/// Puts a new box to the right of the rest and returns its name.
fn add_box(flow: &mut Flow, kind: Kind, role: &str) -> String {
    let id = free_id(flow, match kind { Kind::Step => role, Kind::Checks => "checks", Kind::Done => "done" });
    let x = flow.nodes.iter().map(|node| node.x + BOX.x + 50.0).fold(0.0, f32::max);
    let y = flow.nodes.iter().find(|node| node.start).map_or(0.0, |node| node.y);
    let start = !flow.nodes.iter().any(|node| node.start) && kind != Kind::Done;
    flow.nodes.push(Node { id: id.clone(), kind, role: role.into(), start, x, y, ..Node::default() });
    id
}

fn remove_box(flow: &mut Flow, id: &str) {
    flow.nodes.retain(|node| node.id != id);
    flow.edges.retain(|edge| edge.from != id && edge.to != id);
}

/// One step and Done, for drawing from scratch.
fn blank() -> Flow {
    let mut flow = Flow::default();
    let step = add_box(&mut flow, Kind::Step, "coder");
    let done = add_box(&mut flow, Kind::Done, "");
    flow.edges.push(Edge { from: step, to: done, when: When::Then });
    flow
}

/// Plan, build, check, review, with anything that fails going back to be built again.
fn usual() -> Flow {
    let node = |id: &str, kind: Kind, role: &str, x: f32, y: f32| Node {
        id: id.into(), kind, role: role.into(), start: id == "plan", x, y, ..Node::default()
    };
    let edge = |from: &str, to: &str, when: When| Edge { from: from.into(), to: to.into(), when };
    Flow {
        off: false,
        nodes: vec![node("plan", Kind::Step, "planner", 0.0, 0.0), node("build", Kind::Step, "coder", 210.0, 0.0),
            node("checks", Kind::Checks, "", 420.0, 0.0), node("review", Kind::Step, "reviewer", 420.0, 140.0),
            node("done", Kind::Done, "", 210.0, 140.0)],
        edges: vec![edge("plan", "build", When::Then), edge("build", "checks", When::Then),
            edge("checks", "review", When::Passed), edge("checks", "build", When::Failed),
            edge("review", "done", When::Approved), edge("review", "build", When::Changes)],
    }
}

/// An AI as the suggestion sees it.
struct Member {
    name: String,
    tool: Tool,
    plan: String,
}

impl Member {
    /// Bigger plans are leaned on first. Ones a tool does not report count the same.
    fn rank(&self) -> u8 {
        let has = |word: &str| self.plan.to_ascii_lowercase().contains(word);
        match self.tool {
            // Local models and paid keys are not leaned on for the heavy work.
            Tool::Ollama | Tool::Api | Tool::Custom => 0,
            _ if has("api key") => 0,
            Tool::Claude if has("max") => 5,
            Tool::Codex if has("pro") => 4,
            Tool::Claude if has("pro") => 3,
            Tool::Codex if has("plus") => 2,
            _ => 1,
        }
    }

    /// Whether it can change the user's files.
    fn edits(&self) -> bool {
        matches!(self.tool, Tool::Claude | Tool::Codex | Tool::Gemini)
    }

    fn shown(&self) -> String {
        let tool = match self.tool {
            Tool::Claude => "Claude", Tool::Codex => "ChatGPT", Tool::Grok => "Grok", Tool::Gemini => "Gemini",
            Tool::Ollama => "local model", Tool::Api => "API key", Tool::Custom => "custom",
        };
        let plan = if self.plan.is_empty() { String::new() } else { format!(" {}", self.plan) };
        format!("{} ({tool}{plan})", self.name)
    }
}

fn members(config: &Value, accounts: &Value) -> Vec<Member> {
    config["agents"].as_object().into_iter().flatten().map(|(name, agent)| {
        let provider = &agent["provider"];
        let tool = Tool::of(provider);
        let key = match tool { Tool::Claude => "claude", Tool::Codex => "codex", Tool::Grok => "grok", Tool::Gemini => "gemini", _ => "" };
        let plan = accounts["accounts"].as_array().into_iter().flatten()
            .find(|entry| entry["tool"] == key && entry["account"].as_str() == provider["account"].as_str())
            .and_then(|entry| entry["plan"].as_str()).unwrap_or_default().to_owned();
        Member { name: name.clone(), tool, plan }
    }).collect()
}

/// The settings with the usual flow and the roles it needs handed out by plan, and who
/// would do what, in words. Permissions are left as they are.
fn suggest(config: &Value, accounts: &Value, local_leads: bool) -> Option<(Value, Vec<String>)> {
    let members = members(config, accounts);
    // Stages go to sign-ins, or to local models when there is nothing else. Never to a paid key.
    let mut able: Vec<&Member> = members.iter().filter(|member| member.rank() > 0).collect();
    if able.is_empty() { able = members.iter().filter(|member| member.tool == Tool::Ollama).collect(); }
    // The first name wins a tie, so the same setup is always suggested the same way.
    let best = |score: &dyn Fn(&Member) -> (bool, bool, u8)| able.iter().copied().rev().max_by_key(|member| score(member));
    let builder = best(&|m| (m.edits(), true, m.rank()))?;
    let planner = best(&|m| (true, m.edits(), m.rank()))?;
    let other = |m: &Member| m.name != builder.name;
    let reviewer = best(&|m| (other(m), other(m) && m.tool != builder.tool, m.rank()))?;
    let mut config = config.clone();
    for (member, role) in [(planner, "planner"), (builder, "coder"), (reviewer, "reviewer")] {
        add_role(&mut config, &member.name, role);
    }
    let local = members.iter().find(|member| member.tool == Tool::Ollama);
    if let Some(local) = local.filter(|_| local_leads) {
        add_role(&mut config, &local.name, ORCHESTRATOR);
    } else if chosen(&config, ORCHESTRATOR).is_none() {
        add_role(&mut config, &planner.name, ORCHESTRATOR);
    }
    let head = chosen(&config, ORCHESTRATOR)?;
    let head = members.iter().find(|member| member.name == head)?;
    let lines = vec![
        format!("{} answers small questions and writes the replies", head.shown()),
        format!("{} plans", planner.shown()),
        format!("{} builds", builder.shown()),
        format!("{} reviews, after your folder's checks", reviewer.shown()),
        "Failed checks and changes asked in review go back to be built again.".into(),
    ];
    if !config["team"].is_object() { config["team"] = json!({}); }
    config["team"]["flow"] = json!(usual());
    Some((config, lines))
}

/// Everything drawn, boxes and arrows, with a little room around it.
fn bounds(flow: &Flow) -> Rect {
    let mut all = Rect::NOTHING;
    for node in &flow.nodes {
        all = all.union(Rect::from_min_size(pos2(node.x, node.y), BOX));
    }
    for (_, points) in curves(flow) {
        for point in points { all.extend_with(point); }
    }
    if !all.is_positive() { all = Rect::from_min_size(Pos2::ZERO, BOX); }
    all.expand(24.0)
}

/// The curve of an arrow: between rows top to bottom, along a row side to side. Ones that
/// send work back along a row loop over it, clear of the arrows between rows.
fn curve(from: Rect, to: Rect, back: bool) -> [Pos2; 4] {
    if to.top() > from.bottom() || to.bottom() < from.top() {
        let down = to.top() > from.bottom();
        let (start, end) = if down { (from.center_bottom(), to.center_top()) } else { (from.center_top(), to.center_bottom()) };
        let pull = vec2(0.0, (end.y - start.y) / 2.0);
        [start, start + pull, end - pull, end]
    } else if !back && (to.left() > from.right() || to.right() < from.left()) {
        let (start, end) = if to.left() > from.right() { (from.right_center(), to.left_center()) }
            else { (from.left_center(), to.right_center()) };
        let pull = vec2((end.x - start.x) / 2.0, 0.0);
        [start, start + pull, end - pull, end]
    } else {
        let over = from.top().min(to.top()) - 50.0;
        let (start, end) = (from.center_top(), to.center_top());
        [start, pos2(start.x, over), pos2(end.x, over), end]
    }
}

fn colour(when: When) -> Color32 {
    match when {
        When::Then => MUTED,
        When::Approved | When::Passed => GOOD,
        When::Changes | When::Failed => DANGER,
        When::Unavailable => HONEY,
    }
}

fn curves(flow: &Flow) -> impl Iterator<Item = (&Edge, [Pos2; 4])> {
    let rect = |id: &str| flow.node(id).map(|node| Rect::from_min_size(pos2(node.x, node.y), BOX));
    flow.edges.iter().filter_map(move |edge| {
        Some((edge, curve(rect(&edge.from)?, rect(&edge.to)?, matches!(edge.when, When::Changes | When::Failed))))
    })
}

fn arrows(painter: &egui::Painter, flow: &Flow) {
    for (edge, points) in curves(flow) {
        let stroke = Stroke::new(1.5_f32, colour(edge.when));
        painter.add(egui::epaint::CubicBezierShape::from_points_stroke(points, false, Color32::TRANSPARENT, stroke));
        let [_, a, b, end] = points;
        let along = (end - b).normalized();
        let side = vec2(-along.y, along.x) * 4.0;
        painter.add(egui::Shape::convex_polygon(
            vec![end, end - along * 9.0 + side, end - along * 9.0 - side], colour(edge.when), Stroke::NONE));
        if edge.when != When::Then {
            let middle = (points[0].to_vec2() + a.to_vec2() * 3.0 + b.to_vec2() * 3.0 + end.to_vec2()) / 8.0;
            // Above a level arrow, so the words do not sit on the line.
            let place = if (points[0].y - end.y).abs() < 1.0 { egui::Align2::CENTER_BOTTOM } else { egui::Align2::CENTER_CENTER };
            painter.text(middle.to_pos2(), place, edge.when.label(),
                egui::FontId::proportional(11.0), colour(edge.when));
        }
    }
}

impl App {
    fn flow_shown(&self) -> Option<Flow> {
        self.flow.draft.clone().or_else(|| {
            let saved = self.config.as_ref()?["team"].get("flow")?.clone();
            serde_json::from_value::<Flow>(saved).ok().filter(|flow| !flow.nodes.is_empty())
        })
    }

    /// Whether real work goes through the drawn flow.
    pub(super) fn flow_on(&self) -> bool {
        self.flow_shown().is_some_and(|flow| flow.active())
    }

    fn put_flow(&mut self, ctx: &egui::Context, flow: Option<&Flow>) {
        let Some(mut config) = self.config.clone() else { return };
        if !config["team"].is_object() { config["team"] = json!({}); }
        match flow {
            Some(flow) => config["team"]["flow"] = json!(flow),
            None => { if let Some(team) = config["team"].as_object_mut() { team.remove("flow"); } }
        }
        self.flow.draft = None;
        self.save_config(ctx, config);
    }

    /// Keeps a finished change, unless the flow cannot run as it is drawn now.
    pub(super) fn settle_flow(&mut self, ctx: &egui::Context, holding: bool) {
        let Some(draft) = self.flow.draft.clone() else { return };
        if !holding && draft.check().is_ok() { self.put_flow(ctx, Some(&draft)); }
    }

    fn change_flow(&mut self, before: &Flow, after: Flow) {
        if after != *before { self.flow.draft = Some(after); }
    }

    /// The panel beside the chart, when the window is wide enough for one.
    pub(super) fn flow_side_panel(&mut self, ctx: &egui::Context) {
        if self.page != Page::Team || self.share.is_some() || ctx.screen_rect().width() < WIDE { return; }
        let Some(flow) = self.flow_shown() else { return };
        if self.flow.picked.as_deref().and_then(|id| flow.node(id)).is_none() { return; }
        egui::SidePanel::right("flow-box").exact_width(300.0).resizable(false).show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                let mut after = flow.clone();
                ui.add_enabled_ui(!self.replying(), |ui| self.box_panel(ui, ctx, &mut after));
                self.change_flow(&flow, after);
            });
        });
    }

    pub(super) fn flow_card(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let replying = self.replying();
        card(ui, |ui| {
            ui.strong("How work flows");
            if self.flow.proposal.is_some() {
                self.proposal_view(ui, ctx);
                return;
            }
            let Some(flow) = self.flow_shown() else {
                intro(ui, "The orchestrator decides who does what. Draw your own stages to have real work go through them every time, such as build, check and review.");
                ui.add_enabled_ui(!replying, |ui| ui.horizontal_wrapped(|ui| {
                    if ui.add(primary("Suggest a flow")).on_hover_text("Built from the plans your AIs report").clicked() {
                        self.flow.proposal = Some(true);
                    }
                    if ui.button("Start blank").clicked() {
                        self.flow.view = None;
                        self.put_flow(ctx, Some(&blank()));
                    }
                }));
                return;
            };
            intro(ui, "Small questions are still answered by the orchestrator. Anything it hands out goes through these boxes.");
            let mut after = flow.clone();
            ui.add_enabled_ui(!replying, |ui| {
                self.flow_buttons(ui, ctx, &mut after);
                self.chart(ui, &mut after);
                if let Err(why) = after.check() {
                    ui.add(egui::Label::new(egui::RichText::new(format!("Not saved yet: {why}.")).color(DANGER)).wrap());
                }
                ui.horizontal_wrapped(|ui| {
                    ui.label(egui::RichText::new("Boxes:").color(MUTED));
                    for node in &after.nodes {
                        let on = self.flow.picked.as_deref() == Some(node.id.as_str());
                        if ui.selectable_label(on, title(node)).clicked() {
                            self.flow.picked = (!on).then(|| node.id.clone());
                        }
                    }
                });
                if ui.ctx().screen_rect().width() < WIDE && self.flow.picked.as_deref().is_some_and(|id| after.node(id).is_some()) {
                    ui.separator();
                    self.box_panel(ui, ctx, &mut after);
                }
            });
            // Deleting the whole flow has already saved.
            if self.flow_shown().is_some() {
                self.change_flow(&flow, after);
            }
        });
        let holding = ctx.input(|input| input.pointer.any_down()) || ctx.wants_keyboard_input();
        self.settle_flow(ctx, holding);
    }

    /// What the suggested flow would change, before anything is.
    fn proposal_view(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(mut local_leads) = self.flow.proposal else { return };
        let Some(config) = self.config.clone() else { return };
        if self.accounts.is_null() {
            intro(ui, "Checking which plans you have…");
            if ui.button("Not now").clicked() { self.flow.proposal = None; }
            return;
        }
        let local = members(&config, &self.accounts).into_iter().find(|member| member.tool == Tool::Ollama);
        if let Some(local) = &local {
            ui.checkbox(&mut local_leads, format!("Let {} answer small questions, at no cost", local.name));
            self.flow.proposal = Some(local_leads);
        }
        let suggested = suggest(&config, &self.accounts, local_leads);
        if let Some((_, lines)) = &suggested {
            intro(ui, "Plan, build, check, review. Bigger plans do more of the work:");
            for line in lines { ui.add(egui::Label::new(format!("•  {line}")).wrap()); }
        } else {
            intro(ui, "This needs a Claude, ChatGPT, Gemini or Grok sign-in, or a local model. Paid API keys are not picked for you.");
        }
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            if let Some((suggested, _)) = suggested {
                if ui.add_enabled(!self.replying(), primary("Use it")).clicked() {
                    self.flow = Default::default();
                    self.save_config(ctx, suggested);
                }
            }
            if ui.button("Not now").clicked() { self.flow.proposal = None; }
        });
    }

    fn flow_buttons(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, flow: &mut Flow) {
        ui.horizontal_wrapped(|ui| {
            let mut on = !flow.off;
            if ui.checkbox(&mut on, "Use this flow").changed() { flow.off = !on; }
            if ui.button("Add step").clicked() {
                self.flow.picked = Some(add_box(flow, Kind::Step, "coder"));
                self.flow.view = None;
            }
            if ui.button("Add checks").on_hover_text("Runs the checks set for your folder").clicked() {
                self.flow.picked = Some(add_box(flow, Kind::Checks, ""));
                self.flow.view = None;
            }
            if ui.button("Fit").on_hover_text("Show every box").clicked() { self.flow.view = None; }
            if ui.button("Suggest").on_hover_text("Look at a flow built from your plans before replacing this one").clicked() {
                self.flow.proposal = Some(true);
            }
            if self.flow.confirm_delete {
                if ui.button(egui::RichText::new("Really delete").color(DANGER)).clicked() {
                    self.flow.confirm_delete = false;
                    self.flow.picked = None;
                    self.put_flow(ctx, None);
                }
                if ui.button("Keep it").clicked() { self.flow.confirm_delete = false; }
            } else if ui.button("Delete flow").clicked() {
                self.flow.confirm_delete = true;
            }
        });
    }

    fn chart(&mut self, ui: &mut egui::Ui, flow: &mut Flow) {
        let goes_first: Vec<String> = flow.nodes.iter().map(|node| match (node.kind, &self.config) {
            (Kind::Step, Some(config)) => chosen(config, &node.role)
                .or_else(|| holders(config, &node.role).first().cloned()).unwrap_or_else(|| "no AI yet".into()),
            (Kind::Checks, _) => "your folder's checks".into(),
            (Kind::Done, _) => "orchestrator answers".into(),
            _ => String::new(),
        }).collect();
        let view = self.flow.view.get_or_insert_with(|| bounds(flow));
        let height = (ui.ctx().screen_rect().height() * 0.5).clamp(200.0, HEIGHT);
        // The wheel scrolls the page, so a chart that fills a small window cannot trap it.
        // Ctrl and the wheel still zoom, and dragging the background moves around.
        let over = self.flow.area.is_some_and(|area| ui.rect_contains_pointer(area));
        let wheel = over.then(|| ui.ctx().input_mut(|input| std::mem::take(&mut input.smooth_scroll_delta)));
        let mut picked = None;
        let frame = egui::Frame::new().fill(CANVAS).stroke(Stroke::new(1.0_f32, EDGE)).corner_radius(8);
        let area = frame.show(ui, |ui| {
            ui.allocate_ui(vec2(ui.available_width(), height), |ui| {
                ui.set_min_size(vec2(ui.available_width(), height));
                egui::Scene::new().zoom_range(0.2..=1.0).show(ui, view, |ui| {
                    arrows(ui.painter(), flow);
                    for (node, who) in flow.nodes.iter_mut().zip(&goes_first) {
                        let rect = Rect::from_min_size(pos2(node.x, node.y), BOX);
                        let response = ui.interact(rect, ui.id().with(("flow-box", &node.id)), egui::Sense::click_and_drag());
                        if response.clicked() { picked = Some(node.id.clone()); }
                        if response.dragged() {
                            let moved = response.drag_delta();
                            node.x = (node.x + moved.x).clamp(-4000.0, 4000.0);
                            node.y = (node.y + moved.y).clamp(-4000.0, 4000.0);
                        }
                        let on = self.flow.picked.as_deref() == Some(node.id.as_str());
                        let edge = if on { HONEY } else if response.hovered() { TEXT } else { EDGE };
                        let painter = ui.painter();
                        painter.rect(rect, 8.0, SURFACE, Stroke::new(if on { 2.0_f32 } else { 1.0 }, edge), egui::StrokeKind::Inside);
                        let line = |y: f32, text: &str, size: f32, colour: Color32| {
                            painter.text(pos2(rect.center().x, rect.top() + y), egui::Align2::CENTER_CENTER,
                                hive_mind::memory::truncate(text, 22), egui::FontId::proportional(size), colour);
                        };
                        let start = if node.start { "▶ " } else { "" };
                        line(19.0, &format!("{start}{}", title(node)), 14.0, TEXT);
                        line(39.0, who, 11.5, MUTED);
                    }
                });
            });
        }).response.rect;
        self.flow.area = Some(area);
        if let Some(wheel) = wheel {
            ui.ctx().input_mut(|input| input.smooth_scroll_delta = wheel);
        }
        ui.label(egui::RichText::new("Drag boxes to arrange them, drag the background to move, Ctrl+scroll to zoom.").color(MUTED).small());
        if picked.is_some() {
            self.flow.picked = picked;
        }
    }

    /// Roles a step can be for: the library's, and any an AI already holds.
    fn step_roles(&self) -> Vec<String> {
        let mut roles: Vec<String> = self.roles.iter().filter_map(|role| role["id"].as_str().map(str::to_owned)).collect();
        if let Some(config) = &self.config {
            roles.extend(config["agents"].as_object().into_iter().flatten().flat_map(|(_, agent)| super::providers::roles_of(agent)));
        }
        roles.retain(|role| !is_lead(role));
        roles.sort();
        roles.dedup();
        roles
    }

    fn box_panel(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, flow: &mut Flow) {
        let Some(at) = self.flow.picked.as_deref().and_then(|id| flow.nodes.iter().position(|node| node.id == id)) else { return };
        let id = flow.nodes[at].id.clone();
        let kind = flow.nodes[at].kind;
        ui.heading(title(&flow.nodes[at]));
        match kind {
            Kind::Step => self.step_settings(ui, ctx, &mut flow.nodes[at]),
            Kind::Checks => intro(ui, "Runs the checks set on Folder & Git. With none set, or no file changed, it counts as passed."),
            Kind::Done => intro(ui, "The orchestrator writes the answer here, once nothing else is still running."),
        }
        if kind != Kind::Done {
            ui.checkbox(&mut flow.nodes[at].start, "Work starts here");
            field(ui, "Arrows from this box");
            let mut gone = None;
            for (index, edge) in flow.edges.iter().enumerate().filter(|(_, edge)| edge.from == id) {
                ui.horizontal_wrapped(|ui| {
                    let to = flow.nodes.iter().find(|node| node.id == edge.to).map_or_else(|| edge.to.clone(), title);
                    ui.label(egui::RichText::new(edge.when.label()).color(colour(edge.when)));
                    ui.label(format!("goes to {to}"));
                    if ui.small_button("Remove").clicked() { gone = Some(index); }
                });
            }
            if let Some(index) = gone { flow.edges.remove(index); }
            let whens = When::from_kind(kind);
            if !whens.contains(&self.flow.arrow_when) { self.flow.arrow_when = When::Then; }
            ui.horizontal_wrapped(|ui| {
                egui::ComboBox::from_id_salt("arrow-when").selected_text(self.flow.arrow_when.label()).show_ui(ui, |ui| {
                    for when in whens { ui.selectable_value(&mut self.flow.arrow_when, *when, when.label()); }
                });
                let target = flow.node(&self.flow.arrow_to).filter(|node| node.id != id);
                let shown = target.map_or_else(|| "which box".to_owned(), title);
                egui::ComboBox::from_id_salt("arrow-to").selected_text(shown).show_ui(ui, |ui| {
                    for node in flow.nodes.iter().filter(|node| node.id != id) {
                        ui.selectable_value(&mut self.flow.arrow_to, node.id.clone(), title(node));
                    }
                });
                let edge = Edge { from: id.clone(), to: self.flow.arrow_to.clone(), when: self.flow.arrow_when };
                let can = target.is_some() && !flow.edges.contains(&edge);
                if ui.add_enabled(can, egui::Button::new("Add arrow")).clicked() { flow.edges.push(edge); }
            });
            ui.add_space(8.0);
            if ui.button(egui::RichText::new("Delete this box").color(DANGER)).clicked() {
                remove_box(flow, &id);
                self.flow.picked = None;
            }
        }
    }

    fn step_settings(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, node: &mut Node) {
        field(ui, "Role");
        let roles = self.step_roles();
        egui::ComboBox::from_id_salt("box-role").width(220.0).selected_text(node.role.clone()).show_ui(ui, |ui| {
            for role in &roles { ui.selectable_value(&mut node.role, role.clone(), role.as_str()); }
        });
        field(ui, "What this stage should do (optional)");
        ui.add(egui::TextEdit::multiline(&mut node.note).desired_rows(3).desired_width(f32::INFINITY).char_limit(1000));
        let Some(config) = self.config.clone() else { return };
        field(ui, "Which AI does it");
        let held = holders(&config, &node.role);
        if held.is_empty() {
            ui.add(egui::Label::new(egui::RichText::new("No AI has this role yet.").color(DANGER)).wrap());
            let mut give = String::new();
            egui::ComboBox::from_id_salt("box-give").selected_text("Give it to…").show_ui(ui, |ui| {
                for (name, via) in self.agents() {
                    ui.selectable_value(&mut give, name.clone(), format!("{name}  ·  {via}"));
                }
            });
            if !give.is_empty() {
                let mut config = config.clone();
                add_role(&mut config, &give, &node.role);
                self.save_config(ctx, config);
            }
        } else {
            let first = chosen(&config, &node.role);
            for name in &held {
                if ui.radio(first.as_deref() == Some(name), format!("{name} goes first")).clicked() {
                    let mut config = config.clone();
                    set_preferred(&mut config, &node.role, Some(name));
                    self.save_config(ctx, config);
                }
            }
            if held.len() > 1 {
                ui.label(egui::RichText::new("The others stand in if it cannot.").color(MUTED).small());
            }
        }
        let entry = self.roles.iter().find(|role| role["id"] == node.role.as_str());
        let rules: Vec<&str> = entry.and_then(|role| role["rules"].as_array()).into_iter().flatten()
            .filter_map(Value::as_str).collect();
        ui.add(egui::Label::new(egui::RichText::new(if rules.is_empty() { "Follows no rules of its own.".to_owned() }
            else { format!("Follows the rules: {}", rules.join(", ")) }).color(MUTED).small()).wrap());
        if ui.link("Edit roles & rules").clicked() {
            self.open_page(ctx, Page::Roles);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boxes_keep_their_own_names_and_take_their_arrows_with_them() {
        let mut flow = blank();
        flow.check().unwrap();
        assert_eq!(add_box(&mut flow, Kind::Step, "coder"), "coder-2");
        assert_eq!(add_box(&mut flow, Kind::Step, "Independent reviewer"), "independent-reviewer");
        flow.check().unwrap();
        remove_box(&mut flow, "coder");
        assert!(flow.edges.is_empty() && flow.check().is_err());
    }

    #[test]
    fn the_bigger_plan_leads_the_work_and_another_company_reviews() {
        let command = |program: &str| json!({"role": "general", "provider": {"kind": "command", "program": program, "args": []}});
        let mut config = json!({"agents": {"claude": command("claude"), "codex": command("codex"),
            "local": {"role": "general", "provider": {"kind": "ollama", "endpoint": "http://127.0.0.1:11434", "model": "m"}},
            "paid": {"role": "general", "provider": {"kind": "open_ai_compatible", "endpoint": "https://api.openai.com/v1", "model": "m"}}}});
        let plans = |claude: &str, codex: &str| json!({"accounts": [
            {"tool": "claude", "account": null, "plan": claude}, {"tool": "codex", "account": null, "plan": codex}]});
        let holder = |config: &Value, role: &str| chosen(config, role).unwrap_or_default();
        let (made, _) = suggest(&config, &plans("max", "pro"), true).unwrap();
        assert_eq!([holder(&made, "planner"), holder(&made, "coder"), holder(&made, "reviewer"), holder(&made, ORCHESTRATOR)],
            ["claude", "claude", "codex", "local"]);
        assert!(made["autonomy"].is_null(), "a suggestion switches no permission on");
        serde_json::from_value::<Flow>(made["team"]["flow"].clone()).unwrap().check().unwrap();
        config["agents"].as_object_mut().unwrap().remove("local");
        let (made, _) = suggest(&config, &plans("pro", "pro"), true).unwrap();
        assert_eq!([holder(&made, "coder"), holder(&made, "reviewer"), holder(&made, ORCHESTRATOR)], ["codex", "claude", "codex"]);
        // Plans nobody reports count the same, and the first name wins.
        let (made, _) = suggest(&config, &json!({}), false).unwrap();
        assert_eq!([holder(&made, "coder"), holder(&made, "reviewer")], ["claude", "codex"]);
        assert!(suggest(&json!({"agents": {}}), &json!({}), false).is_none());
        // A paid key gets no stage, even as the only other AI to review.
        let paid = config["agents"]["paid"].clone();
        config["agents"].as_object_mut().unwrap().remove("codex");
        let (made, _) = suggest(&config, &json!({}), false).unwrap();
        assert_eq!([holder(&made, "planner"), holder(&made, "coder"), holder(&made, "reviewer")], ["claude", "claude", "claude"]);
        assert!(suggest(&json!({"agents": {"paid": paid}}), &json!({}), false).is_none());
        // Ticked, a local model takes over from the orchestrator already chosen; unticked, it does not.
        config["agents"]["claude"]["role"] = json!(ORCHESTRATOR);
        config["agents"]["local"] = json!({"role": "general", "provider": {"kind": "ollama", "endpoint": "http://127.0.0.1:11434", "model": "m"}});
        for (ticked, head) in [(true, "local"), (false, "claude")] {
            assert_eq!(holder(&suggest(&config, &json!({}), ticked).unwrap().0, ORCHESTRATOR), head);
        }
    }

    #[test]
    fn the_suggested_flow_stays_readable_in_a_small_window() {
        usual().check().unwrap();
        let all = bounds(&usual());
        // About what is left for the chart at 640x480, beside the sidebar.
        assert!((370.0 / all.width()).min(240.0 / all.height()) >= 0.55, "{all:?}");
    }
}

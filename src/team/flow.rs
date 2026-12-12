//! The user's own team flow: boxes for stages of work, joined by arrows that say when to
//! move on. It replaces the orchestrator's free choice of who does what, for real work only.
//!
//! A box names a role rather than an AI, so stand-ins, the preferred AI and usage limits
//! work as they do without a flow.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashSet};

/// Bounds on what is accepted, since a setup file from somebody else can carry a flow.
const MAX_BOXES: usize = 40;
const MAX_ARROWS: usize = 100;
const MAX_NOTE: usize = 2000;

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A role does a part of the work.
    #[default]
    Step,
    /// The workspace's own checks are run.
    Checks,
    /// The orchestrator writes the answer.
    Done,
}

/// When an arrow is followed.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum When {
    /// The box finished.
    #[default]
    Then,
    /// A role finished without raising a problem.
    Approved,
    /// A role's report began with BLOCKED:.
    Changes,
    Passed,
    Failed,
    /// Every AI for the role failed or is past the user's limit.
    Unavailable,
}

impl When {
    pub fn label(self) -> &'static str {
        match self {
            When::Then => "Then",
            When::Approved => "Approved",
            When::Changes => "Changes asked",
            When::Passed => "Checks passed",
            When::Failed => "Checks failed",
            When::Unavailable => "No AI available",
        }
    }

    /// Which arrows can leave a box of this kind.
    pub fn from_kind(kind: Kind) -> &'static [When] {
        match kind {
            Kind::Step => &[When::Then, When::Approved, When::Changes, When::Unavailable],
            Kind::Checks => &[When::Then, When::Passed, When::Failed],
            Kind::Done => &[],
        }
    }

    /// Arrows that lead back to redo something do not make the earlier box wait.
    fn goes_back(self) -> bool {
        matches!(self, When::Changes | When::Failed)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Node {
    pub id: String,
    pub kind: Kind,
    /// The role that does a step.
    pub role: String,
    /// What this stage in particular should do.
    pub note: String,
    /// Whether the work begins here.
    pub start: bool,
    /// Where the box sits on the chart.
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Edge {
    pub from: String,
    pub to: String,
    pub when: When,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Flow {
    /// Kept but not used.
    pub off: bool,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
}

impl Flow {
    pub fn active(&self) -> bool {
        !self.off && !self.nodes.is_empty()
    }

    pub fn node(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|node| node.id == id)
    }

    /// Why the flow cannot be run or saved, in words for the person who drew it.
    pub fn check(&self) -> Result<(), String> {
        if self.nodes.is_empty() { return Ok(()); }
        if self.nodes.len() > MAX_BOXES || self.edges.len() > MAX_ARROWS { return Err("The flow is too large".into()); }
        let mut ids = BTreeSet::new();
        for node in &self.nodes {
            if !super::library::valid_id(&node.id) || !ids.insert(node.id.as_str()) {
                return Err("Every box needs its own name".into());
            }
            if node.note.len() > MAX_NOTE { return Err("A box's instruction is too long".into()); }
            if !node.x.is_finite() || !node.y.is_finite() { return Err("A box is placed nowhere".into()); }
            if node.kind == Kind::Step && (node.role.trim().is_empty() || node.role.len() > 100
                || node.role.chars().any(char::is_control) || super::is_lead_role(&node.role)) {
                return Err("Every step needs a role that does work, not the orchestrator or advisor".into());
            }
        }
        if self.nodes.iter().filter(|node| node.kind == Kind::Done).count() != 1 {
            return Err("The flow needs exactly one Done box".into());
        }
        if !self.nodes.iter().any(|node| node.start) { return Err("Choose a box to start at".into()); }
        if self.nodes.iter().any(|node| node.start && node.kind == Kind::Done) {
            return Err("The flow cannot start at Done".into());
        }
        let mut arrows = HashSet::new();
        for edge in &self.edges {
            let (Some(from), Some(_)) = (self.node(&edge.from), self.node(&edge.to)) else {
                return Err("An arrow leads to a box that is not there".into());
            };
            if edge.from == edge.to { return Err("An arrow cannot lead back to its own box".into()); }
            if !When::from_kind(from.kind).contains(&edge.when) {
                return Err(format!("\"{}\" cannot leave that box", edge.when.label()));
            }
            if !arrows.insert((&edge.from, &edge.to, edge.when.label())) { return Err("The same arrow is drawn twice".into()); }
        }
        let done = |id: &str| self.node(id).is_some_and(|node| node.kind == Kind::Done);
        let mut seen: HashSet<&str> = self.nodes.iter().filter(|node| node.start).map(|node| node.id.as_str()).collect();
        let mut open: Vec<&str> = seen.iter().copied().collect();
        while let Some(at) = open.pop() {
            for edge in self.edges.iter().filter(|edge| edge.from == at) {
                if seen.insert(&edge.to) { open.push(&edge.to); }
            }
        }
        if !seen.iter().any(|id| done(id)) { return Err("Nothing leads from the start to Done".into()); }
        Ok(())
    }

    /// Where the arrows from `from` lead, for what just happened.
    pub fn after(&self, from: &str, happened: &[When]) -> Vec<&str> {
        self.edges.iter().filter(|edge| edge.from == from && happened.contains(&edge.when))
            .map(|edge| edge.to.as_str()).collect()
    }

    /// Whether work could get from `from` to `to` without going back to redo something.
    fn leads(&self, from: &str, to: &str) -> bool {
        let mut seen = HashSet::new();
        let mut open = vec![from];
        while let Some(at) = open.pop() {
            for edge in self.edges.iter().filter(|edge| edge.from == at && !edge.when.goes_back()) {
                if edge.to == to { return true; }
                if seen.insert(edge.to.as_str()) { open.push(edge.to.as_str()); }
            }
        }
        false
    }

    /// Of the boxes waiting to run, those to run now. A box waits while another waiting box
    /// still leads to it, so branches join. Done waits for everything else.
    pub fn ready<'a>(&self, waiting: &[&'a str]) -> Vec<&'a str> {
        let done = |id: &str| self.node(id).is_some_and(|node| node.kind == Kind::Done);
        waiting.iter().copied().filter(|&id| {
            if done(id) { return waiting.iter().all(|&other| done(other)); }
            // Boxes in a loop lead to each other, so neither holds the other back.
            !waiting.iter().any(|&other| other != id && !done(other) && self.leads(other, id) && !self.leads(id, other))
        }).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flow(boxes: &[(&str, Kind)], arrows: &[(&str, &str, When)]) -> Flow {
        Flow {
            off: false,
            nodes: boxes.iter().enumerate().map(|(index, (id, kind))| Node {
                id: (*id).into(), kind: *kind, role: if *kind == Kind::Step { "coder".into() } else { String::new() },
                start: index == 0, ..Node::default()
            }).collect(),
            edges: arrows.iter().map(|(from, to, when)| Edge { from: (*from).into(), to: (*to).into(), when: *when }).collect(),
        }
    }

    #[test]
    fn branches_join_and_loops_do_not_stall() {
        use Kind::{Done, Step};
        let joined = flow(&[("plan", Step), ("a", Step), ("b", Step), ("c", Step), ("review", Step), ("done", Done)],
            &[("plan", "a", When::Then), ("a", "b", When::Then), ("plan", "c", When::Then), ("b", "review", When::Then),
              ("c", "review", When::Then), ("review", "a", When::Changes), ("review", "done", When::Approved)]);
        joined.check().unwrap();
        // Review waits for the longer branch, although it could send work back to it.
        assert_eq!(joined.ready(&["b", "review"]), ["b"]);
        assert_eq!(joined.ready(&["done", "c"]), ["c"]);
        assert_eq!(joined.ready(&["done"]), ["done"]);
        assert_eq!(joined.after("review", &[When::Then, When::Approved]), ["done"]);
        let circle = flow(&[("a", Step), ("b", Step), ("done", Done)], &[("a", "b", When::Then), ("b", "a", When::Then)]);
        assert_eq!(circle.ready(&["a", "b"]), ["a", "b"]);
    }

    #[test]
    fn a_broken_flow_is_refused_with_a_reason() {
        use Kind::{Checks, Done, Step};
        let good = flow(&[("build", Step), ("check", Checks), ("done", Done)],
            &[("build", "check", When::Then), ("check", "done", When::Passed), ("check", "build", When::Failed)]);
        good.check().unwrap();
        Flow::default().check().unwrap();
        type Break = (&'static str, fn(&mut Flow));
        let breaks: [Break; 9] = [
            ("leads from the start", |f| f.edges.retain(|edge| edge.to != "done")),
            ("its own name", |f| f.nodes[1].id = "build".into()),
            ("not the orchestrator", |f| f.nodes[0].role = "orchestrator".into()),
            ("exactly one Done", |f| f.nodes[2].kind = Kind::Checks),
            ("start at", |f| f.nodes[0].start = false),
            ("not there", |f| f.edges[0].to = "gone".into()),
            ("own box", |f| f.edges[0].to = "build".into()),
            ("cannot leave", |f| f.edges[0].when = When::Passed),
            ("twice", |f| f.edges.push(f.edges[0].clone())),
        ];
        for (reason, spoil) in breaks {
            let mut bad = good.clone();
            spoil(&mut bad);
            let error = bad.check().unwrap_err();
            assert!(error.contains(reason), "{reason}: {error}");
        }
        assert!(serde_json::from_str::<Flow>(r#"{"nodes":[{"id":"a","kind":"shell"}]}"#).is_err());
    }
}

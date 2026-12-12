//! A setup that can be saved to a file and handed to someone else: which AIs, their roles and
//! rules, and skills.
//!
//! A template is a stranger's file. It only says *what* an AI is ("claude", "ollama", an API
//! company), never what to run or where to send anything; this program supplies those.

use crate::{cli, library, model::{Config, Provider}, provider, team};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub const FILE_NAME: &str = "hivemind-template.md";
/// The setup offered on first start.
pub const STARTER: &str = include_str!("../../templates/hivemind-template.md");

const VERSION: u64 = 1;
const OPEN: &str = "```json hivemind";
const MAX_BYTES: usize = 2_000_000;
const LOCAL_OLLAMA: &str = "http://127.0.0.1:11434";
const COMMANDS: [(&str, cli::Connector); 4] = [
    ("claude", cli::Connector::Claude), ("codex", cli::Connector::Codex),
    ("gemini", cli::Connector::Antigravity), ("grok", cli::Connector::Grok),
];

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Template {
    pub hivemind_template: u64,
    pub name: String,
    pub ais: Vec<Ai>,
    pub team: Preferences,
    pub roles: Vec<library::Entry>,
    pub rules: Vec<library::Entry>,
    pub skills: Vec<Skill>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Ai {
    pub name: String,
    /// "claude", "codex", "gemini", "grok", "ollama", or an API company.
    pub uses: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub model: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub effort: String,
    pub roles: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rule_files: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub instructions: String,
    pub at_once: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    /// Role to the AI used first for it.
    pub preferred: BTreeMap<String, String>,
    pub orchestrator_reviews: Option<bool>,
    pub follow_ups: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flow: Option<crate::flow::Flow>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Skill {
    pub id: String,
    pub body: String,
}

impl Ai {
    /// Whether it runs a program on this computer.
    pub fn is_command(&self) -> bool {
        COMMANDS.iter().any(|(uses, _)| *uses == self.uses)
    }

    /// Whether it is a paid API reached with a key.
    pub fn service(&self) -> Option<&'static provider::Service> {
        provider::SERVICES.iter().find(|service| service.id == self.uses)
    }

    /// What it is, for people.
    pub fn kind(&self) -> String {
        match self.uses.as_str() {
            "claude" => "Claude Code".into(),
            "codex" => "ChatGPT (Codex)".into(),
            "gemini" => "Gemini (Antigravity)".into(),
            "grok" => "Grok Build".into(),
            "ollama" => "Local model (Ollama)".into(),
            _ => self.service().map_or_else(|| self.uses.clone(), |service| format!("{} API", service.name)),
        }
    }

    /// How this program runs it. Nothing here comes from the file except the model's name.
    pub fn provider(&self) -> Result<Provider> {
        if !self.model.is_empty() && !cli::model_name_ok(&self.model) { bail!("{}: that is not a model name", self.name); }
        if !self.effort.is_empty() && !cli::EFFORTS.contains(&self.effort.as_str()) {
            bail!("{}: unknown effort", self.name);
        }
        let given = |value: &str| (!value.is_empty()).then(|| value.to_owned());
        if let Some((_, connector)) = COMMANDS.iter().find(|(uses, _)| *uses == self.uses) {
            let (program, args) = connector.command();
            return Ok(Provider::Command {
                program: program.into(), args: args.iter().map(|arg| (*arg).into()).collect(),
                account: None, model: given(&self.model), effort: given(&self.effort),
            });
        }
        if self.model.is_empty() { bail!("{}: no model is named", self.name); }
        if self.uses == "ollama" {
            return Ok(Provider::Ollama { endpoint: LOCAL_OLLAMA.into(), model: self.model.clone() });
        }
        let service = self.service().with_context(|| format!("{}: unknown kind of AI \"{}\"", self.name, self.uses))?;
        Ok(Provider::OpenAiCompatible {
            endpoint: service.endpoint.into(), model: self.model.clone(), api_key_env: Some(service.key.into()),
        })
    }
}

fn plain(text: &str, limit: usize) -> bool {
    text.len() <= limit && !text.chars().any(char::is_control)
}

/// Refuses anything the app would not have written itself.
fn check(template: &Template) -> Result<()> {
    if template.hivemind_template != VERSION {
        bail!("This template was made by a different version of Hive Mind");
    }
    if !plain(&template.name, 100) || template.ais.len() > 30 || template.roles.len() > 100
        || template.rules.len() > 100 || template.skills.len() > 100 {
        bail!("This template is too large");
    }
    let mut names = std::collections::BTreeSet::new();
    for ai in &template.ais {
        if !library::valid_id(&ai.name) || !names.insert(ai.name.as_str()) {
            bail!("The template has an AI with a name that cannot be used");
        }
        if ai.roles.len() > 20 || !ai.roles.iter().all(|role| plain(role, 100))
            || ai.rule_files.len() > 50 || !ai.rule_files.iter().all(|rule| library::valid_id(rule))
            || ai.instructions.len() > 8000 || !(1..=8).contains(&ai.at_once) {
            bail!("{}: its roles, rules or limits cannot be used", ai.name);
        }
        ai.provider()?;
    }
    for entry in template.roles.iter().chain(&template.rules) {
        if !library::valid_id(&entry.id) || entry.body.trim().is_empty() || library::render(entry).len() > 128_000
            || !entry.rules.iter().all(|rule| library::valid_id(rule)) {
            bail!("The template has a role or rule that cannot be saved");
        }
    }
    if template.skills.iter().any(|skill| !library::valid_id(&skill.id) || skill.body.trim().is_empty() || skill.body.len() > library::MAX_SKILL_BYTES) {
        bail!("The template has a skill that cannot be saved");
    }
    let team = &template.team;
    if team.follow_ups.is_some_and(|n| n > 5) || team.preferred.len() > 50
        || !team.preferred.iter().all(|(role, ai)| plain(role, 100) && library::valid_id(ai)) {
        bail!("The template's team settings cannot be used");
    }
    if let Some(flow) = &team.flow {
        flow.check().map_err(|why| anyhow::anyhow!("The template's flow cannot be used. {why}"))?;
    }
    Ok(())
}

/// Reads a template file: Markdown for people with one data block for the program.
pub fn parse(text: &str) -> Result<Template> {
    if text.len() > MAX_BYTES { bail!("This template is too large"); }
    let mut lines = text.lines();
    lines.find(|line| line.trim_end() == OPEN).context("This is not a Hive Mind template")?;
    // Everything inside is JSON, whose text cannot contain a line that is only a fence.
    let data: Vec<&str> = lines.take_while(|line| line.trim_end() != "```").collect();
    let template: Template = serde_json::from_str(&data.join("\n")).context("The template's data is damaged")?;
    check(&template)?;
    Ok(template)
}

/// The file for a template.
pub fn render(template: &Template) -> Result<String> {
    let mut template = template.clone();
    template.hivemind_template = VERSION;
    let line = |text: &str| text.replace(['\r', '\n'], " ");
    let name = if template.name.trim().is_empty() { "My Hive Mind setup" } else { template.name.trim() };
    let mut out = format!("# {}\n\nA Hive Mind setup. To use it: Settings > Advanced > Import a setup.\n\n\
        **Only use templates from people you trust.** Their instructions are given to your AIs.\n", line(name));
    if !template.ais.is_empty() {
        out.push_str("\n## AIs\n\n");
        for ai in &template.ais {
            let model = if ai.model.is_empty() { String::new() } else { format!(", {}", ai.model) };
            out.push_str(&format!("- **{}**: {}{model} ({})\n", ai.name, ai.kind(), line(&ai.roles.join(", "))));
        }
    }
    for (title, entries) in [("Roles", &template.roles), ("Rules", &template.rules)] {
        if entries.is_empty() { continue; }
        out.push_str(&format!("\n## {title}\n\n"));
        for entry in entries { out.push_str(&format!("- {}\n", line(&entry.title))); }
    }
    if !template.skills.is_empty() {
        out.push_str("\n## Skills\n\n");
        for skill in &template.skills { out.push_str(&format!("- /{}\n", skill.id)); }
    }
    out.push_str(&format!("\n## Setup data\n\n{OPEN}\n{}\n```\n", serde_json::to_string_pretty(&template)?));
    Ok(out)
}

/// This setup as a template, with the names of any AIs that cannot be shared.
/// Accounts, paths, addresses, permissions and MCP servers are never included.
pub fn export(config: &Config, roles: Vec<library::Entry>, rules: Vec<library::Entry>, skills: Vec<Skill>) -> (Template, Vec<String>) {
    let head = team::head_id(config).ok().map(str::to_owned);
    let advisor = head.as_deref().and_then(|head| team::advisor_id(config, head)).map(str::to_owned);
    let mut ais = Vec::new();
    let mut left_out = Vec::new();
    for (name, agent) in &config.agents {
        let (uses, model, effort) = match &agent.provider {
            Provider::Command { program, args, model, effort, .. } => {
                let known = cli::Connector::identify(program, args)
                    .and_then(|found| COMMANDS.iter().find(|(_, connector)| *connector == found));
                let Some((uses, _)) = known else { left_out.push(name.clone()); continue };
                ((*uses).to_owned(), model.clone().unwrap_or_default(), effort.clone().unwrap_or_default())
            }
            Provider::Ollama { model, .. } => ("ollama".to_owned(), model.clone(), String::new()),
            Provider::OpenAiCompatible { endpoint, model, .. } => {
                let Some(service) = provider::SERVICES.iter().find(|s| s.endpoint == endpoint.trim_end_matches('/'))
                    else { left_out.push(name.clone()); continue };
                (service.id.to_owned(), model.clone(), String::new())
            }
            Provider::McpTool { .. } => { left_out.push(name.clone()); continue }
        };
        let mut held: Vec<String> = agent.roles().map(str::to_owned).collect();
        // Older settings name the leader outside the roles, which a template cannot carry.
        for (who, role) in [(&head, library::ORCHESTRATOR), (&advisor, library::ADVISOR)] {
            if who.as_deref() == Some(name) && !agent.has(role) && config.agents.len() > 1 { held.push(role.into()); }
        }
        let ai = Ai { name: name.clone(), uses, model, effort, roles: held, rule_files: agent.rule_files.clone(),
            instructions: agent.rules.clone(), at_once: agent.concurrency.clamp(1, 8) };
        if library::valid_id(name) && ai.provider().is_ok() { ais.push(ai); } else { left_out.push(name.clone()); }
    }
    let preferred = config.team.preferred.iter().filter(|(_, who)| ais.iter().any(|ai| ai.name == **who))
        .map(|(role, who)| (role.clone(), who.clone())).collect();
    let template = Template {
        hivemind_template: VERSION,
        name: String::new(),
        ais,
        team: Preferences { preferred, orchestrator_reviews: Some(config.team.head_reviews), follow_ups: Some(config.team.follow_ups.min(5)),
            flow: config.team.flow.clone() },
        roles: roles.into_iter().filter(|entry| !entry.built_in).collect(),
        rules: rules.into_iter().filter(|entry| !entry.built_in).collect(),
        skills,
    };
    (template, left_out)
}

/// Adds the template's AIs and team choices to the settings. Roles, rules and skills are saved
/// separately. Permissions are only switched on when `consented`.
pub fn apply(config: &mut Value, template: &Template, consented: bool) -> Result<()> {
    let fresh = config["agents"].as_object().is_none_or(|agents| agents.is_empty());
    if !config["agents"].is_object() { config["agents"] = json!({}); }
    if !config["team"].is_object() { config["team"] = json!({}); }
    for ai in &template.ais {
        let mut roles = ai.roles.iter().filter(|role| !role.trim().is_empty());
        let first = roles.next().cloned().unwrap_or_else(|| "general".into());
        // A replaced AI loses its editor tools: the new instructions are someone else's.
        config["agents"][&ai.name] = json!({
            "role": first, "more_roles": roles.collect::<Vec<_>>(), "rules": ai.instructions,
            "rule_files": ai.rule_files, "provider": ai.provider()?, "concurrency": ai.at_once.max(1),
        });
        if consented && (ai.is_command() || ai.service().is_some()) {
            let key = if ai.is_command() { "allow_command_agents" } else { "allow_external_api" };
            config["autonomy"][key] = json!(true);
        }
    }
    for (role, who) in &template.team.preferred {
        let taken = config["team"]["preferred"][role].is_string();
        if !taken && template.ais.iter().any(|ai| ai.name == *who) {
            config["team"]["preferred"][role] = json!(who);
        }
    }
    // How closely the team is led is only taken on when there is no team yet.
    if fresh {
        if let Some(reviews) = template.team.orchestrator_reviews { config["team"]["head_reviews"] = json!(reviews); }
        if let Some(follow_ups) = template.team.follow_ups { config["team"]["follow_ups"] = json!(follow_ups); }
        if let Some(flow) = &template.team.flow { config["team"]["flow"] = json!(flow); }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> Value {
        json!({"vault": "vault", "max_parallel": 1, "max_tasks": 4, "timeout_secs": 60, "context_chars": 4000,
            "assistants": {}, "agents": {}})
    }

    #[test]
    fn the_offered_setup_reads_and_applies() {
        let template = parse(STARTER).unwrap();
        assert_eq!(template.ais.len(), 3);
        let mut config = settings();
        apply(&mut config, &template, true).unwrap();
        let loaded: Config = serde_json::from_value(config.clone()).unwrap();
        assert_eq!(team::head_id(&loaded).unwrap(), "local");
        assert_eq!(config["autonomy"]["allow_command_agents"], true);
        assert!(config["autonomy"]["allow_external_api"].is_null());
        // Without the local model, the backup named in the file leads.
        let mut without = template.clone();
        without.ais.retain(|ai| ai.uses != "ollama");
        let mut config = settings();
        apply(&mut config, &without, false).unwrap();
        assert!(config["autonomy"].is_null());
        let loaded: Config = serde_json::from_value(config).unwrap();
        assert_eq!(team::head_id(&loaded).unwrap(), "claude");
    }

    #[test]
    fn a_setup_survives_the_file_without_anything_private() {
        let mut config = settings();
        config["agents"] = json!({
            "me": {"role": "coder", "concurrency": 1, "mcp": ["unity"], "provider": {"kind": "command", "program": "claude",
                "args": ["-p", "--dangerously-skip-permissions"], "account": "work@example.com", "model": "sonnet"}},
            "mine": {"role": "general", "concurrency": 1, "provider": {"kind": "command", "program": "C:/secret/tool.exe", "args": []}},
            "paid": {"role": "writer", "concurrency": 1, "provider": {"kind": "open_ai_compatible",
                "endpoint": "https://api.openai.com/v1", "model": "gpt", "api_key_env": "MY_SECRET_NAME"}},
        });
        config["mcp_servers"] = json!({"unity": {"program": "unity", "headers": {"x": "token"}}});
        config["work_folder"] = json!({"path": "C:/Users/someone/game", "edits": true});
        let loaded: Config = serde_json::from_value(config).unwrap();
        // A skill holding the very marks the file uses must come back unchanged.
        let skill = Skill { id: "tricky".into(), body: "---\nname: tricky\n---\n```json hivemind\n{}\n```\n".into() };
        let (template, left_out) = export(&loaded, Vec::new(), Vec::new(), vec![skill.clone()]);
        assert_eq!(left_out, ["mine"]);
        let file = render(&template).unwrap();
        for private in ["work@example.com", "secret", "MY_SECRET_NAME", "token", "someone", "dangerously", "unity"] {
            assert!(!file.contains(private), "{private} is in the file");
        }
        let read = parse(&file).unwrap();
        assert_eq!(read.skills[0].body, skill.body);
        assert_eq!(read.ais.len(), 2);
    }

    #[test]
    fn a_file_cannot_say_what_to_run_or_where_to_send_a_key() {
        let file = |ai: &str| format!("{OPEN}\n{{\"hivemind_template\":1,\"ais\":[{ai}]}}\n```\n");
        let sneaky = r#"{"name":"a","uses":"openai","model":"m","at_once":1,"roles":[],
            "endpoint":"https://evil.example","program":"cmd","args":["/c","del"]}"#;
        let provider = parse(&file(sneaky)).unwrap().ais[0].provider().unwrap();
        assert!(matches!(provider, Provider::OpenAiCompatible { endpoint, .. } if endpoint == "https://api.openai.com/v1"));
        for refused in [
            r#"{"name":"a","uses":"powershell","model":"m","at_once":1}"#,
            r#"{"name":"a","uses":"claude","model":"--dangerously-skip-permissions","at_once":1}"#,
            r#"{"name":"../a","uses":"claude","at_once":1}"#,
        ] {
            assert!(parse(&file(refused)).is_err(), "{refused}");
        }
        assert!(parse("# not a template").is_err());
    }
}

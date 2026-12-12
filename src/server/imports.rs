//! Imported skills and MCP servers: add one reviewed item, then update, roll back, switch off or
//! remove it. Nothing here starts a process or grants a tool to an AI.
use super::*;
use hive_mind::mcp;
use sha2::{Digest, Sha256};

/// Which imported components the project has and where each came from.
const REGISTRY: &str = ".hive/plugins.json";

#[derive(Clone, Default, Serialize, Deserialize)]
struct Record {
    #[serde(default)]
    source: String,
    #[serde(default)]
    revision: String,
    #[serde(default)]
    license: String,
    /// Of what was installed, so changes made by hand since can be told apart and kept.
    hash: String,
    /// The text an update replaced, for rolling back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    previous: Option<String>,
    #[serde(default)]
    off: bool,
    #[serde(default)]
    off_for: Vec<String>,
}

/// Keyed by "skill/name" or "mcp/name".
type Registry = BTreeMap<String, Record>;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub(super) enum Item {
    Skill { name: String, body: String },
    Mcp { name: String, #[serde(default)] command: String, #[serde(default)] args: Vec<String>, url: Option<String>,
        #[serde(default)] sse: bool },
}

fn registry(root: &FsPath) -> Result<Registry> {
    match fs::read(root.join(REGISTRY)) {
        Ok(bytes) => serde_json::from_slice(&bytes).with_context(|| format!("{REGISTRY} is damaged; fix or delete it")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Registry::new()),
        Err(error) => Err(error.into()),
    }
}

fn replace(path: &FsPath, value: &impl Serialize) -> Result<()> {
    fs::create_dir_all(path.parent().context("Missing folder")?)?;
    let tmp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    fs::write(&tmp, serde_json::to_vec_pretty(value)?)?;
    fs::rename(tmp, path)?;
    Ok(())
}

fn hash(text: &str) -> String {
    Sha256::digest(text.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The part of a server an import brings. Keys and allowed tools are yours and not compared.
fn portable(server: &mcp::Server) -> Result<String> {
    Ok(serde_json::to_string_pretty(&json!({"program": server.program, "args": server.args,
        "url": server.url, "sse": server.sse}))?)
}

fn settings(root: &FsPath) -> Result<Value> {
    Ok(serde_json::from_slice(&fs::read(root.join("hive.json"))?)?)
}

fn server(raw: &Value, name: &str) -> Result<Option<mcp::Server>> {
    match raw["mcp_servers"].get(name) {
        Some(value) => Ok(Some(serde_json::from_value(value.clone())?)),
        None => Ok(None),
    }
}

/// What is installed now, or None if it is gone.
fn current(root: &FsPath, kind: &str, name: &str) -> Result<Option<String>> {
    if kind == "mcp" {
        return server(&settings(root)?, name)?.as_ref().map(portable).transpose();
    }
    match fs::read_to_string(skill_path(root, name)?) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn holds_keys(server: &mcp::Server) -> bool {
    !server.env.is_empty() || !server.headers.is_empty()
}

fn write(root: &FsPath, kind: &str, name: &str, content: &str) -> Result<()> {
    if kind != "mcp" { return write_skill(root, name, content); }
    let mut fresh: mcp::Server = serde_json::from_str(content)?;
    fresh.check()?;
    let mut raw = settings(root)?;
    // Keys entered for one program or address must not be handed to another.
    if let Some(old) = server(&raw, name)? {
        if holds_keys(&old) {
            bail!("{name} has environment or header settings you added. Remove them under Tools & MCP first.");
        }
        // The tools you allowed stay allowed, unless it is now a different program or address.
        if old.program == fresh.program && old.url == fresh.url { fresh.allowed_tools = old.allowed_tools; }
    }
    raw["mcp_servers"][name] = serde_json::to_value(fresh)?;
    replace(&root.join("hive.json"), &raw)
}

/// Where an item came from, sent beside it.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Origin { source: String, revision: String, license: String, update: bool }

fn install(root: &FsPath, mut item: Value) -> Result<String> {
    let mut beside = serde_json::Map::new();
    if let Some(fields) = item.as_object_mut() {
        for key in ["source", "revision", "license", "update"] {
            if let Some(value) = fields.remove(key) { beside.insert(key.into(), value); }
        }
    }
    let origin: Origin = serde_json::from_value(Value::Object(beside))?;
    let item: Item = serde_json::from_value(item)?;
    let (kind, name) = match &item { Item::Skill {name,..} => ("skill", name.clone()), Item::Mcp {name,..} => ("mcp", name.clone()) };
    if !valid_id(&name) { bail!("Choose an ID with 1–64 letters, digits, hyphens or underscores"); }
    let content = match item {
        Item::Skill {body, ..} => body,
        Item::Mcp {command, args, url, sse, ..} => {
            if let Some(address) = &url {
                let parsed = reqwest::Url::parse(address)?;
                if !parsed.username().is_empty() || parsed.password().is_some() || parsed.query().is_some()
                    || parsed.fragment().is_some() || !args.is_empty() {
                    bail!("Use a plain server URL without credentials, query, fragment or arguments");
                }
            }
            let sse = sse && url.is_some();
            let fresh = mcp::Server { program: command, args, url, sse, ..Default::default() };
            fresh.check()?;
            portable(&fresh)?
        }
    };
    let revision = if origin.revision.is_empty() { hash(&content)[..12].to_owned() } else { origin.revision };
    let mut all = registry(root)?;
    let key = format!("{kind}/{name}");
    // Skill folders that differ only in capitals are one folder on Windows.
    let known = all.keys().find(|other| other.eq_ignore_ascii_case(&key)).cloned();
    if origin.update {
        let key = known.with_context(|| format!("{name} was not installed by an import"))?;
        let record = all.get_mut(&key).context("Missing record")?;
        if record.source != origin.source { bail!("{name} came from {}, not from here", record.source); }
        let name = key.split_once('/').map_or(name.as_str(), |(_, name)| name);
        let now = current(root, kind, name)?.with_context(|| format!("{name} was deleted. Remove it, then install again."))?;
        if hash(&now) != record.hash { bail!("You changed {name} after installing it, so it was left as it is."); }
        write(root, kind, name, &content)?;
        (record.hash, record.previous, record.revision, record.license) = (hash(&content), Some(now), revision, origin.license);
    } else {
        if kind == "mcp" {
            let config: Config = serde_json::from_value(settings(root)?)?;
            if config.mcp_servers.contains_key(&name) || config.agents.values().any(|a| a.mcp.contains(&name)) {
                bail!("MCP name already used or assigned. Choose another name.");
            }
        } else if STARTER_SKILLS.iter().any(|(id,_,_)| id.eq_ignore_ascii_case(&name))
            || skill_path(root, &name)?.symlink_metadata().is_ok() {
            bail!("Skill already exists. Choose a different name.");
        }
        write(root, kind, &name, &content)?;
        if let Some(old) = known { all.remove(&old); }
        all.insert(key, Record { source: origin.source, revision, license: origin.license,
            hash: hash(&content), ..Default::default() });
    }
    replace(&root.join(REGISTRY), &all)?;
    Ok(name)
}

/// Refuses a skill that is switched off for the project or for any AI that would read it.
pub(super) fn allowed<'a>(root: &FsPath, name: &str, readers: impl IntoIterator<Item = &'a str>) -> Result<()> {
    let all = registry(root)?;
    let Some((_, record)) = all.iter().find(|(key, _)| key.eq_ignore_ascii_case(&format!("skill/{name}"))) else { return Ok(()) };
    if record.off { bail!("/{name} is switched off for this project (Plugins page)"); }
    if let Some(agent) = readers.into_iter().find(|agent| record.off_for.iter().any(|off| off == agent)) {
        bail!("/{name} is switched off for {agent} (Plugins page)");
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase")]
pub(super) enum Change {
    Remove { key: String },
    Rollback { key: String },
    Switch { key: String, off: bool, #[serde(default)] off_for: Vec<String> },
}

fn change_item(root: &FsPath, change: Change) -> Result<String> {
    let (Change::Remove { key } | Change::Rollback { key } | Change::Switch { key, .. }) = &change;
    let mut all = registry(root)?;
    let mut record = all.get(key).cloned().context("That is not an imported component")?;
    let (kind, name) = key.split_once('/').context("Invalid component")?;
    if !valid_id(name) { bail!("Invalid component"); }
    let now = current(root, kind, name)?;
    let untouched = now.as_deref().is_some_and(|text| hash(text) == record.hash);
    let said = match &change {
        Change::Switch { off, off_for, .. } => {
            if kind != "skill" { bail!("Choose which AIs use an MCP server under Tools & MCP"); }
            (record.off, record.off_for) = (*off, off_for.clone());
            all.insert(key.clone(), record);
            format!("Saved what may use {name}.")
        }
        Change::Rollback { .. } => {
            let previous = record.previous.take().context("There is no earlier version")?;
            if !untouched { bail!("You changed {name} after installing it, so it was left as it is."); }
            write(root, kind, name, &previous)?;
            (record.hash, record.revision) = (hash(&previous), "rolled back".into());
            all.insert(key.clone(), record);
            format!("Rolled {name} back.")
        }
        Change::Remove { .. } => {
            all.remove(key);
            let mut raw = if kind == "mcp" { settings(root)? } else { Value::Null };
            let keyed = kind == "mcp" && server(&raw, name)?.as_ref().is_some_and(holds_keys);
            if now.is_none() {
                format!("{name} was already gone.")
            } else if !untouched || keyed {
                format!("Kept your changed copy of {name}; it is no longer tracked as imported.")
            } else if kind == "mcp" {
                if let Some(servers) = raw["mcp_servers"].as_object_mut() { servers.remove(name); }
                for agent in raw["agents"].as_object_mut().into_iter().flat_map(|agents| agents.values_mut()) {
                    if let Some(list) = agent["mcp"].as_array_mut() { list.retain(|server| server != name); }
                }
                replace(&root.join("hive.json"), &raw)?;
                format!("Removed {name}.")
            } else {
                let path = skill_path(root, name)?;
                fs::remove_file(&path)?;
                // Only an empty folder goes; anything you put beside the skill stays.
                if let Some(folder) = path.parent() { let _ = fs::remove_dir(folder); }
                format!("Removed {name}.")
            }
        }
    };
    replace(&root.join(REGISTRY), &all)?;
    Ok(said)
}

fn listing(root: &FsPath) -> Result<Value> {
    let mut list = Vec::new();
    for (key, record) in registry(root)? {
        let Some((kind, name)) = key.split_once('/').filter(|(_, name)| valid_id(name)) else { continue };
        let now = current(root, kind, name)?;
        let status = match &now {
            None => "missing",
            Some(text) if hash(text) == record.hash => "ok",
            Some(_) => "edited",
        };
        list.push(json!({"key": key, "source": record.source, "revision": record.revision, "license": record.license,
            "status": status, "previous": record.previous.is_some(), "off": record.off, "off_for": record.off_for,
            "current": now}));
    }
    Ok(json!({"plugins": list}))
}

fn administrator(app: &App, headers: &HeaderMap, id: &str, write: bool) -> Result<(Identity, Project), (StatusCode, Json<Value>)> {
    let (user, project) = access(app, headers, id, write, write)?;
    if !user.admin { return Err(err(StatusCode::FORBIDDEN, Code::Configuration, "Administrator required")); }
    Ok((user, project))
}

pub(super) async fn list(State(app): State<App>, headers: HeaderMap, Path(id): Path<String>) -> Reply {
    let (_, project) = administrator(&app, &headers, &id, false)?;
    Ok(Json(listing(&project.root).map_err(task_error)?))
}

pub(super) async fn change(State(app): State<App>, headers: HeaderMap, Path(id): Path<String>,
    Json(wanted): Json<Change>) -> Reply {
    let (user, project) = administrator(&app, &headers, &id, true)?;
    let _guard = project.gate.try_lock().map_err(|_| err(StatusCode::CONFLICT, Code::Task, "Project busy"))?;
    let said = change_item(&project.root, wanted).map_err(task_error)?;
    audit(&project, &user, &format!("plugin: {said}"));
    Ok(Json(json!({"said": said})))
}

pub(super) async fn add(State(app): State<App>, headers: HeaderMap, Path(id): Path<String>,
    Json(item): Json<Value>) -> Reply {
    let (user, project) = administrator(&app, &headers, &id, true)?;
    let _guard = project.gate.try_lock().map_err(|_| err(StatusCode::CONFLICT, Code::Task, "Project busy"))?;
    let name = install(&project.root, item).map_err(task_error)?;
    audit(&project, &user, &format!("imported {name}"));
    Ok(Json(json!({"saved": name})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_preserve_existing_files_and_never_assign_servers() {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::create_dir(&root).unwrap();
        fs::write(root.join("hive.json"), include_str!("../../examples/hive.json")).unwrap();
        let skill = |name: &str| json!({"kind":"skill","name":name,"body":"Test report"});
        install(&root, skill("checks")).unwrap();
        assert!(install(&root, skill("checks")).is_err());
        assert!(install(&root, skill("../outside")).is_err());
        assert!(install(&root, skill("debugging")).is_err());
        let server = || json!({"kind":"mcp","name":"unused","command":"not-a-real-executable"});
        install(&root, server()).unwrap();
        assert!(install(&root, server()).is_err());
        let cfg: Config = serde_json::from_slice(&fs::read(root.join("hive.json")).unwrap()).unwrap();
        assert!(cfg.mcp_servers["unused"].allowed_tools.is_empty());
        assert!(cfg.agents.values().all(|a| !a.mcp.contains(&"unused".to_string())));
        assert!(serde_json::from_value::<Item>(json!({"kind":"mcp","name":"bad","command":"x","env":{"KEY":"private"}})).is_err());
        let older = json!({"kind":"mcp","name":"older","url":"https://example.org/sse","sse":true});
        install(&root, older).unwrap();
        let cfg: Config = serde_json::from_slice(&fs::read(root.join("hive.json")).unwrap()).unwrap();
        assert!(cfg.mcp_servers["older"].sse);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn imported_parts_update_roll_back_and_leave_your_edits() {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::create_dir(&root).unwrap();
        fs::write(root.join("hive.json"), include_str!("../../examples/hive.json")).unwrap();
        let skill = |body: &str, source: &str, update: bool| json!({"kind":"skill","name":"checks","body":body,
            "source":source,"license":"MIT License","update":update});
        let file = root.join("skills/checks/SKILL.md");
        let text = || fs::read_to_string(&file).unwrap();
        let key = || "skill/checks".to_owned();
        install(&root, skill("one", "repo", false)).unwrap();
        assert!(install(&root, skill("two", "elsewhere", true)).is_err());
        install(&root, skill("two", "repo", true)).unwrap();
        change_item(&root, Change::Rollback { key: key() }).unwrap();
        assert_eq!(text(), "one");

        change_item(&root, Change::Switch { key: key(), off: false, off_for: vec!["claude".into()] }).unwrap();
        assert!(allowed(&root, "checks", ["codex"]).is_ok() && allowed(&root, "Checks", ["claude"]).is_err());
        change_item(&root, Change::Switch { key: key(), off: true, off_for: Vec::new() }).unwrap();
        assert!(allowed(&root, "checks", []).is_err() && allowed(&root, "other", []).is_ok());

        fs::write(&file, "mine").unwrap();
        assert!(install(&root, skill("three", "repo", true)).is_err());
        assert_eq!(listing(&root).unwrap()["plugins"][0]["status"], "edited");
        change_item(&root, Change::Remove { key: key() }).unwrap();
        assert_eq!(text(), "mine", "a changed skill is kept");
        assert!(listing(&root).unwrap()["plugins"].as_array().unwrap().is_empty());

        let docs = |command: &str, update: bool| json!({"kind":"mcp","name":"docs","command":command,"update":update});
        install(&root, docs("first", false)).unwrap();
        let mut raw = settings(&root).unwrap();
        raw["mcp_servers"]["docs"]["allowed_tools"] = json!(["search"]);
        fs::write(root.join("hive.json"), raw.to_string()).unwrap();
        let mut newer = docs("first", true);
        newer["args"] = json!(["--v2"]);
        install(&root, newer).unwrap();
        assert_eq!(settings(&root).unwrap()["mcp_servers"]["docs"]["allowed_tools"], json!(["search"]));
        let mut raw = settings(&root).unwrap();
        raw["mcp_servers"]["docs"]["env"] = json!({"KEY": "yours"});
        fs::write(root.join("hive.json"), raw.to_string()).unwrap();
        assert!(install(&root, docs("second", true)).is_err(), "keys are not handed to a new program");
        change_item(&root, Change::Remove { key: "mcp/docs".into() }).unwrap();
        assert!(settings(&root).unwrap()["mcp_servers"]["docs"]["env"]["KEY"] == "yours");

        install(&root, json!({"kind":"mcp","name":"gone","command":"x"})).unwrap();
        let mut raw = settings(&root).unwrap();
        let first = raw["agents"].as_object().unwrap().keys().next().unwrap().clone();
        raw["agents"][&first]["mcp"] = json!(["gone"]);
        fs::write(root.join("hive.json"), raw.to_string()).unwrap();
        change_item(&root, Change::Remove { key: "mcp/gone".into() }).unwrap();
        let raw = settings(&root).unwrap();
        assert!(raw["mcp_servers"].get("gone").is_none() && raw["agents"][&first]["mcp"] == json!([]));
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn only_an_administrator_can_install() {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::create_dir(&root).unwrap();
        let project = Project { root: root.clone(), gate: Arc::new(Mutex::new(())) };
        let user = |token: &str, admin| Identity { name: token.into(), admin, token: token.into(),
            projects: BTreeMap::from([("game".into(), Role::Owner)]) };
        let app = App { users: Arc::new(vec![user("owner", false), user("admin", true)]),
            projects: Arc::new(BTreeMap::from([("game".into(), project)])),
            slots: Arc::new(Semaphore::new(1)), turns: Default::default() };
        let install = |token: &str| {
            let mut headers = HeaderMap::new();
            headers.insert("authorization", format!("Bearer {token}").parse().unwrap());
            add(State(app.clone()), headers, Path("game".into()),
                Json(json!({"kind":"skill","name":"checks","body":"Test"})))
        };
        assert!(install("owner").await.is_err());
        assert!(!root.join("skills").exists());
        assert!(install("admin").await.is_ok());
        fs::remove_dir_all(root).unwrap();
    }
}

//! Add one reviewed item. Importing never starts processes or grants tools to an agent.
use super::*;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub(super) enum Item {
    Skill { name: String, body: String },
    Mcp { name: String, #[serde(default)] command: String, #[serde(default)] args: Vec<String>, url: Option<String>,
        #[serde(default)] sse: bool },
}

fn install(root: &FsPath, item: Item) -> Result<String> {
    let name = match &item { Item::Skill {name,..} | Item::Mcp {name,..} => name };
    if !valid_id(name) { bail!("Choose an ID with 1–64 letters, digits, hyphens or underscores"); }
    match item {
        Item::Skill {name, body} => {
            let path = skill_path(root, &name)?;
            if STARTER_SKILLS.iter().any(|(id,_,_)| id.eq_ignore_ascii_case(&name)) ||
                path.symlink_metadata().is_ok() {
                bail!("Skill already exists. Choose a different name.");
            }
            write_skill(root, &name, &body)?;
            Ok(name)
        }
        Item::Mcp {name, command, args, url, sse} => {
            let path = root.join("hive.json");
            let mut raw: Value = serde_json::from_slice(&fs::read(&path)?)?;
            let config: Config = serde_json::from_value(raw.clone())?;
            if config.mcp_servers.contains_key(&name) || config.agents.values().any(|a| a.mcp.contains(&name)) {
                bail!("MCP name already used or assigned. Choose another name.");
            }
            if let Some(address) = &url {
                let parsed = reqwest::Url::parse(address)?;
                if !parsed.username().is_empty() || parsed.password().is_some() || parsed.query().is_some()
                    || parsed.fragment().is_some() || !args.is_empty() {
                    bail!("Use a plain server URL without credentials, query, fragment or arguments");
                }
            }
            let sse = sse && url.is_some();
            let server = hive_mind::mcp::Server { program: command, args, url, sse, ..Default::default() };
            server.check()?;
            raw["mcp_servers"][&name] = serde_json::to_value(server)?;
            let tmp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
            fs::write(&tmp, serde_json::to_vec_pretty(&raw)?)?;
            fs::rename(tmp, path)?;
            Ok(name)
        }
    }
}

pub(super) async fn add(State(app): State<App>, headers: HeaderMap, Path(id): Path<String>,
    Json(item): Json<Item>) -> Reply {
    let (user, project) = access(&app, &headers, &id, true, true)?;
    if !user.admin { return Err(err(StatusCode::FORBIDDEN, Code::Configuration, "Administrator required")); }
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
        let skill = |name: &str| Item::Skill {name:name.into(), body:"Test report".into()};
        install(&root, skill("checks")).unwrap();
        assert!(install(&root, skill("checks")).is_err());
        assert!(install(&root, skill("../outside")).is_err());
        assert!(install(&root, skill("debugging")).is_err());
        let server = || Item::Mcp {name:"unused".into(), command:"not-a-real-executable".into(), args: vec![], url:None, sse:false};
        install(&root, server()).unwrap();
        assert!(install(&root, server()).is_err());
        let cfg: Config = serde_json::from_slice(&fs::read(root.join("hive.json")).unwrap()).unwrap();
        assert!(cfg.mcp_servers["unused"].allowed_tools.is_empty());
        assert!(cfg.agents.values().all(|a| !a.mcp.contains(&"unused".to_string())));
        assert!(serde_json::from_value::<Item>(json!({"kind":"mcp","name":"bad","command":"x","env":{"KEY":"private"}})).is_err());
        let older = json!({"kind":"mcp","name":"older","url":"https://example.org/sse","sse":true});
        install(&root, serde_json::from_value(older).unwrap()).unwrap();
        let cfg: Config = serde_json::from_slice(&fs::read(root.join("hive.json")).unwrap()).unwrap();
        assert!(cfg.mcp_servers["older"].sse);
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
                Json(Item::Skill { name: "checks".into(), body: "Test".into() }))
        };
        assert!(install("owner").await.is_err());
        assert!(!root.join("skills").exists());
        assert!(install("admin").await.is_ok());
        fs::remove_dir_all(root).unwrap();
    }
}

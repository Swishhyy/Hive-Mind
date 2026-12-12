//! Writes out where a chat stands, to carry on elsewhere. No AI is asked, so it works when
//! every allowance is used up.
use super::*;

const EXCHANGES: usize = 30;

/// `GET …/chats/{key}/handoff`: Markdown about one of your own chats.
pub(super) async fn export(State(a): State<App>, h: HeaderMap, Path((id, key)): Path<(String, String)>) -> Reply {
    let (user, project) = access(&a, &h, &id, true, false)?;
    let (assistant, thread) = match key.split_once('.') {
        Some((assistant, id)) => (assistant, Some(uuid::Uuid::parse_str(id).map_err(|e|
            err(StatusCode::BAD_REQUEST, Code::Configuration, e))?)),
        None => (key.as_str(), None),
    };
    if !valid_id(assistant) { return Err(err(StatusCode::BAD_REQUEST, Code::Configuration, "Invalid assistant ID")); }
    let path = history_path(&project.root, &user.name, assistant, thread);
    let history = read_history(&path).map_err(task_error)?;
    if history.is_empty() { return Err(err(StatusCode::NOT_FOUND, Code::Storage, "That chat has no messages")); }

    let mut text = format!("# Handoff: {}\n\nChat with {assistant}. Check the files before repeating any work.\n",
        memory::truncate(history[0].0.lines().next().unwrap_or_default(), 80));
    if history.last().is_some_and(|(_, answer)| answer.is_empty()) {
        text.push_str("\n**The last message has no finished reply.**\n");
        if let Ok(progress) = fs::read_to_string(path.with_extension("progress")) {
            text.push_str(&format!("\n## Reports from the unfinished reply\n\n{progress}\n"));
        }
    }
    // The folder, its checkouts and the accounts are the server operator's.
    if user.admin {
        let config = config(&project).map_err(task_error)?;
        state(&mut text, &project.root, &config).await;
    }
    let skipped = history.len().saturating_sub(EXCHANGES);
    text.push_str("\n## Conversation\n");
    if skipped > 0 { text.push_str(&format!("\n{skipped} earlier messages are left out.\n")); }
    for (asked, answer) in &history[skipped..] {
        text.push_str(&format!("\n### You\n\n{}\n\n### Reply\n\n{}\n", memory::truncate(asked, 4000),
            if answer.is_empty() { "(none)".into() } else { memory::truncate(answer, 4000) }));
    }
    audit(&project, &user, "handoff_exported");
    Ok(Json(json!({"text": text})))
}

/// `GET …/summary`: what your chats did in the last day, newest first.
pub(super) async fn summary(State(a): State<App>, h: HeaderMap, Path(id): Path<String>) -> Reply {
    let (user, project) = access(&a, &h, &id, true, false)?;
    let mut recent: Vec<_> = fs::read_dir(project.root.join(".hive/chats").join(&user.name)).into_iter().flatten().flatten()
        .filter(|entry| entry.path().extension().is_some_and(|kind| kind == "json"))
        .filter_map(|entry| Some((entry.metadata().and_then(|m| m.modified()).ok()?, entry.path())))
        .filter(|(at, _)| at.elapsed().is_ok_and(|age| age.as_secs() < 86_400))
        .collect();
    recent.sort_by(|a, b| b.0.cmp(&a.0));
    let mut text = "# The last 24 hours\n".to_owned();
    if recent.is_empty() { text.push_str("\nNo chat changed.\n"); }
    for (at, path) in recent {
        let Ok(history) = read_history(&path) else { continue };
        let Some((asked, answer)) = history.last() else { continue };
        let outcome = match answer.as_str() {
            "" => "no finished reply",
            answer if answer.starts_with("**Work incomplete**") => "incomplete",
            _ => "answered",
        };
        let hours = at.elapsed().map_or(0, |age| age.as_secs() / 3600);
        text.push_str(&format!("\n## {} — {outcome}, {hours}h ago\n\n**Asked:** {}\n",
            memory::truncate(history[0].0.lines().next().unwrap_or_default(), 80), memory::truncate(asked, 600)));
        if !answer.is_empty() { text.push_str(&format!("\n{}\n", memory::truncate(answer, 1500))); }
    }
    if user.admin {
        let config = config(&project).map_err(task_error)?;
        state(&mut text, &project.root, &config).await;
    }
    Ok(Json(json!({"text": text})))
}

async fn state(text: &mut String, root: &FsPath, config: &Config) {
    text.push_str("\n## Folder\n\n");
    match &config.work_folder {
        None => text.push_str("No folder was chosen.\n"),
        Some(work) => {
            let folder = PathBuf::from(&work.path);
            text.push_str(&format!("`{}`\n", work.path));
            if let Some(repository) = hive_mind::git::detect(&folder).await {
                text.push_str(&format!("\nBranch `{}` at {}.\n", repository.branch,
                    hive_mind::git::revision(&folder).await.unwrap_or_else(|| "no commit yet".into())));
                if let Ok(files) = hive_mind::git::uncommitted(&folder).await {
                    if !files.is_empty() {
                        text.push_str("\nNot committed:\n");
                        for file in files.iter().take(100) { text.push_str(&format!("- {file}\n")); }
                        if files.len() > 100 { text.push_str(&format!("- and {} more\n", files.len() - 100)); }
                    }
                }
            }
            for checkout in hive_mind::workspace::list(&folder).unwrap_or_default() {
                text.push_str(&format!("\nWorker checkout `{}`: {} uncommitted files, {} own commits.\n",
                    checkout.path, checkout.files.len(), checkout.commits));
            }
        }
    }
    if !config.checks.is_empty() {
        text.push_str("\nChecks that must pass:\n");
        for check in &config.checks {
            text.push_str(&format!("- `{} {}`{}\n", check.program, check.args.join(" "), if check.optional { " (optional)" } else { "" }));
        }
    }
    text.push_str("\n## Usage\n\n");
    let readings = hive_mind::usage::readings(config, root, 300).await;
    if readings.is_empty() { text.push_str("No AI here reports its usage.\n"); }
    let now = hive_mind::usage::now();
    for (name, reading) in readings {
        let Some(reading) = reading else { text.push_str(&format!("- {name}: not reported\n")); continue };
        let windows: Vec<String> = reading.windows.iter().map(|window| {
            let label = window.label.clone().unwrap_or_else(|| match window.window_minutes {
                0 => "limit".into(), 10080 => "weekly".into(), m => format!("{}-hour", m / 60),
            });
            let resets = match window.resets_at.saturating_sub(now) / 60 {
                0 => String::new(), m => format!(", resets in {}h {}m", m / 60, m % 60),
            };
            format!("{label} {:.0}% used{resets}", window.used_percent)
        }).collect();
        text.push_str(&format!("- {name}: {} (read {} minutes ago)\n", windows.join("; "), now.saturating_sub(reading.at) / 60));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_handoff_needs_no_ai_and_only_the_operator_sees_the_folder() {
        let root = std::env::temp_dir().join(format!("hive-handoff-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("hive.json"), include_str!("../../examples/hive.json")).unwrap();
        for who in ["owner", "guest"] {
            begin_history(&history_path(&root, who, "team", None), "Add a shop").unwrap();
        }
        let user = |name: &str, admin| Identity { name: name.into(), admin, token: format!("{name}-token"),
            projects: BTreeMap::from([("alpha".into(), Role::Developer)]) };
        let app = App { users: Arc::new(vec![user("owner", true), user("guest", false)]),
            projects: Arc::new(BTreeMap::from([("alpha".into(), Project { root: root.clone(), gate: Arc::new(Mutex::new(())) })])),
            slots: Arc::new(Semaphore::new(1)), turns: Default::default() };
        for (who, operator) in [("owner", true), ("guest", false)] {
            let mut headers = HeaderMap::new();
            headers.insert("authorization", format!("Bearer {who}-token").parse().unwrap());
            let Ok(Json(reply)) = export(State(app.clone()), headers, Path(("alpha".into(), "team".into()))).await else { panic!("{who}") };
            let text = reply["text"].as_str().unwrap();
            assert!(text.contains("Add a shop") && text.contains("no finished reply"), "{text}");
            assert_eq!(text.contains("## Usage"), operator, "{text}");
            let mut headers = HeaderMap::new();
            headers.insert("authorization", format!("Bearer {who}-token").parse().unwrap());
            let Ok(Json(day)) = summary(State(app.clone()), headers, Path("alpha".into())).await else { panic!("{who}") };
            assert!(day["text"].as_str().unwrap().contains("Add a shop — no finished reply"), "{day}");
        }
        fs::remove_dir_all(root).unwrap();
    }
}

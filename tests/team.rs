//! The team engine against a scripted model: what the user gets, and how many calls it costs.

use axum::{extract::State, http::StatusCode, routing::post, Json, Router};
use hive_mind::{model::{Config, Provider}, team::{self, Plan}};
use serde_json::{json, Value};
use std::{collections::VecDeque, fs, path::PathBuf, sync::{Arc, Mutex}};

#[derive(Default)]
struct Script {
    /// Replies the head gives, in order.
    head: VecDeque<String>,
    calls: Vec<String>,
    prompts: Vec<String>,
    /// AIs that answer with a server error.
    down: Vec<String>,
}

async fn model(State(script): State<Arc<Mutex<Script>>>, Json(body): Json<Value>) -> (StatusCode, Json<Value>) {
    let who = body["model"].as_str().unwrap_or_default().to_owned();
    let mut script = script.lock().unwrap();
    script.calls.push(who.clone());
    script.prompts.push(body["messages"][0]["content"].as_str().unwrap_or_default().to_owned());
    if script.down.contains(&who) {
        return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": "out of usage"})));
    }
    let content = match who.as_str() {
        "manager" => script.head.pop_front().unwrap_or_else(|| "nothing scripted".into()),
        "sage" => "Advice: split it in two.".into(),
        other => format!("report from {other}"),
    };
    (StatusCode::OK, Json(json!({"message": {"content": content}})))
}

struct Setup {
    config: Config,
    root: PathBuf,
    script: Arc<Mutex<Script>>,
}

impl Setup {
    async fn new(head: &[&str], advisor: bool, reviews: bool) -> Self {
        let script = Arc::new(Mutex::new(Script { head: head.iter().map(|s| s.to_string()).collect(), ..Script::default() }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().route("/api/chat", post(model)).with_state(script.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let root = std::env::temp_dir().join(format!("hive-team-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("vault")).unwrap();
        let mut config: Config = serde_json::from_str(include_str!("../examples/hive.json")).unwrap();
        config.vault = root.join("vault");
        if advisor {
            let sage = config.agents["manager"].clone();
            config.agents.insert("sage".into(), sage);
            config.team.advisor = Some("sage".into());
        }
        for (name, agent) in &mut config.agents {
            agent.provider = Provider::Ollama { endpoint: endpoint.clone(), model: name.clone() };
        }
        config.team.head = Some("manager".into());
        config.team.head_reviews = reviews;
        Self { config, root, script }
    }

    /// Plans and, if the head delegated, runs the plan. Returns the answer the user sees.
    async fn ask(&self, message: &str) -> anyhow::Result<String> {
        let request = team::Request { config: &self.config, root: &self.root, message, background: "", members: &[], folder: None };
        match team::plan(&request, &|_| {}).await? {
            (Plan::Answer(answer), _) => Ok(answer),
            (Plan::Delegate(tasks), progress) => team::run(&request, &tasks, progress, &|_| {}).await,
        }
    }

    /// A second AI with the same role, on the same stand-in server.
    fn double(&mut self, name: &str, of: &str, role: &str) {
        self.config.agents.get_mut(of).unwrap().role = role.into();
        let mut agent = self.config.agents[of].clone();
        if let Provider::Ollama { model, .. } = &mut agent.provider { *model = name.into(); }
        self.config.agents.insert(name.into(), agent);
        self.config.team.preferred.insert(role.into(), of.into());
    }

    fn fail(&self, name: &str) {
        self.script.lock().unwrap().down.push(name.into());
    }

    fn calls(&self) -> Vec<String> {
        self.script.lock().unwrap().calls.clone()
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// The reported bug: a game vault must not reach a chat that did not pick it.
#[tokio::test]
async fn a_chat_is_sent_only_the_vaults_it_picked() {
    let mut setup = Setup::new(&[PLAN, PLAN], false, false).await;
    let vault = format!("Games-{}", uuid::Uuid::new_v4());
    let folder = setup.root.join("vault").join("Imports").join(&vault);
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("rules.md"), "zebra rule from the game vault").unwrap();
    let sent = |setup: &Setup| std::mem::take(&mut setup.script.lock().unwrap().prompts).join("\n");
    let records = |path: PathBuf| fs::read_dir(path.join("Sessions")).map_or(0, |found| found.count());

    setup.config.chat_vaults = Some(Vec::new());
    setup.ask("zebra").await.unwrap();
    assert!(!sent(&setup).contains("from the game vault"));
    assert_eq!((records(setup.root.join("vault")), records(folder.clone())), (1, 0));

    setup.config.chat_vaults = Some(vec![vault]);
    setup.ask("zebra").await.unwrap();
    assert!(sent(&setup).contains("from the game vault"));
    // The record of that reply stays with the vault, out of other chats' reach.
    assert_eq!((records(setup.root.join("vault")), records(folder)), (1, 1));
}

#[tokio::test]
async fn the_orchestrator_is_chosen_never_guessed() {
    let mut config: Config = serde_json::from_str(include_str!("../examples/hive.json")).unwrap();
    // Older settings name a coordinator for the team.
    assert_eq!(team::head_id(&config).unwrap(), "manager");
    assert!(config.agents.values().all(|agent| agent.more_roles.is_empty()));
    config.assistants.clear();
    assert!(team::head_id(&config).unwrap_err().to_string().contains("No orchestrator"));
    config.agents.get_mut("reviewer").unwrap().role = "orchestrator".into();
    config.team.head = Some("manager".into());
    assert_eq!(team::head_id(&config).unwrap(), "reviewer");
    // The advisor is a role too, and it is never also the orchestrator.
    config.agents.get_mut("researcher").unwrap().role = "advisor".into();
    assert_eq!(team::advisor_id(&config, "reviewer"), Some("researcher"));
    assert_eq!(team::advisor_id(&config, "researcher"), None);
    // Two with the role: the preferred one, and without a preference neither.
    config.agents.get_mut("manager").unwrap().role = "orchestrator".into();
    config.team.head = None;
    assert!(team::head_id(&config).is_err());
    config.team.preferred.insert("orchestrator".into(), "reviewer".into());
    assert_eq!(team::head_id(&config).unwrap(), "reviewer");
    config.agents.get_mut("manager").unwrap().role = "Project manager".into();
    config.team.head = Some("manager".into());
    // Losing it promotes nobody.
    config.agents.remove("reviewer");
    config.team.head = None;
    assert!(team::head_id(&config).is_err());
    config.agents.remove("researcher");
    assert_eq!(team::head_id(&config).unwrap(), "manager");
}

#[tokio::test]
async fn spare_orchestrators_get_no_tasks_and_the_preferred_specialist_is_marked() {
    let mut setup = Setup::new(&["ok"], false, true).await;
    let spare = setup.config.agents["researcher"].clone();
    for (name, role) in [("spare", "orchestrator"), ("second", "coder"), ("first", "coder")] {
        let mut agent = spare.clone();
        agent.role = role.into();
        setup.config.agents.insert(name.into(), agent);
    }
    setup.config.team.preferred.insert("coder".into(), "second".into());
    setup.ask("hi").await.unwrap();
    let prompt = setup.script.lock().unwrap().prompts[0].clone();
    assert!(!prompt.contains("- spare:"), "{prompt}");
    assert!(prompt.contains("- first:") && prompt.contains("- second: Coder"), "{prompt}");
    assert!(prompt.lines().any(|line| line.starts_with("- second:") && line.ends_with("(preferred for this role)")), "{prompt}");
}

#[tokio::test]
async fn another_orchestrator_takes_over_and_the_answer_says_so() {
    let mut setup = Setup::new(&[], false, true).await;
    setup.double("backup", "manager", "orchestrator");
    setup.fail("manager");
    let answer = setup.ask("hello").await.unwrap();
    assert!(answer.starts_with("report from backup"), "{answer}");
    assert!(answer.contains("manager could not answer, so backup took over"), "{answer}");
    assert_eq!(setup.calls(), ["manager", "backup"]);
}

#[tokio::test]
async fn another_specialist_takes_over_and_the_failed_one_is_not_asked_again() {
    let redo = r#"{"redo":[{"to":"researcher","task":"again"}]}"#;
    let mut setup = Setup::new(&[PLAN, redo, "Final"], false, true).await;
    setup.double("scholar", "researcher", "Research and analysis");
    setup.fail("researcher");
    let answer = setup.ask("why?").await.unwrap();
    assert!(answer.starts_with("Final") && answer.contains("researcher could not answer, so scholar took over"), "{answer}");
    assert_eq!(setup.calls(), ["manager", "researcher", "scholar", "manager", "scholar", "manager"]);
    let prompts = setup.script.lock().unwrap().prompts.clone();
    assert!(prompts[2].contains("Another AI tried this and failed"), "{}", prompts[2]);
}

#[tokio::test]
async fn only_the_same_role_takes_over() {
    let mut setup = Setup::new(&[PLAN], false, true).await;
    setup.fail("researcher");
    let error = setup.ask("why?").await.unwrap_err().to_string();
    assert!(error.contains("No specialist could finish"), "{error}");
    assert_eq!(setup.calls(), ["manager", "researcher"]);

    setup.double("backup", "manager", "orchestrator");
    setup.fail("manager");
    setup.fail("backup");
    let error = format!("{:#}", setup.ask("why?").await.unwrap_err());
    assert!(error.contains("Every AI with this role failed"), "{error}");
}

#[tokio::test]
async fn nobody_outside_a_section_stands_in() {
    let mut setup = Setup::new(&[PLAN], false, true).await;
    setup.double("scholar", "researcher", "Research and analysis");
    setup.fail("researcher");
    let members = vec!["researcher".to_owned(), "reviewer".to_owned()];
    let request = team::Request { config: &setup.config, root: &setup.root, message: "why?", background: "", members: &members, folder: None };
    let (Plan::Delegate(tasks), progress) = team::plan(&request, &|_| {}).await.unwrap() else { panic!("expected a plan") };
    assert!(team::run(&request, &tasks, progress, &|_| {}).await.is_err());
    assert_eq!(setup.calls(), ["manager", "researcher"]);
}

#[tokio::test]
async fn an_orchestrator_that_also_codes_can_take_the_task_itself() {
    let own = r#"{"tasks":[{"to":"manager","task":"do it yourself"}]}"#;
    let mut setup = Setup::new(&[own, "my own work", "Final"], false, true).await;
    let manager = setup.config.agents.get_mut("manager").unwrap();
    manager.role = "orchestrator".into();
    manager.more_roles = vec!["coder".into()];
    // Another coder must not take over leading, only another orchestrator.
    setup.config.agents.get_mut("reviewer").unwrap().role = "coder".into();
    assert_eq!(setup.ask("build it").await.unwrap(), "Final");
    let prompts = setup.script.lock().unwrap().prompts.clone();
    assert!(prompts[0].contains("Your role: Orchestrator") && !prompts[0].contains("Your role: Coder"), "{}", prompts[0]);
    assert!(prompts[0].lines().any(|l| l.starts_with("- manager: Coder") && l.contains("(this is you)")), "{}", prompts[0]);
    assert!(prompts[1].contains("Your role: Coder") && !prompts[1].contains("Your role: Orchestrator"), "{}", prompts[1]);

    setup.fail("manager");
    let error = format!("{:#}", setup.ask("again").await.unwrap_err());
    assert_eq!(setup.calls().last().unwrap(), "manager", "{error}");
}

const PLAN: &str = r#"{"tasks":[{"to":"researcher","task":"find the cause"}]}"#;

#[tokio::test]
async fn a_simple_message_costs_one_call() {
    let setup = Setup::new(&["Hi there"], true, true).await;
    assert_eq!(setup.ask("hello").await.unwrap(), "Hi there");
    assert_eq!(setup.calls(), ["manager"]);
}

#[tokio::test]
async fn delegated_work_is_reviewed_and_remembered() {
    let setup = Setup::new(&[PLAN, "Final answer"], false, true).await;
    assert_eq!(setup.ask("why does it crash?").await.unwrap(), "Final answer");
    assert_eq!(setup.calls(), ["manager", "researcher", "manager"]);
    let prompts = setup.script.lock().unwrap().prompts.clone();
    assert!(prompts[0].contains("- researcher:") && prompts[0].contains("- reviewer:"), "{}", prompts[0]);
    assert!(prompts[1].contains("find the cause") && prompts[1].contains("Never stop to ask"), "{}", prompts[1]);
    assert!(prompts[2].contains("report from researcher"), "{}", prompts[2]);
    let note = fs::read_dir(setup.root.join("vault/Sessions")).unwrap().next().unwrap().unwrap().path();
    let note = fs::read_to_string(note).unwrap();
    assert!(note.contains("why does it crash?") && note.contains("Final answer"), "{note}");
    // Model output never becomes part of the instructions every agent follows.
    assert!(!setup.root.join("hive-mind.md").exists());
}

#[tokio::test]
async fn without_review_the_head_is_not_called_again() {
    let setup = Setup::new(&[PLAN], false, false).await;
    assert_eq!(setup.ask("why?").await.unwrap(), "report from researcher");
    assert_eq!(setup.calls(), ["manager", "researcher"]);
}

#[tokio::test]
async fn an_unreadable_plan_becomes_a_direct_answer() {
    let setup = Setup::new(&[r#"{"tasks":"everything"}"#, "I will just answer"], false, true).await;
    assert_eq!(setup.ask("do it").await.unwrap(), "I will just answer");
    assert_eq!(setup.calls(), ["manager", "manager"]);
}

#[tokio::test]
async fn a_stuck_head_consults_the_advisor() {
    let setup = Setup::new(&[r#"{"tasks":[{"to":"nobody","task":"x"}]}"#, PLAN, "Done"], true, true).await;
    assert_eq!(setup.ask("hard one").await.unwrap(), "Done");
    assert_eq!(setup.calls(), ["manager", "sage", "manager", "researcher", "manager"]);
}

#[tokio::test]
async fn sending_work_back_is_bounded() {
    let redo = r#"{"redo":[{"to":"researcher","task":"again"}]}"#;
    let setup = Setup::new(&[PLAN, redo, redo, redo, redo], false, true).await;
    let answer = setup.ask("keep going").await.unwrap();
    assert!(answer.contains("report from researcher"), "{answer}");
    let prompts = setup.script.lock().unwrap().prompts.clone();
    assert!(prompts[3].contains("Your earlier report:\nreport from researcher"), "{}", prompts[3]);
    // Plan and first run, two corrections, then one final review that may not ask again.
    assert_eq!(setup.calls(), ["manager", "researcher", "manager", "researcher", "manager", "researcher", "manager"]);
}

/// Stand-ins for the official tools that print where they run and with what permission.
#[cfg(windows)]
mod folder {
    use super::*;

    fn tool(setup: &mut Setup, file: &str, lines: &str) -> Provider {
        setup.config.autonomy.allow_command_agents = true;
        let program = setup.root.join(file);
        fs::write(&program, format!("@echo off\r\n{lines}\r\n")).unwrap();
        Provider::Command {
            program: program.display().to_string(), args: vec!["-p".into()], account: None, model: None, effort: None,
        }
    }

    fn game(setup: &Setup) -> PathBuf {
        let game = setup.root.join("game");
        fs::create_dir_all(&game).unwrap();
        game
    }

    async fn ask(setup: &Setup, game: &std::path::Path, edits: bool) -> anyhow::Result<String> {
        let request = team::Request { config: &setup.config, root: &setup.root, message: "change it", background: "",
            members: &[], folder: Some((game, edits)) };
        let answer = match team::plan(&request, &|_| {}).await? {
            (Plan::Answer(answer), _) => answer,
            (Plan::Delegate(tasks), progress) => team::run(&request, &tasks, progress, &|_| {}).await?,
        };
        Ok(answer.replace('"', ""))
    }

    #[tokio::test]
    async fn a_specialist_that_can_edit_gets_the_folder_and_the_permission() {
        let mut setup = Setup::new(&[PLAN], false, false).await;
        let claude = tool(&mut setup, "claude.cmd", "cd\r\necho %*");
        setup.config.agents.get_mut("researcher").unwrap().provider = claude;
        let game = game(&setup);
        for (edits, flag) in [(true, "--permission-mode acceptEdits"), (false, "--disallowedTools")] {
            setup.script.lock().unwrap().head.push_front(PLAN.into());
            let answer = ask(&setup, &game, edits).await.unwrap();
            assert!(answer.starts_with(&game.display().to_string()) && answer.contains(flag), "{answer}");
        }
        let prompt = setup.script.lock().unwrap().prompts[0].clone();
        assert!(prompt.contains("hand each change to a specialist"), "{prompt}");
        assert!(prompt.contains("You cannot open the user's files"), "{prompt}");
    }

    #[tokio::test]
    async fn a_two_role_orchestrator_plans_read_only_and_edits_in_its_own_task() {
        let mut setup = Setup::new(&[], false, false).await;
        // The stand-in plans a task for itself while read only, and reports its flags when working.
        let claude = tool(&mut setup, "claude.cmd",
            "echo %* | find \"acceptEdits\" >nul && (echo %*) || (echo {\"tasks\":[{\"to\":\"manager\",\"task\":\"go\"}]})");
        let manager = setup.config.agents.get_mut("manager").unwrap();
        manager.provider = claude;
        manager.role = "orchestrator".into();
        manager.more_roles = vec!["coder".into()];
        let game = game(&setup);
        let answer = ask(&setup, &game, true).await.unwrap();
        assert!(answer.contains("--permission-mode acceptEdits"), "{answer}");
    }

    #[tokio::test]
    async fn the_orchestrator_edits_when_no_specialist_can() {
        let mut setup = Setup::new(&[], false, false).await;
        let claude = tool(&mut setup, "claude.cmd", "echo %*");
        setup.config.agents.get_mut("manager").unwrap().provider = claude;
        let game = game(&setup);
        let answer = ask(&setup, &game, true).await.unwrap();
        assert!(answer.contains("--permission-mode acceptEdits"), "{answer}");
        assert!(ask(&setup, &game, false).await.unwrap().contains("--disallowedTools"));
    }

    #[tokio::test]
    async fn an_ai_that_cannot_open_files_never_stands_in_for_one_that_can() {
        let mut setup = Setup::new(&[PLAN], false, false).await;
        setup.double("blind", "researcher", "Research and analysis");
        let broken = tool(&mut setup, "claude.cmd", "exit /b 1");
        setup.config.agents.get_mut("researcher").unwrap().provider = broken;
        let game = game(&setup);
        let error = ask(&setup, &game, true).await.unwrap_err().to_string();
        assert!(error.contains("No specialist could finish"), "{error}");
        assert_eq!(setup.calls(), ["manager"]);
    }
}

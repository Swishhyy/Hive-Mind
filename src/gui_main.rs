#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
use anyhow::{bail,Context,Result};
#[path = "server_main.rs"]
mod server;
#[cfg(windows)]
mod updater;
use eframe::egui;
use hive_mind::{api::Client,errors::{self,Code}};
use reqwest::Method;
use serde_json::{json,Value};
use std::{path::PathBuf,sync::mpsc::{self,Receiver},thread};

#[cfg(windows)]
enum UpdateEvent {
    Checked(Option<updater::Update>),
    Downloaded(PathBuf),
}

const HONEY: egui::Color32 = egui::Color32::from_rgb(248, 185, 64);

const CANVAS: egui::Color32 = egui::Color32::from_rgb(22, 22, 23);
const SIDEBAR: egui::Color32 = egui::Color32::from_rgb(27, 27, 29);
const SURFACE: egui::Color32 = egui::Color32::from_rgb(34, 34, 36);
const EDGE: egui::Color32 = egui::Color32::from_rgb(51, 50, 52);
const MUTED: egui::Color32 = egui::Color32::from_rgb(169, 165, 160);

fn nav_item(ui: &mut egui::Ui, label: &str, selected: bool) -> egui::Response {
    let label = if selected { egui::RichText::new(label).color(HONEY).strong() }
        else { egui::RichText::new(label) };
    ui.scope(|ui| {
        let widgets = &mut ui.style_mut().visuals.widgets;
        widgets.inactive.weak_bg_fill = SIDEBAR;
        widgets.hovered.weak_bg_fill = SURFACE;
        ui.add_sized([ui.available_width(), 30.0], egui::SelectableLabel::new(selected, label))
    }).inner
}

fn page_title(page: usize) -> &'static str {
    match page {
        0 => "Connection",
        1 => "Chat",
        2 => "Objectives",
        3 => "Assistants",
        4 => "Memory",
        5 => "Tools & MCP",
        6 => "Project",
        7 => "AI Providers",
        8 => "AI Connectors",
        9 => "Skills",
        10 => "Project instructions",
        _ => "Workspace",
    }
}

struct App {
    local_server_lifetime: Option<std::process::ChildStdin>,
    thread: Option<uuid::Uuid>,
    chats: Vec<Value>,
    skill: String,
    skills: Vec<Value>,
    skill_id: String,
    skill_body: String,
    skill_notice: String,
    memory_query: String,
    project_instruction_body: String,
    project_instruction_notice: String,
    objective_assistant: String,
    objective_draft: String,
    chat_mcp: bool,
    mcp_result: String,
    #[cfg(windows)]
    update_pending: Option<Receiver<Result<UpdateEvent>>>,
    #[cfg(windows)]
    available_update: Option<updater::Update>,
    #[cfg(windows)]
    update_status: String,
    #[cfg(windows)]
    startup_update: bool,
    #[cfg(windows)]
    startup_finish: Option<std::time::Instant>,
    client_only:bool, first_frame:bool, show_modes:bool, host_selected:bool, host_status:String,
    url:String,token:String,client:Option<Client>,projects:Vec<String>,project:String,
    assistants:Vec<String>,assistant:String,page:usize,input:String,run:String,
    output:String,config:String,server:String,tool:String,args:String,approved:bool,
    pending:Option<Receiver<Result<(String,Value)>>>,error:Option<String>,root:PathBuf,
    provider_id:String,provider_kind:usize,provider_endpoint:String,provider_model:String,provider_key:String,provider_role:String,provider_rules:String,provider_executable:String,provider_slots:usize,provider_models:Vec<String>,provider_assistant:bool,provider_enable:bool,team_id:String,team_coordinator:String,team_members:String,live:bool,last_poll:std::time::Instant,task_view:Option<Value>,run_list:Vec<Value>,history:Vec<(String,String)>,draft:Option<Value>,
}
impl App{
    fn new(client_only:bool)->Self{
        Self{local_server_lifetime:None,thread:Some(uuid::Uuid::new_v4()),chats:vec![],skill:String::new(),skills:vec![],skill_id:String::new(),skill_body:String::new(),skill_notice:String::new(),memory_query:String::new(),project_instruction_body:String::new(),project_instruction_notice:String::new(),objective_assistant:String::new(),objective_draft:String::new(),chat_mcp:false,mcp_result:String::new(),#[cfg(windows)] update_pending:None, #[cfg(windows)] available_update:None, #[cfg(windows)] update_status:String::new(), #[cfg(windows)] startup_update:startup_update_enabled(), #[cfg(windows)] startup_finish:None, client_only,first_frame:true,show_modes:!client_only,host_selected:false,host_status:String::new(),provider_id:"manager".into(),provider_kind:0,provider_endpoint:"http://127.0.0.1:11434".into(),provider_model:"qwen2.5:7b".into(),provider_key:String::new(),provider_role:"General assistant".into(),provider_rules:"Follow project instructions. Be concise.".into(),provider_executable:String::new(),provider_slots:1,provider_models:vec![],provider_assistant:true,provider_enable:false,team_id:"team".into(),team_coordinator:"manager".into(),team_members:"manager,researcher,reviewer".into(),live:false,last_poll:std::time::Instant::now(),task_view:None,run_list:vec![],history:vec![],draft:None,url:std::env::var("HIVE_API_URL").unwrap_or_else(|_|"http://127.0.0.1:8787".into()),token:std::env::var("HIVE_API_TOKEN").unwrap_or_default(),client:None,projects:vec![],project:String::new(),assistants:vec![],assistant:String::new(),page:0,input:String::new(),run:String::new(),output:String::new(),config:String::new(),server:String::new(),tool:String::new(),args:"{}".into(),approved:false,pending:None,error:None,root:std::env::current_dir().unwrap_or_else(|_|".".into())}
    }
    fn report(&mut self,e:impl std::fmt::Display){self.error=Some(errors::record(&self.root,Code::Startup,&e.to_string()));}
    fn start(&mut self,ctx:&egui::Context,tag:&str,method:Method,path:String,body:Option<Value>){
        if self.pending.is_some(){return;}
        let Some(client)=self.client.clone() else {self.report("Connect to a server first");return;};
        let tag=tag.to_owned();let(tx,rx)=mpsc::channel();let ctx=ctx.clone();self.pending=Some(rx);
        thread::spawn(move||{let r=(||->Result<(String,Value)>{let rt=tokio::runtime::Runtime::new()?;Ok((tag,rt.block_on(client.request(method,&path,body))?))})();let _=tx.send(r);ctx.request_repaint();});
    }
    fn connect(&mut self,ctx:&egui::Context){
        match Client::new(&self.url,&self.token){Ok(c)=>{self.client=Some(c);self.start(ctx,"projects",Method::GET,"/v1/projects".into(),None);},Err(e)=>self.report(e)}
    }
    fn credential(&self)->Result<keyring::Entry>{
        let workspace=self.root.canonicalize()?.to_string_lossy().into_owned();
        Ok(keyring::Entry::new("Hive-Mind local", &workspace)?)
    }
    fn local(&mut self,ctx:&egui::Context){
        // Reconnect to an existing local session using OS credential storage.
        let existing=(||->Result<(String,String)>{
            let url=std::fs::read_to_string(self.root.join(".hive/local-url"))?;
            let token=self.credential()?.get_password()?;
            Ok((url,token))
        })();
        if let Ok((url,token))=existing {
            if let Ok(client)=Client::new(&url,&token){
                let (tx,rx)=mpsc::channel();let ctx=ctx.clone();
                self.url=url;self.token=token;self.client=Some(client.clone());self.pending=Some(rx);
                thread::spawn(move||{let result=(||->Result<(String,Value)>{let rt=tokio::runtime::Runtime::new()?;Ok(("reconnect".into(),rt.block_on(client.request(Method::GET,"/v1/projects",None))?))})();let _=tx.send(result);ctx.request_repaint();});
                return;
            }
        }
        self.spawn_local(ctx);
    }
    fn spawn_local(&mut self,ctx:&egui::Context){
        let result=(||->Result<()>{
            let binary=std::env::current_exe()?;
            let root=self.root.clone();
            let token=format!("{}{}",uuid::Uuid::new_v4(),uuid::Uuid::new_v4());
            // An ephemeral port and token avoid interfering with another local server.
            let listener=std::net::TcpListener::bind("127.0.0.1:0")?;
            let port=listener.local_addr()?.port();drop(listener);
            let mut cmd=std::process::Command::new(binary);
            std::fs::create_dir_all(root.join(".hive"))?;
            let log=std::fs::OpenOptions::new().create(true).append(true).open(root.join(".hive/server.log"))?;
            let stderr=log.try_clone()?;
            cmd.args(["--server", "--desktop-owned"]).current_dir(root).env("HIVE_API_TOKEN",&token).env("HIVE_BIND",format!("127.0.0.1:{port}")).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::from(log)).stderr(std::process::Stdio::from(stderr));
            #[cfg(windows)] {use std::os::windows::process::CommandExt;cmd.creation_flags(0x08000000);}
            let mut child = cmd.spawn()?;
            self.local_server_lifetime = child.stdin.take();
            // Reap the child after it finishes draining active requests.
            thread::spawn(move || { let _ = child.wait(); });
            self.url=format!("http://127.0.0.1:{port}");self.token=token;
            let client=Client::new(&self.url,&self.token)?;self.client=Some(client.clone());
            // If keyring is unavailable, keep the session usable and let the user copy details.
            if self.credential().and_then(|e|Ok(e.set_password(&self.token)?)).is_ok(){
                let _=std::fs::write(self.root.join(".hive/local-url"),&self.url);
            }
            let(tx,rx)=mpsc::channel();let ctx=ctx.clone();self.pending=Some(rx);
            thread::spawn(move||{
                let result=(||->Result<(String,Value)>{
                    let rt=tokio::runtime::Runtime::new()?;
                    rt.block_on(async{for _ in 0..40{if let Ok(v)=client.request(Method::GET,"/v1/projects",None).await{return Ok(("projects".into(),v));}tokio::time::sleep(std::time::Duration::from_millis(250)).await;}bail!("Local server did not start")})
                })();let _=tx.send(result);ctx.request_repaint();
            });
            Ok(())
        })();if let Err(e)=result{self.report(e);}
    }
    fn poll(&mut self,ctx:&egui::Context){
        match self.pending.as_ref().map(|r|r.try_recv()){
            Some(Ok(Ok((tag,value))))=>{
                self.pending=None;
                match tag.as_str(){
                    "projects"|"reconnect"=>{self.skill.clear();self.skills.clear();self.skill_id.clear();self.skill_body.clear();self.skill_notice.clear();self.project_instruction_body.clear();self.project_instruction_notice.clear();self.memory_query.clear();self.chats.clear();self.history.clear();self.mcp_result.clear();self.chat_mcp=false;self.thread=Some(uuid::Uuid::new_v4());self.projects=value["projects"].as_array().into_iter().flatten().filter_map(|x|x.as_str().map(str::to_owned)).collect();self.project=self.projects.first().cloned().unwrap_or_default();if !self.project.is_empty(){self.start(ctx,"assistants",Method::GET,self.path("assistants"),None);}},
                    "assistants"=>{self.assistants=value["assistants"].as_object().map(|o|o.keys().cloned().collect()).unwrap_or_default();if !self.assistants.contains(&self.assistant){self.assistant=self.assistants.first().cloned().unwrap_or_default();}if self.page==0{self.page=1;}self.start(ctx,"chat_list",Method::GET,self.path("chats"),None);},
                    "mcp" => self.mcp_result=serde_json::to_string_pretty(&value).unwrap_or_default(),
                    "memory_import" => {
                        let count=value["count"].as_u64().unwrap_or_default();
                        let folder=value["folder"].as_str().unwrap_or_default();
                        self.output=format!("Imported {count} Markdown notes into {folder}.");
                    }
                    "project_instructions" => {
                        self.project_instruction_body=value["body"].as_str().unwrap_or_default().to_owned();
                        self.project_instruction_notice=value["imported"].as_str()
                            .map(|name|format!("Imported {name}")).unwrap_or_default();
                    }
                    "skills" => self.skills=value["skills"].as_array().cloned().unwrap_or_default(),
                    "skill_open" => {
                        self.skill_id=value["id"].as_str().unwrap_or_default().to_owned();
                        self.skill_body=value["body"].as_str().unwrap_or_default().to_owned();
                        self.skill_notice.clear();
                    }
                    "skill_saved" => {
                        self.skill_notice=format!("Saved {}", self.skill_id);
                        self.start(ctx,"skills",Method::GET,self.path("skills"),None);
                    }
                    "chat_list" => self.chats=value["chats"].as_array().cloned().unwrap_or_default(),
                    "chat_history" => {
                        self.assistant=value["assistant"].as_str().unwrap_or_default().to_owned();
                        self.thread=value["thread"].as_str().and_then(|id|uuid::Uuid::parse_str(id).ok());
                        self.history.clear();
                        self.input.clear();
                        for turn in value["turns"].as_array().into_iter().flatten() {
                            if let (Some(question),Some(answer))=(turn[0].as_str(),turn[1].as_str()) {
                                self.history.push(("You".into(),question.into()));
                                self.history.push(("Assistant".into(),answer.into()));
                            }
                        }
                    }
                    "provider_config"|"config"=>{self.config=serde_json::to_string_pretty(&value).unwrap_or_default();self.draft=Some(value);},
                    "provider_test"=>{
                        let reply=value["message"].as_str().unwrap_or_default().trim();
                        let found=value["executable"].as_str().map(|path|format!("Executable on server: {path}\n")).unwrap_or_default();
                        self.output=format!("Connection OK.\n{found}Reply: {reply}");
                    }
                    "provider_models"=>{self.provider_models=value["models"].as_array().into_iter().flatten().filter_map(|v|v.as_str().map(str::to_owned)).collect();self.output=serde_json::to_string_pretty(&value).unwrap_or_default();},
                    "provider_saved"=>{self.output="Provider saved. Test connection before using it.".into();self.start(ctx,"assistants",Method::GET,self.path("assistants"),None);},
                    "chat"=>{let text=value["message"].as_str().unwrap_or("").to_string();self.history.push(("Assistant".into(),text.clone()));self.output=text;self.start(ctx,"chat_list",Method::GET,self.path("chats"),None);},
                    "runs"=>{if value["tasks"].is_array(){self.run=value["id"].as_str().unwrap_or("").into();self.task_view=Some(value.clone());self.live=false;}else if let Some(runs)=value["runs"].as_array(){self.run_list=runs.clone();}self.output=serde_json::to_string_pretty(&value).unwrap_or_default();},
                    "auto_run"=>{self.run=value["id"].as_str().unwrap_or("").to_owned();self.task_view=Some(value.clone());self.live=true;self.last_poll=std::time::Instant::now();self.output="Objective planned and started.".into();},
                    "status"=>{if value["project_busy"].as_bool()==Some(false)||value["tasks"].as_array().is_some_and(|tasks|!tasks.is_empty()&&tasks.iter().all(|t|matches!(t["status"].as_str(),Some("complete"|"failed"|"blocked")))){self.live=false;}self.task_view=Some(value.clone());self.output=serde_json::to_string_pretty(&value).unwrap_or_default();},
                    "execute"=>{self.live=true;self.last_poll=std::time::Instant::now();self.output="Run started. Progress refreshes automatically.".into();},
                    _=>{if let Some(id)=value["id"].as_str(){self.run=id.to_string();}self.output=value["message"].as_str().or_else(||value["notes"].as_str()).map(str::to_owned).unwrap_or_else(||serde_json::to_string_pretty(&value).unwrap_or_default());}
                }
            }
            Some(Ok(Err(e)))=>{
                self.pending=None;
                match e.downcast_ref::<hive_mind::api::Failure>() {
                    Some(failure) if failure.code.is_some() => self.error=Some(errors::log(&self.root,failure.to_string())),
                    _ => self.report(e),
                }
            }
            Some(Err(mpsc::TryRecvError::Disconnected))=>{self.pending=None;self.report("Background worker failed");}
            _=>{}
        }
    }
    #[cfg(windows)]
    fn transfer_update(&mut self, context: &egui::Context, update: Option<updater::Update>) {
        let (tx, rx) = mpsc::channel();
        self.update_pending = Some(rx);
        self.update_status = if update.is_some() { "Downloading installer…" } else { "Checking GitHub…" }.into();
        let context = context.clone();
        thread::spawn(move || {
            let result = tokio::runtime::Runtime::new().map_err(anyhow::Error::from).and_then(|runtime| {
                runtime.block_on(async {
                    match update {
                        Some(update) => updater::download(update).await.map(UpdateEvent::Downloaded),
                        None => updater::check().await.map(UpdateEvent::Checked),
                    }
                })
            });
            let _ = tx.send(result);
            context.request_repaint();
        });
    }

    #[cfg(windows)]
    fn finish_startup(&mut self) {
        if self.startup_update {
            self.startup_finish = Some(std::time::Instant::now() + std::time::Duration::from_millis(300));
        }
    }

    #[cfg(windows)]
    fn local_server_is_idle(&self) -> bool {
        let path = self.root.join(".hive/server.lock");
        match std::fs::OpenOptions::new().read(true).write(true).open(path) {
            Ok(file) => fs2::FileExt::try_lock_exclusive(&file).is_ok(),
            Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        }
    }

    #[cfg(windows)]
    fn poll_update(&mut self, context: &egui::Context) {
        match self.update_pending.as_ref().map(|receiver| receiver.try_recv()) {
            Some(Ok(result)) => {
                self.update_pending = None;
                match result {
                    Ok(UpdateEvent::Checked(update)) => {
                        self.update_status = match &update {
                            Some(update) => format!("Update available: {}", update.name),
                            None => "You’re up to date.".into(),
                        };
                        self.available_update = update;
                        if self.startup_update && self.available_update.is_some() && self.local_server_is_idle() {
                            let update = self.available_update.take();
                            self.transfer_update(context, update);
                        } else {
                            self.finish_startup();
                        }
                    }
                    Ok(UpdateEvent::Downloaded(path)) => {
                        if !self.local_server_is_idle() {
                            self.update_status = "Update deferred while the local server is running.".into();
                            self.finish_startup();
                            return;
                        }
                        let mut installer = std::process::Command::new(path);
                        installer.arg(format!("/HIVEWAITPID={}", std::process::id())).arg("/LOG");
                        if self.startup_update {
                            installer.args(["/VERYSILENT", "/NORESTART", "/HIVEAUTO"]);
                        }
                        match installer.spawn() {
                            Ok(_) => std::process::exit(0),
                            Err(error) => {
                                self.update_status = format!("Could not open installer: {error}");
                                self.finish_startup();
                            }
                        }
                    }
                    Err(error) => {
                        self.update_status = format!("{error:#}");
                        self.finish_startup();
                    }
                }
            }
            Some(Err(mpsc::TryRecvError::Disconnected)) => {
                self.update_pending = None;
                self.update_status = "Update check stopped unexpectedly.".into();
                self.finish_startup();
            }
            _ => {}
        }
    }

    fn host(&self) -> Result<()> {
        if self.token.len() < 24 { bail!("Use a token with at least 24 characters"); }
        let bind: std::net::SocketAddr = self.url.trim().parse().context("Enter an IP address and port")?;
        std::fs::create_dir_all(self.root.join(".hive"))?;
        let log = std::fs::OpenOptions::new().create(true).append(true).open(self.root.join(".hive/server.log"))?;
        std::process::Command::new(std::env::current_exe()?)
            .arg("--server").current_dir(&self.root)
            .env("HIVE_BIND", bind.to_string()).env("HIVE_API_TOKEN", &self.token)
            .stdin(std::process::Stdio::null())
            .stderr(log.try_clone()?).stdout(log).spawn()?;
        Ok(())
    }
    fn memory_settings(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        use hive_mind::vault_import::Import;

        ui.heading("Memory");
        ui.label(egui::RichText::new("Notes in this vault are available to your assistants as project context.").color(MUTED));
        ui.add_space(8.0);
        egui::Frame::new().fill(SURFACE).corner_radius(14).inner_margin(16).show(ui, |ui| {
            ui.strong("Import notes");
            ui.label("Import copies Markdown to the workspace server. Vault imports preserve folders and skip attachments, hidden files, and symlinks.");
            ui.label("Up to 500 notes and 4 MiB per import.");
            let mut import = None;
            ui.horizontal_wrapped(|ui| {
                if ui.button("Import Obsidian vault").clicked() {
                    import = rfd::FileDialog::new().pick_folder().map(|path| Import::from_folder(&path));
                }
                if ui.button("Import Markdown files").clicked() {
                    import = rfd::FileDialog::new().add_filter("Markdown", &["md"])
                        .pick_files().map(|paths| Import::from_files(&paths));
                }
            });
            if let Some(import) = import {
                match import.and_then(|notes| Ok(serde_json::to_value(notes)?)) {
                    Ok(body) => self.start(ctx,"memory_import",Method::POST,self.path("memory/import"),Some(body)),
                    Err(error) => self.report(error),
                }
            }
        });
        ui.add_space(17.0);
        ui.strong("Search project memory");
        ui.add(egui::TextEdit::singleline(&mut self.memory_query)
            .hint_text("Search imported notes").desired_width(420.0));
        if ui.add_enabled(!self.memory_query.trim().is_empty() && self.pending.is_none(),egui::Button::new("Search")).clicked() {
            self.start(ctx,"memory",Method::POST,self.path("memory/search"),Some(json!({"query":self.memory_query})));
        }
    }

    fn project_instructions_settings(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, busy: bool) {
        ui.heading("Project instructions");
        if self.project.is_empty() {
            ui.label("Connect a workspace to view its instruction file.");
            return;
        }
        ui.label("Edit hive-mind.md at the project root to set shared rules. Import a Markdown file to add it to that file's sub-agent index.");
        ui.label("Match the filename to an existing agent ID. For example, reviewer.md supplies instructions for the reviewer agent.");
        ui.add_enabled_ui(!busy, |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.button("Refresh hive-mind.md").clicked() {
                    self.start(ctx,"project_instructions",Method::GET,self.path("instructions"),None);
                }
                if ui.button("Import sub-agent Markdown").clicked() {
                    if let Some(path) = rfd::FileDialog::new().add_filter("Markdown", &["md"]).pick_file() {
                        let result = (|| -> Result<(String,String)> {
                            let filename = path.file_name().and_then(|name|name.to_str())
                                .context("Use a UTF-8 Markdown filename")?.to_owned();
                            if std::fs::metadata(&path)?.len() > 128_000 {
                                bail!("Agent instruction file exceeds 128 KB");
                            }
                            Ok((filename,std::fs::read_to_string(path)?))
                        })();
                        match result {
                            Ok((filename,body)) => self.start(ctx,"project_instructions",Method::POST,
                                self.path("instructions"),Some(json!({"filename": filename, "body": body}))),
                            Err(error) => self.report(error),
                        }
                    }
                }
            });
        });
        if !self.project_instruction_notice.is_empty() {
            ui.label(&self.project_instruction_notice);
        }
        if !self.project_instruction_body.is_empty() {
            ui.add(egui::TextEdit::multiline(&mut self.project_instruction_body).code_editor()
                .desired_width(f32::INFINITY).desired_rows(14).interactive(false));
        }
    }

    fn skills_settings(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, busy: bool) {
        ui.heading("Skills");
        ui.label("Reusable Markdown instructions for your assistants. Choose a skill in Chat to apply it.");
        if self.project.is_empty() {
            ui.label("Connect a workspace to browse or edit its skills.");
            return;
        }
        ui.add_enabled_ui(!busy, |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.button("New skill").clicked() {
                    self.skill_id.clear();
                    self.skill_body = "---\nname: my-skill\ndescription: When to use this skill\n---\n\n# Instructions\n".into();
                    self.skill_notice.clear();
                }
                if ui.button("Import Markdown").clicked() {
                    if let Some(file) = rfd::FileDialog::new().add_filter("Markdown", &["md"]).pick_file() {
                        let result = (|| -> Result<String> {
                            if std::fs::metadata(&file)?.len() > 256_000 { bail!("Skill file exceeds 256 KB"); }
                            Ok(std::fs::read_to_string(&file)?)
                        })();
                        match result {
                            Ok(body) => {
                                self.skill_body = body;
                                self.skill_id.clear();
                                self.skill_notice = "Enter a skill ID and save to import this file into the project.".into();
                            }
                            Err(error) => self.report(error),
                        }
                    }
                }
                if ui.button("Refresh library").clicked() {
                    self.start(ctx,"skills",Method::GET,self.path("skills"),None);
                }
            });
            let mut open = None;
            for item in &self.skills {
                let Some(id) = item["id"].as_str() else { continue; };
                let title = item["title"].as_str().unwrap_or(id);
                let label = if item["built_in"].as_bool() == Some(true) {
                    format!("{title} · Starter")
                } else {
                    title.into()
                };
                if ui.selectable_label(self.skill_id == id,label).clicked() { open=Some(id.to_owned()); }
            }
            if let Some(id) = open {
                self.start(ctx,"skill_open",Method::GET,self.path(&format!("skills/{id}")),None);
            }
            ui.separator();
            ui.label("Skill ID");
            ui.text_edit_singleline(&mut self.skill_id);
            ui.label("SKILL.md");
            ui.add(egui::TextEdit::multiline(&mut self.skill_body).code_editor()
                .desired_width(f32::INFINITY).desired_rows(14));
            let id = self.skill_id.trim();
            let valid = !id.is_empty() && id.len() <= 64
                && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_');
            if ui.add_enabled(valid && !self.skill_body.trim().is_empty(),egui::Button::new("Save to project")).clicked() {
                let path=self.path(&format!("skills/{id}"));
                self.start(ctx,"skill_saved",Method::PUT,path,Some(json!({"body":self.skill_body})));
            }
            if !self.skill_notice.is_empty() { ui.label(&self.skill_notice); }
        });
    }

    fn ai_connectors(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, busy: bool) {
        ui.heading("AI Connectors");
        ui.label("Install and sign in as the OS user running Hive-Mind's server. For a remote workspace, do this on the server.");
        ui.label("The official tools manage their own sign-in. Hive-Mind runs them to send prompts and read replies.");

        let connectors = [
            ("Claude Code", "claude", 3, "claude auth login", "claude auth status",
             "https://code.claude.com/docs/en/overview",
             "Use your own Claude account. Check the authentication method before testing if an API key is also configured."),
            ("ChatGPT via Codex", "codex", 2, "codex login", "codex login status",
             "https://developers.openai.com/codex/cli",
             "Sign in with your own ChatGPT account through the Codex CLI."),
            ("Grok Build", "grok", 4, "grok login", "",
             "https://docs.grok.com/build/overview",
             "On a remote host, you can also use grok login --device-auth."),
            ("Gemini API", "gemini", 1, "", "",
             "https://aistudio.google.com/apikey",
             "Create an API key and set GEMINI_API_KEY in the server's environment before starting it. Enter a Gemini model ID in the provider form."),
        ];

        for (name, id, kind, login, status, docs, description) in connectors {
            ui.group(|ui| {
                ui.strong(name);
                ui.label(description);
                ui.hyperlink_to(if login.is_empty() { "Open Google AI Studio" } else { "Official setup guide" }, docs);
                for command in [login, status].into_iter().filter(|command| !command.is_empty()) {
                    ui.horizontal_wrapped(|ui| {
                        ui.monospace(command);
                        if ui.button("Copy command").clicked() {
                            ctx.copy_text(command.to_owned());
                        }
                    });
                }
                if ui.add_enabled(!busy && !self.project.is_empty(), egui::Button::new("Set up in Hive-Mind")).clicked() {
                    self.provider_kind = kind;
                    self.provider_id = id.into();
                    self.provider_role = format!("{name} assistant");
                    self.provider_rules = "Follow project instructions. Be concise.".into();
                    self.provider_executable.clear();
                    self.provider_models.clear();
                    self.provider_model.clear();
                    self.provider_slots = 1;
                    self.provider_assistant = true;
                    self.provider_enable = false;
                    self.provider_endpoint = if kind == 1 {
                        "https://generativelanguage.googleapis.com/v1beta/openai".into()
                    } else {
                        String::new()
                    };
                    self.provider_key = if kind == 1 { "GEMINI_API_KEY".into() } else { String::new() };
                    self.output.clear();
                    self.page = 7;
                    self.start(ctx, "provider_config", Method::GET, self.path("config"), None);
                }
            });
        }
        if self.project.is_empty() {
            ui.label("Connect a Hive-Mind workspace to save and test a provider.");
        }
    }

    fn mcp_controls(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.label("Configured MCP server");
        ui.text_edit_singleline(&mut self.server);
        ui.label("Tool name (leave blank to list tools)");
        ui.text_edit_singleline(&mut self.tool);
        ui.label("Arguments");
        ui.text_edit_multiline(&mut self.args);
        ui.checkbox(&mut self.approved,"Approve MCP operation");
        if ui.add_enabled(!self.server.trim().is_empty(),egui::Button::new("Invoke")).clicked() {
            match serde_json::from_str::<Value>(&self.args) {
                Ok(arguments) => {
                    let tool=(!self.tool.trim().is_empty()).then(||self.tool.trim());
                    let request=json!({"server":self.server.trim(),"tool":tool,"arguments":arguments,"approved":self.approved});
                    self.start(ctx,"mcp",Method::POST,self.path("mcp"),Some(request));
                    self.approved=false;
                    self.mcp_result.clear();
                }
                Err(error)=>self.report(error),
            }
        }
        if !self.mcp_result.is_empty() {
            ui.collapsing("MCP result",|ui| {
                ui.add(egui::Label::new(self.mcp_result.as_str()).wrap().selectable(true));
            });
        }
    }

    fn chat_workspace(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, busy: bool) {
        if self.project.is_empty() {
            ui.vertical_centered(|ui| {
                ui.heading("Connect a workspace to start chatting");
                if ui.button("Connection settings").clicked() { self.page=0; }
            });
            return;
        }
        let selected_before = self.assistant.clone();
        egui::TopBottomPanel::bottom("chat-composer")
            .resizable(false).frame(egui::Frame::new().fill(CANVAS))
            .show_inside(ui, |ui| {
                ui.vertical_centered(|ui| {
                    let width = ui.available_width().min(720.0);
                    egui::Frame::new().fill(SURFACE).stroke(egui::Stroke::new(1.0, EDGE))
                        .corner_radius(18).inner_margin(12).show(ui, |ui| {
                            ui.set_width((width-24.0).max(120.0));
                            let editor = egui::ScrollArea::vertical().id_salt("composer-draft")
                                .max_height(128.0).show(ui, |ui| {
                                    ui.add(egui::TextEdit::multiline(&mut self.input)
                                        .hint_text("Message Hive-Mind")
                                        .desired_width(f32::INFINITY).desired_rows(2).frame(false))
                                }).inner;
                            let keyboard=editor.has_focus() && ctx.input_mut(|i|i.consume_key(egui::Modifiers::COMMAND,egui::Key::Enter));
                            let mut send=false;
                            ui.add_enabled_ui(!busy, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    egui::ComboBox::from_id_salt("chat_assistant").selected_text(&self.assistant)
                                        .show_ui(ui,|ui|{for name in &self.assistants {
                                            ui.selectable_value(&mut self.assistant,name.clone(),name);
                                        }});
                                    let skill_label=if self.skill.is_empty() {"Skills".into()} else {format!("Skill: {}",self.skill)};
                                    let skill_menu=ui.menu_button(skill_label, |ui| {
                                        if ui.selectable_label(self.skill.is_empty(),"No skill").clicked() {
                                            self.skill.clear();
                                            ui.close_menu();
                                        }
                                        for item in &self.skills {
                                            let Some(id)=item["id"].as_str() else { continue; };
                                            let title=item["title"].as_str().unwrap_or(id);
                                            if ui.selectable_label(self.skill==id,title).clicked() {
                                                self.skill=id.into();
                                                ui.close_menu();
                                            }
                                        }
                                        if ui.button("Load / refresh skills").clicked() {
                                            self.start(ctx,"skills",Method::GET,self.path("skills"),None);
                                        }
                                        if ui.button("Manage skills").clicked() {
                                            self.page=9;
                                            self.start(ctx,"skills",Method::GET,self.path("skills"),None);
                                            ui.close_menu();
                                        }
                                    });
                                    if skill_menu.response.clicked() && self.skills.is_empty() && self.pending.is_none() {
                                        self.start(ctx,"skills",Method::GET,self.path("skills"),None);
                                    }
                                    if ui.button("MCP").clicked() { self.chat_mcp=true; }
                                    let can_send=!self.input.trim().is_empty()&&!self.assistant.is_empty();
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        let button = egui::Button::new(egui::RichText::new("↑").size(18.0)
                                            .color(egui::Color32::BLACK))
                                            .fill(if can_send { HONEY } else { EDGE })
                                            .min_size(egui::vec2(34.0, 32.0));
                                        let clicked = ui.add_enabled(can_send, button)
                                            .on_hover_text("Send (Ctrl+Enter)").clicked();
                                        send = can_send && (clicked || keyboard);
                                    });
                                });
                            });
                            if self.assistant!=selected_before {
                                self.thread=Some(uuid::Uuid::new_v4());
                                self.history.clear();
                            }
                            if send && !busy && self.pending.is_none() {
                                let objective=std::mem::take(&mut self.input);
                                self.history.push(("You".into(),objective.clone()));
                                let skill=(!self.skill.trim().is_empty()).then(||self.skill.trim());
                                self.start(ctx,"chat",Method::POST,self.path("chat"),Some(json!({
                                    "assistant":self.assistant,"objective":objective,"thread":self.thread,"skill":skill
                                })));
                            }
                        });
                });
            });

        let width = ui.available_width().min(720.0);
        ui.vertical_centered(|ui| {
            let transcript_height=ui.available_height().max(0.0);
            egui::ScrollArea::vertical().id_salt(("transcript", self.thread, self.assistant.as_str())).stick_to_bottom(true)
                .max_height(transcript_height)
                .show(ui, |ui| {
                    ui.set_width(width);
                    if self.history.is_empty() {
                        ui.add_space(transcript_height * 0.32);
                        ui.label(egui::RichText::new("⬡").color(HONEY).size(32.0));
                        ui.label(egui::RichText::new("Start a conversation").size(25.0).strong());
                        ui.label(egui::RichText::new("Choose an assistant and send a message.").color(MUTED));
                    }
                    for (speaker,message) in &self.history {
                        ui.add_space(6.0);
                        let yours=speaker=="You";
                        let layout=if yours {egui::Layout::right_to_left(egui::Align::Min)}
                            else {egui::Layout::left_to_right(egui::Align::Min)};
                        ui.with_layout(layout, |ui| {
                            egui::Frame::new()
                                .fill(if yours { egui::Color32::from_rgb(54, 43, 27) }
                                      else { egui::Color32::TRANSPARENT })
                                .corner_radius(14).inner_margin(12)
                                .show(ui, |ui| {
                                    ui.vertical(|ui| {
                                        ui.set_max_width((width * if yours { 0.76 } else { 0.98 } - 24.0).max(96.0));
                                        if !yours {
                                            ui.label(egui::RichText::new("Assistant").small().color(HONEY));
                                        }
                                        ui.add(egui::Label::new(message.as_str()).wrap().selectable(true));
                                    });
                                });
                        });
                    }
                });
        });
    }
    fn path(&self,tail:&str)->String{format!("/v1/projects/{}/{}",self.project,tail)}
}
impl eframe::App for App{
    fn update(&mut self,ctx:&egui::Context,_:&mut eframe::Frame){
        #[cfg(windows)]
        {
            if self.startup_update && self.first_frame && self.update_pending.is_none() && self.startup_finish.is_none() {
                self.transfer_update(ctx, None);
            }
            self.poll_update(ctx);
            if self.startup_update {
                let ready = self.startup_finish.is_some_and(|finish| std::time::Instant::now() >= finish);
                if ready {
                    self.startup_update = false;
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(1100.0, 760.0)));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Resizable(true));
                } else {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.vertical_centered(|ui| {
                            ui.add_space(35.0);
                            ui.heading(egui::RichText::new("Hive-Mind").size(30.0).color(HONEY));
                            ui.add_space(16.0);
                            let status = if self.startup_finish.is_some() { "Starting workspace…" } else { &self.update_status };
                            ui.label(status);
                            ui.add_space(8.0);
                            let stage = if self.startup_finish.is_some() { 1.0 }
                                else if self.update_status.starts_with("Downloading") { 0.66 }
                                else { 0.33 };
                            ui.add(egui::ProgressBar::new(stage).desired_width(300.0).animate(true));
                            ui.add_space(12.0);
                            if ui.button("Skip update").clicked() {
                                self.update_pending = None;
                                self.finish_startup();
                            }
                        });
                    });
                    ctx.request_repaint_after(std::time::Duration::from_millis(50));
                    return;
                }
            }
        }
        if self.first_frame{
            self.first_frame=false;
            if self.client_only && std::env::var("HIVE_API_URL").is_ok()&&!self.token.is_empty(){self.connect(ctx);}
        }
        self.poll(ctx);let busy=self.pending.is_some();
        if self.live&&!busy&&!self.run.is_empty()&&self.last_poll.elapsed()>=std::time::Duration::from_secs(2){
            self.last_poll=std::time::Instant::now();
            if uuid::Uuid::parse_str(&self.run).is_ok(){self.start(ctx,"status",Method::GET,self.path(&format!("runs/{}",self.run)),None);}
        }
        if self.live{ctx.request_repaint_after(std::time::Duration::from_millis(500));}
        if busy{ctx.request_repaint_after(std::time::Duration::from_millis(200));}
        if self.show_modes {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(72.0);
                    ui.heading(egui::RichText::new("Hive-Mind").size(36.0));
                    ui.label("Choose how to start your workspace");
                    ui.add_space(24.0);
                    for (title, subtitle, mode) in [
                        ("Local workspace", "Chat and run agents on this device", 0),
                        ("Connect to a server", "Open a workspace hosted elsewhere", 1),
                        ("Host a server", "Start the API for other clients", 2),
                    ] {
                        if ui.add_sized([340.0, 48.0], egui::Button::new(title)).clicked() {
                            self.show_modes = false;
                            self.client_only = mode == 1;
                            self.host_selected = mode == 2;
                            if mode == 2 { self.url = "127.0.0.1:8787".into(); }
                            if mode == 0 { self.local(ctx); }
                        }
                        ui.label(subtitle);
                        ui.add_space(12.0);
                    }
                });
            });
            return;
        }
        let in_settings = !matches!(self.page, 1 | 2);
        egui::TopBottomPanel::top("header").frame(egui::Frame::new()
            .fill(CANVAS).inner_margin(egui::Margin::symmetric(20, 10)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(page_title(self.page)).strong().size(15.0));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if !self.project.is_empty() {
                            ui.label(egui::RichText::new(self.project.as_str()).color(MUTED).small());
                        }
                        if busy { ui.spinner(); }
                    });
                });
            });
        egui::SidePanel::left("nav").exact_width(216.0)
            .frame(egui::Frame::new().fill(SIDEBAR).inner_margin(14))
            .show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.label(egui::RichText::new("Hive-Mind").strong().color(HONEY).size(18.0));
            ui.add_space(10.0);
            if in_settings {
                ui.add_enabled_ui(!busy, |ui| {
                    if nav_item(ui, "‹  Back to workspace", false).clicked() {
                        self.page = 1;
                        self.output.clear();
                    }
                    ui.add_space(14.0);
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        for (group, pages) in [
                            ("Workspace", &[0, 6, 10, 4][..]),
                            ("AI setup", &[8, 7, 3, 9, 5][..]),
                        ] {
                            ui.label(egui::RichText::new(group).color(MUTED).small());
                            for &page in pages {
                                if nav_item(ui, page_title(page), self.page == page).clicked() && self.page != page {
                                    self.page = page;
                                    self.output.clear();
                                    if !self.project.is_empty() {
                                        match page {
                                            9 => self.start(ctx,"skills",Method::GET,self.path("skills"),None),
                                            10 => self.start(ctx,"project_instructions",Method::GET,self.path("instructions"),None),
                                            _ => {}
                                        }
                                    }
                                }
                            }
                            ui.add_space(12.0);
                        }
                    });
                });
                return;
            }
            ui.add_enabled_ui(!busy, |ui| {
                if ui.add_enabled(!self.project.is_empty(), egui::Button::new(
                    egui::RichText::new("+  New chat").color(HONEY).strong())
                    .fill(SURFACE).min_size(egui::vec2(ui.available_width(), 36.0))).clicked()
                {
                    self.thread = Some(uuid::Uuid::new_v4());
                    self.history.clear();
                    self.input.clear();
                    self.page = 1;
                }
                ui.add_space(10.0);
                for page in [1, 2] {
                    if nav_item(ui, page_title(page), self.page == page).clicked() {
                        self.page = page;
                        self.output.clear();
                    }
                }
            });
            ui.add_space(14.0);
            ui.label(egui::RichText::new("Project").color(MUTED).small());
            let old=self.project.clone();
            ui.add_enabled_ui(!busy,|ui|{egui::ComboBox::from_id_salt("project").selected_text(&self.project).show_ui(ui,|ui|{for p in &self.projects{ui.selectable_value(&mut self.project,p.clone(),p);}});});
            if old!=self.project&&!busy{self.assistants.clear();self.assistant.clear();self.run.clear();self.live=false;self.task_view=None;self.run_list.clear();self.history.clear();self.chats.clear();self.mcp_result.clear();self.chat_mcp=false;self.thread=Some(uuid::Uuid::new_v4());self.objective_assistant.clear();self.objective_draft.clear();self.skill.clear();self.skills.clear();self.skill_id.clear();self.skill_body.clear();self.skill_notice.clear();self.project_instruction_body.clear();self.project_instruction_notice.clear();self.memory_query.clear();self.output.clear();self.config.clear();self.draft=None;self.start(ctx,"assistants",Method::GET,self.path("assistants"),None);}
            ui.add_enabled_ui(!busy && !self.project.is_empty(), |ui| {
                ui.add_space(14.0);
                ui.label(egui::RichText::new("Recent chats").color(MUTED).small());
                egui::ScrollArea::vertical().max_height((ui.available_height()-52.0).max(40.0))
                    .show(ui, |ui| {
                        let mut open=None;
                        for chat in &self.chats {
                            let name=chat["assistant"].as_str().unwrap_or_default();
                            let thread=chat["thread"].as_str().and_then(|id|uuid::Uuid::parse_str(id).ok());
                            let selected=self.page==1 && self.assistant==name && self.thread==thread;
                            let title=chat["title"].as_str().unwrap_or("Conversation");
                            if nav_item(ui, &hive_mind::memory::truncate(title, 24), selected).on_hover_text(title).clicked() {
                                open=Some(match thread {Some(id)=>format!("{name}.{id}"),None=>name.into()});
                            }
                        }
                        if let Some(key)=open {
                            self.page=1;
                            self.start(ctx,"chat_history",Method::GET,self.path(&format!("chats/{key}")),None);
                        }
                    });
            });
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                if ui.add_enabled_ui(!busy, |ui| nav_item(ui, "Settings", false)).inner.clicked() && !in_settings {
                    self.page = if self.project.is_empty() { 0 } else { 6 };
                    self.output.clear();
                }
            });
        });
        egui::CentralPanel::default().frame(egui::Frame::new()
            .fill(CANVAS).inner_margin(egui::Margin::symmetric(26, 18))).show(ctx,|ui|{
            if self.page==1 { self.chat_workspace(ui,ctx,busy); return; }
            egui::ScrollArea::vertical().show(ui,|ui|{
                if self.page == 10 {
                    self.project_instructions_settings(ui, ctx, self.pending.is_some());
                    return;
                }
                if self.page == 9 {
                    self.skills_settings(ui, ctx, self.pending.is_some());
                    return;
                }
                if self.page == 8 {
                    self.ai_connectors(ui, ctx, busy);
                    return;
                }
                #[cfg(windows)]
                if self.page == 6 {
                    ui.group(|ui| {
                        ui.heading("App updates");
                        if ui.add_enabled(self.update_pending.is_none(), egui::Button::new("Check for updates")).clicked() {
                            self.available_update = None;
                            self.transfer_update(ctx, None);
                        }
                        if self.available_update.is_some() && ui.add_enabled(!busy && !self.live, egui::Button::new("Download and open installer")).clicked() {
                            let update = self.available_update.take();
                            self.transfer_update(ctx, update);
                        }
                        ui.label(&self.update_status);
                    });
                }
                if self.page==0 && self.host_selected {
                    ui.heading("Host a server");
                    ui.label("Bind address (defaults to loopback)");
                    ui.text_edit_singleline(&mut self.url);
                    ui.label("Access token (at least 24 characters)");
                    ui.add(egui::TextEdit::singleline(&mut self.token).password(true));
                    if ui.button("Generate token").clicked() { self.token=uuid::Uuid::new_v4().simple().to_string(); }
                    if ui.button("Copy token").clicked() { ctx.copy_text(self.token.clone()); }
                    if ui.button("Start server").clicked() {
                        match self.host() {
                            Ok(()) => self.host_status="Server process started. See .hive/server.log for status.".into(),
                            Err(error) => self.report(error),
                        }
                    }
                    ui.label(&self.host_status);
                }else if self.page==0{
                    ui.heading("Connect to Hive-Mind");
                    ui.add_enabled_ui(!busy,|ui|{
                        if !self.client_only{
                            if ui.button("Start or reconnect local server").clicked(){self.local(ctx);}
                            if ui.button("Start new local session").clicked(){self.spawn_local(ctx);}
                        }else{ui.label("Client-only mode: connect to an existing server.");}
                        ui.separator();ui.label("Server URL");ui.text_edit_singleline(&mut self.url);
                        ui.label("Access token");ui.add(egui::TextEdit::singleline(&mut self.token).password(true));
                        if ui.button("Connect").clicked(){self.connect(ctx);}
                    });
                    ui.label("Remote servers require HTTPS. Local loopback supports HTTP.");
                    if ui.button("Copy connection details").clicked(){ui.ctx().copy_text(format!("Server: {}\nToken: {}",self.url,self.token));}
                    ui.label("Keep connection details private. A local server started here shuts down after the window closes and active work finishes.");
                    if !self.projects.is_empty(){ui.label(format!("Connected: {}",self.projects.join(", ")));}
                }else if self.project.is_empty(){ui.label("Connect to a server and choose a project.");}
                else{
                    ui.add_enabled_ui(!busy,|ui|{
                        match self.page{
                            2=>{
                                ui.heading("Objectives");
                                if !self.assistants.contains(&self.objective_assistant) {
                                    self.objective_assistant=self.assistants.first().cloned().unwrap_or_default();
                                }
                                egui::ComboBox::from_id_salt("objective_assistant").selected_text(&self.objective_assistant)
                                    .show_ui(ui,|ui|{for name in &self.assistants {
                                        ui.selectable_value(&mut self.objective_assistant,name.clone(),name);
                                    }});
                                ui.add(egui::TextEdit::multiline(&mut self.objective_draft).hint_text("Describe an objective").desired_rows(4));
                                if ui.add_enabled(!self.objective_draft.trim().is_empty() && !self.objective_assistant.is_empty(),egui::Button::new("Create plan")).clicked() {
                                    self.start(ctx,"runs",Method::POST,self.path("runs"),Some(json!({"assistant":self.objective_assistant,"objective":self.objective_draft})));
                                }
                                {
                                    if ui.button("Plan and run automatically").clicked(){self.start(ctx,"auto_run",Method::POST,self.path("runs"),Some(json!({"assistant":self.objective_assistant,"objective":self.objective_draft,"execute":true})));}
                                    ui.checkbox(&mut self.live,"Live progress");
                                    if self.live { ui.label("Watching run progress…"); }
                                    if let Some(view)=&self.task_view{
                                        if let Some(tasks)=view["tasks"].as_array(){
                                            let done=tasks.iter().filter(|t|t["status"]=="complete").count();
                                            ui.add(egui::ProgressBar::new(done as f32 / tasks.len().max(1) as f32).text(format!("{done}/{} completed",tasks.len())));
                                            for task in tasks{ui.group(|ui|{ui.strong(task["id"].as_str().unwrap_or("Task"));ui.label(task["objective"].as_str().unwrap_or(""));ui.label(format!("Agent: {} · {}",task["agent"].as_str().unwrap_or(""),task["status"].as_str().unwrap_or("")));if let Some(path)=task["workspace"].as_str(){ui.label(format!("Worktree: {path}"));}if let Some(output)=task["output"].as_str(){ui.collapsing("Agent output",|ui|{ui.label(output);});}});}
                                        }
                                    }
                                    ui.label("Run ID");ui.text_edit_singleline(&mut self.run);
                                    if ui.button("List runs").clicked(){self.start(ctx,"runs",Method::GET,self.path("runs"),None);}
                                    let mut selected=None;
                                    for item in &self.run_list{
                                        if let Some(id)=item["id"].as_str(){
                                            let objective=item["objective"].as_str().unwrap_or("Untitled objective");
                                            if ui.selectable_label(self.run==id, hive_mind::memory::truncate(objective,100)).clicked(){selected=Some(id.to_owned());}
                                        }
                                    }
                                    if let Some(id)=selected{self.run=id;self.live=true;self.start(ctx,"status",Method::GET,self.path(&format!("runs/{}",self.run)),None);}
                                    if ui.button("Refresh status").clicked(){if uuid::Uuid::parse_str(&self.run).is_ok(){self.start(ctx,"status",Method::GET,self.path(&format!("runs/{}",self.run)),None);}else{self.report("Invalid run ID");}}
                                    if ui.button("Retry failed tasks").clicked(){if uuid::Uuid::parse_str(&self.run).is_ok(){self.start(ctx,"execute",Method::POST,self.path(&format!("runs/{}/execute?retry_failed=true",self.run)),None);}else{self.report("Invalid run ID");}}
                                    if ui.button("Approve and execute / resume").clicked(){if uuid::Uuid::parse_str(&self.run).is_ok(){self.start(ctx,"execute",Method::POST,self.path(&format!("runs/{}/execute",self.run)),None);}else{self.report("Invalid run ID");}}
                                }
                            }
                            3=>{
                                ui.heading("Assistants and teams");if ui.button("Refresh").clicked(){self.start(ctx,"assistants",Method::GET,self.path("assistants"),None);}
                                if ui.button("Load project configuration").clicked(){self.start(ctx,"provider_config",Method::GET,self.path("config"),None);}
                                if let Some(raw)=&self.draft {
                                    ui.label("Assistant ID");ui.text_edit_singleline(&mut self.team_id);
                                    ui.label("Coordinator agent ID");ui.text_edit_singleline(&mut self.team_coordinator);
                                    ui.label("Team member IDs, comma-separated");ui.text_edit_singleline(&mut self.team_members);
                                    if let Some(agents)=raw["agents"].as_object(){ui.label(format!("Available agents: {}",agents.keys().cloned().collect::<Vec<_>>().join(", ")));}
                                    if ui.button("Save team").clicked(){
                                        let mut config=raw.clone();
                                        let mut members=self.team_members.split(',').map(str::trim).filter(|s|!s.is_empty()).map(str::to_owned).collect::<Vec<_>>();
                                        members.sort();members.dedup();
                                        let id=self.team_id.trim().to_owned();
                                        if id.is_empty()||id.len()>64||!id.chars().all(|c|c.is_ascii_alphanumeric()||c=='_'||c=='-')||members.is_empty()||config["agents"].get(self.team_coordinator.as_str()).is_none()||members.iter().any(|m|config["agents"].get(m.as_str()).is_none()){
                                            self.report("Invalid assistant ID, coordinator or member list");
                                        }else{
                                            config["assistants"][id.as_str()]=json!({"rules":"Coordinate the team and follow project rules.","coordinator":self.team_coordinator,"members":members});
                                            self.draft=Some(config.clone());self.config=serde_json::to_string_pretty(&config).unwrap_or_default();self.start(ctx,"provider_saved",Method::PUT,self.path("config"),Some(config));
                                        }
                                    }
                                }
                            }
                            4=>self.memory_settings(ui,ctx),
                            5=>{
                                ui.heading("Tools & MCP");
                                if ui.button("Discover tools").clicked() {
                                    self.start(ctx,"tools",Method::GET,self.path("tools"),None);
                                }
                                self.mcp_controls(ui,ctx);
                            }
                            6=>{ui.heading("Project configuration");
                                if let Some(draft)=&mut self.draft{
                                    ui.group(|ui|{
                                        ui.heading("Comfort & autonomy");
                                        let mut mode=draft["autonomy"]["mode"].as_str().unwrap_or("cautious").to_owned();
                                        for m in ["cautious","balanced","unattended"]{ui.radio_value(&mut mode,m.to_string(),m);}
                                        draft["autonomy"]["mode"]=json!(mode);
                                        for (key,label) in [("allow_command_agents","Allow command agents"),("allow_external_api","Allow compatible APIs"),("allow_mcp_servers","Allow MCP servers"),("allow_mcp_calls","Allow MCP calls")]{
                                            let mut enabled=draft["autonomy"][key].as_bool().unwrap_or(false);ui.checkbox(&mut enabled,label);draft["autonomy"][key]=json!(enabled);
                                        }
                                        for (key,label) in [("dynamic_delegation","Allow bounded dynamic delegation"),("git_worktrees","Isolate command agents in Git worktrees")]{let mut enabled=draft[key].as_bool().unwrap_or(false);ui.checkbox(&mut enabled,label);draft[key]=json!(enabled);}
                                        if ui.button("Apply controls to editor").clicked(){self.config=serde_json::to_string_pretty(draft).unwrap_or_default();}
                                    });
                                }
                                if ui.button("Load").clicked(){self.start(ctx,"config",Method::GET,self.path("config"),None);}ui.add(egui::TextEdit::multiline(&mut self.config).code_editor().desired_width(f32::INFINITY).desired_rows(18));if ui.button("Save").clicked(){match serde_json::from_str::<Value>(&self.config){Ok(v)=>self.start(ctx,"saved",Method::PUT,self.path("config"),Some(v)),Err(e)=>self.report(e)}}}
                            7=>{
                                ui.heading("Configure an AI provider");
                                ui.label("Models run on the Hive-Mind server, not necessarily on this desktop.");
                                if ui.button("Load project settings").clicked(){self.start(ctx,"provider_config",Method::GET,self.path("config"),None);}
                                if self.draft.is_none(){ui.label("Load project settings (server administrator required).");}
                                else {
                                    ui.label("Agent ID (existing ID updates that agent)");ui.text_edit_singleline(&mut self.provider_id);
                                    egui::ComboBox::from_id_salt("provider_kind").selected_text(["Ollama","OpenAI-compatible / Bionic","Codex CLI","Claude Code CLI","Grok Build CLI"][self.provider_kind]).show_ui(ui,|ui|{
                                        for(i,name)in ["Ollama","OpenAI-compatible / Bionic","Codex CLI","Claude Code CLI","Grok Build CLI"].iter().enumerate(){let old=self.provider_kind;if ui.selectable_value(&mut self.provider_kind,i,*name).clicked()&&old!=i{self.provider_endpoint=if i==0{"http://127.0.0.1:11434".into()}else if i==1{"https://api.openai.com/v1".into()}else{String::new()};self.provider_model=if i==0{"qwen2.5:7b".into()}else{String::new()};self.provider_executable=String::new();self.provider_models.clear();}}
                                    });
                                    if self.provider_kind<=1 {
                                        ui.label("Endpoint");ui.text_edit_singleline(&mut self.provider_endpoint);
                                        ui.label("Model ID");ui.text_edit_singleline(&mut self.provider_model);
                                        if !self.provider_models.is_empty(){egui::ComboBox::from_id_salt("available_models").selected_text(&self.provider_model).show_ui(ui,|ui|{for model in &self.provider_models{ui.selectable_value(&mut self.provider_model,model.clone(),model);}});}
                                        if self.provider_kind==1{ui.label("API key environment variable (not the key itself; restart server after setting it)");ui.text_edit_singleline(&mut self.provider_key);}
                                    }else{
                                        ui.label("Optional executable path override");
                                        let found=["codex","claude","grok"][self.provider_kind-2];
                                        ui.add(egui::TextEdit::singleline(&mut self.provider_executable).desired_width(420.0)
                                            .hint_text(format!("Leave blank to find {found} on the server")));
                                        ui.label("Install and authenticate the official client on the server first. Use only a subscription or API access authorized for this integration. Command agents can use their native tools.");
                                    }
                                    ui.label("Role");ui.text_edit_singleline(&mut self.provider_role);
                                    ui.label("Rules");ui.text_edit_multiline(&mut self.provider_rules);
                                    ui.add(egui::Slider::new(&mut self.provider_slots,1..=8).text("Concurrency"));
                                    ui.checkbox(&mut self.provider_assistant,"Create a standalone assistant for this agent");
                                    if self.provider_kind>0{ui.checkbox(&mut self.provider_enable,if self.provider_kind==1{"Authorize compatible API usage (may incur fees)"}else{"Authorize command agents (native tools may execute commands)"});}
                                    if ui.add_enabled(self.provider_kind > 1 || !self.provider_model.trim().is_empty(), egui::Button::new("Save provider")).clicked(){
                                        let id=self.provider_id.trim().to_string();
                                        if id.is_empty()||id.len()>64||!id.chars().all(|c|c.is_ascii_alphanumeric()||c=='_'||c=='-'){self.report("Invalid agent ID");}
                                        else{
                                            let mut raw=self.draft.clone().unwrap();
                                            let provider=match self.provider_kind{
                                                0=>json!({"kind":"ollama","endpoint":self.provider_endpoint,"model":self.provider_model}),
                                                1=>json!({"kind":"open_ai_compatible","endpoint":self.provider_endpoint,"model":self.provider_model,"api_key_env":if self.provider_key.is_empty(){None}else{Some(self.provider_key.clone())}}),
                                                kind=>{let (default,args)=match kind{2=>("codex",vec!["exec","--skip-git-repo-check","-"]),3=>("claude",vec!["-p"]),_=>("grok",vec!["-p","{prompt}","--tools","read_file,grep,list_dir,web_search,web_fetch"])};json!({"kind":"command","program":if self.provider_executable.is_empty(){default}else{self.provider_executable.as_str()},"args":args})}
                                            };
                                            raw["agents"][id.as_str()]=json!({"role":self.provider_role,"rules":self.provider_rules,"provider":provider,"concurrency":self.provider_slots});
                                            if self.provider_assistant{raw["assistants"][id.as_str()]=json!({"rules":"Follow the user's request.","coordinator":id,"members":[id]});}
                                            if self.provider_kind==1&&self.provider_enable{raw["autonomy"]["allow_external_api"]=json!(true);}
                                            if self.provider_kind>=2&&self.provider_enable{raw["autonomy"]["allow_command_agents"]=json!(true);}
                                            self.draft=Some(raw.clone());self.config=serde_json::to_string_pretty(&raw).unwrap_or_default();
                                            self.start(ctx,"provider_saved",Method::PUT,self.path("config"),Some(raw));
                                        }
                                    }
                                    ui.separator();ui.label("Tests use the saved agent ID. Listing does not generate tokens; a connection test sends a real prompt and may consume usage.");
                                    if self.provider_kind<=1 && ui.button("List available models").clicked(){self.start(ctx,"provider_models",Method::POST,self.path("providers/models"),Some(json!({"agent":self.provider_id})));}
                                    if ui.button("Test AI connection").clicked(){self.output.clear();self.start(ctx,"provider_test",Method::POST,self.path("providers/test"),Some(json!({"agent":self.provider_id})));}
                                }
                            }
                            _=>{}
                        }
                    });
                    if !matches!(self.page, 1 | 2) && !self.output.is_empty() {
                        ui.separator();
                        ui.add(egui::TextEdit::multiline(&mut self.output)
                            .desired_width(f32::INFINITY).interactive(false));
                    }
                }
            });
        });
        if self.page==1 && self.chat_mcp {
            let mut open=self.chat_mcp;
            egui::Window::new("MCP tools").open(&mut open).default_width(360.0).show(ctx,|ui| {
                ui.add_enabled_ui(!busy,|ui|self.mcp_controls(ui,ctx));
            });
            self.chat_mcp=open;
        }
        if let Some(e)=self.error.clone(){
            egui::Window::new("Hive-Mind error").collapsible(false).resizable(false)
                .anchor(egui::Align2::CENTER_CENTER,egui::Vec2::ZERO).show(ctx,|ui|{
                    ui.set_width(520.0);
                    egui::ScrollArea::vertical().max_height(360.0).show(ui,|ui|{
                        ui.add(egui::Label::new(e.as_str()).wrap().selectable(true));
                    });
                    ui.horizontal(|ui|{
                        if ui.button("Copy").clicked(){ctx.copy_text(e.clone());}
                        if ui.button("Dismiss").clicked(){self.error=None;}
                    });
                });
        }
    }
}
fn startup_update_enabled() -> bool {
    cfg!(windows)
        && option_env!("HIVE_BUILD_NUMBER").is_some()
        && std::env::args().any(|arg| arg == "--installed")
        && !std::env::args().any(|arg| arg == "--updated")
}

fn honeycomb_icon() -> egui::IconData {
    const SIZE: u32 = 64;
    let mut rgba=Vec::with_capacity((SIZE*SIZE*4) as usize);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let honey=[(32.0,18.0),(19.0,41.0),(45.0,41.0)].iter().any(|&(cx,cy)| {
                let dx=(x as f32-cx).abs();
                let dy=(y as f32-cy).abs();
                let inside=|r:f32| dx<=r*0.866 && dy<=r && dy+dx*0.577<=r;
                inside(13.0)&&!inside(8.5)
            });
            let pixel=if honey {[248,185,64,255]} else {[24,22,20,255]};
            rgba.extend_from_slice(&pixel);
        }
    }
    egui::IconData {rgba,width:SIZE,height:SIZE}
}

fn main(){
    if std::env::args().any(|arg|arg=="--server") {
        if let Err(error) = server::main() {
            let root = std::env::current_dir().unwrap_or_else(|_| ".".into());
            let report = errors::record(&root, Code::Startup, &format!("{error:#}"));
            eprintln!("{report}");
            std::process::exit(1);
        }
        return;
    }
    if std::env::args().any(|arg|arg=="--installed") {
        if let Some(base) = std::env::var_os("LOCALAPPDATA") {
            let data = PathBuf::from(base).join("Hive-Mind").join("Workspace");
            if let Err(error) = std::fs::create_dir_all(&data).and_then(|_| std::env::set_current_dir(&data)) {
                errors::popup(&format!("Cannot open Hive-Mind workspace: {error}"));
                std::process::exit(1);
            }
        }
    }
    let client_only=std::env::args().any(|arg|arg=="--client");
    let compact = startup_update_enabled();
    let opts=eframe::NativeOptions{
        viewport:egui::ViewportBuilder::default()
            .with_inner_size(if compact {[460.,250.]} else {[1100.,760.]})
            .with_resizable(!compact)
            .with_icon(honeycomb_icon()),
        ..Default::default()
    };
    if let Err(e)=eframe::run_native("Hive-Mind",opts,Box::new(move|cc|{let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = CANVAS;
        visuals.window_fill = SIDEBAR;
        visuals.extreme_bg_color = CANVAS;
        visuals.widgets.inactive.bg_fill = SURFACE;
        visuals.widgets.inactive.weak_bg_fill = SURFACE;
        visuals.widgets.hovered.bg_fill = EDGE;
        visuals.widgets.hovered.weak_bg_fill = EDGE;
        visuals.widgets.inactive.bg_stroke = egui::Stroke::NONE;
        visuals.selection.bg_fill = egui::Color32::from_rgb(104, 72, 25);
        for widget in [&mut visuals.widgets.inactive, &mut visuals.widgets.hovered, &mut visuals.widgets.active] {
            widget.corner_radius = egui::CornerRadius::same(10);
        }
        cc.egui_ctx.set_visuals(visuals);
        cc.egui_ctx.style_mut(|style| {
            style.spacing.item_spacing = egui::vec2(8.0, 9.0);
            style.spacing.button_padding = egui::vec2(10.0, 5.0);
            style.spacing.interact_size.y = 30.0;
        });Ok(Box::new(App::new(client_only)))})){let report=errors::record(std::path::Path::new("."),Code::Startup,&e.to_string());errors::popup(&report);std::process::exit(1);}
}

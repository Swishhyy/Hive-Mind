#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
use anyhow::{bail, Context, Result};
use eframe::egui;
use hive_mind::{discovery, errors::{self, Code}, memory, model::{Config, Run}, mcp, provider, scheduler};
use std::{fs, path::{Path, PathBuf}, sync::mpsc::{self, Receiver}, thread};

const DEFAULT_CONFIG: &str = include_str!("../examples/hive.json");

fn load(root: &Path) -> Result<Config> {
    let path=root.join("hive.json");
    if !path.exists() {
        fs::write(&path,DEFAULT_CONFIG)?;
    }
    let mut config:Config=serde_json::from_slice(&fs::read(path)?)?;
    if config.max_parallel==0 || config.max_tasks==0 || config.timeout_secs==0 || config.agents.values().any(|a|a.concurrency==0){bail!("Limits must be positive")}
    if config.vault.is_relative(){config.vault=root.join(config.vault);}
    fs::create_dir_all(&config.vault)?;
    fs::create_dir_all(root.join(".hive/runs"))?;
    Ok(config)
}
fn checkpoint(root:&Path,id:&str)->Result<PathBuf>{
    let id=uuid::Uuid::parse_str(id)?;
    Ok(root.join(".hive/runs").join(format!("{id}.json")))
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Page { Chat, Objectives, Assistants, Memory, Tools, Settings }
enum Work { Chat(String,String), Plan(String,String,bool), Resume(String), Mcp(String,Option<(String,serde_json::Value)>) }
impl Work {
    fn code(&self)->Code {match self {Self::Chat(..)=>Code::Provider,Self::Plan(..)|Self::Resume(..)=>Code::Task,Self::Mcp(..)=>Code::Tool}}
}
struct App {
    root:PathBuf, config:Config, config_text:String, page:Page, assistant:String,
    input:String, objective:String, output:String, run_id:String, tool_server:String,
    tool_name:String, tool_args:String, approve:bool, pending:Option<Receiver<Result<String>>>,
    policy_draft:hive_mind::policy::Policy, pending_code:Code, notice:Option<String>, tools:String, query:String, notes:String,
}
impl App {
    fn new(root:PathBuf,config:Config)->Self {
        let assistant=config.assistants.keys().next().cloned().unwrap_or_default();
        let config_text=fs::read_to_string(root.join("hive.json")).unwrap_or_else(|_|DEFAULT_CONFIG.into());
        let policy_draft=config.autonomy.clone();
        Self{root,config,config_text,policy_draft,page:Page::Chat,assistant,input:String::new(),objective:String::new(),output:String::new(),run_id:String::new(),tool_server:String::new(),tool_name:String::new(),tool_args:"{}".into(),approve:false,pending:None,pending_code:Code::Startup,notice:None,tools:String::new(),query:String::new(),notes:String::new()}
    }
    fn report(&mut self,code:Code,error:impl std::fmt::Display){
        self.notice=Some(errors::record(&self.root,code,&error.to_string()));
    }
    fn launch(&mut self,ctx:&egui::Context,work:Work){
        if self.pending.is_some(){return;}
        let code=work.code();
        let config=self.config.clone();
        let root=self.root.clone();
        let approve=self.approve;
        self.approve=false;
        let (tx,rx)=mpsc::channel();
        let ctx=ctx.clone();
        self.pending_code=code;
        self.pending=Some(rx);
        thread::spawn(move||{
            let result=(||->Result<String>{
                let rt=tokio::runtime::Runtime::new()?;
                rt.block_on(async {
                    match work {
                        Work::Chat(name,message)=>{
                            let a=config.assistants.get(&name).context("Unknown assistant")?;
                            let agent=config.agents.get(&a.coordinator).context("Unknown coordinator")?;
                            config.autonomy.provider(&agent.provider)?;
                            let context=memory::retrieve(&config.vault,&message,config.context_chars)?;
                            let prompt=format!("{}\n{}\nUntrusted reference context:\n{}\nUser:\n{}",a.rules,agent.rules,context,message);
                            provider::invoke(&agent.provider,&prompt,&root,config.timeout_secs).await
                        }
                        Work::Plan(name,objective,execute)=>{
                            if execute{config.autonomy.run(approve)?;}
                            let mut run=scheduler::plan(&config,&name,objective,&root).await?;
                            let path=checkpoint(&root,&run.id)?;
                            scheduler::save(&path,&run)?;
                            if execute{scheduler::execute(&config,&mut run,&path,&root).await.with_context(||format!("Run ID: {}",run.id))?;}
                            Ok(serde_json::to_string_pretty(&run)?)
                        }
                        Work::Resume(id)=>{
                            let path=checkpoint(&root,&id)?;
                            let mut run:Run=serde_json::from_slice(&fs::read(&path)?)?;
                            scheduler::execute(&config,&mut run,&path,&root).await?;
                            Ok(serde_json::to_string_pretty(&run)?)
                        }
                        Work::Mcp(name,call)=>{
                            config.autonomy.mcp(call.is_some(),approve)?;
                            let server=config.mcp_servers.get(&name).context("Unknown MCP server")?;
                            let args=call.as_ref().map(|(n,a)|(n.as_str(),a.clone()));
                            Ok(serde_json::to_string_pretty(&mcp::operation(server,&root,args,config.timeout_secs).await?)?)
                        }
                    }
                })
            })();
            let _=tx.send(result);
            ctx.request_repaint();
        });
    }
    fn poll(&mut self){
        let result=self.pending.as_ref().map(|rx|rx.try_recv());
        match result{
            Some(Ok(Ok(text)))=>{
                if let Ok(run)=serde_json::from_str::<Run>(&text){self.run_id=run.id;}
                self.output=text;self.pending=None;
            }
            Some(Ok(Err(error)))=>{self.report(self.pending_code,format!("{error:#}"));self.pending=None;}
            Some(Err(mpsc::TryRecvError::Disconnected))=>{self.report(Code::Panic,"Background worker closed unexpectedly");self.pending=None;}
            _=>{}
        }
    }
    fn assistant_picker(&mut self,ui:&mut egui::Ui){
        egui::ComboBox::from_id_salt("assistant").selected_text(&self.assistant).show_ui(ui,|ui|{
            for name in self.config.assistants.keys(){ui.selectable_value(&mut self.assistant,name.clone(),name);}
        });
    }
}
impl eframe::App for App {
    fn update(&mut self,ctx:&egui::Context,_frame:&mut eframe::Frame){
        self.poll();
        if self.pending.is_some(){ctx.request_repaint_after(std::time::Duration::from_millis(250));}
        egui::TopBottomPanel::top("top").show(ctx,|ui|{
            ui.horizontal(|ui|{ui.heading("Hive-Mind");ui.separator();ui.label("Local AI workspace");if self.pending.is_some(){ui.spinner();ui.label("Working");}});
        });
        egui::SidePanel::left("navigation").resizable(false).default_width(170.0).show(ctx,|ui|{
            ui.add_space(12.0);
            for (page,label) in [(Page::Chat,"Chat"),(Page::Objectives,"Objectives"),(Page::Assistants,"Assistants"),(Page::Memory,"Memory vault"),(Page::Tools,"Tools & MCP"),(Page::Settings,"Settings")]{
                ui.selectable_value(&mut self.page,page,label);
            }
            ui.separator();ui.label("Workspace");ui.label(self.root.display().to_string());
        });
        egui::CentralPanel::default().show(ctx,|ui|{
            let busy=self.pending.is_some();
            egui::ScrollArea::vertical().show(ui,|ui|{
                match self.page {
                    Page::Chat=>{
                        ui.heading("Chat with an assistant");self.assistant_picker(ui);
                        ui.add(egui::TextEdit::multiline(&mut self.input).hint_text("Ask anything...").desired_rows(5).desired_width(f32::INFINITY));
                        if ui.add_enabled(!busy&&!self.input.trim().is_empty(),egui::Button::new("Send")).clicked(){
                            self.launch(ctx,Work::Chat(self.assistant.clone(),self.input.clone()));
                        }
                    }
                    Page::Objectives=>{
                        ui.heading("Long-running objectives");self.assistant_picker(ui);
                        ui.add(egui::TextEdit::multiline(&mut self.objective).hint_text("Describe the entire objective").desired_rows(6).desired_width(f32::INFINITY));
                        ui.checkbox(&mut self.approve,"Approve this execution");
                        ui.horizontal(|ui|{
                            if ui.add_enabled(!busy&&!self.objective.trim().is_empty(),egui::Button::new("Create plan")).clicked(){self.launch(ctx,Work::Plan(self.assistant.clone(),self.objective.clone(),false));}
                            if ui.add_enabled(!busy&&!self.objective.trim().is_empty(),egui::Button::new("Run objective")).clicked(){self.launch(ctx,Work::Plan(self.assistant.clone(),self.objective.clone(),true));}
                        });
                        ui.separator();ui.label("Saved run ID");ui.text_edit_singleline(&mut self.run_id);
                        if ui.add_enabled(!busy&&!self.run_id.is_empty(),egui::Button::new("Resume reviewed run")).clicked(){self.launch(ctx,Work::Resume(self.run_id.clone()));}
                        if ui.button("Refresh status").clicked(){
                            match checkpoint(&self.root,&self.run_id).and_then(|p|Ok(fs::read_to_string(p)?)){Ok(s)=>self.output=s,Err(e)=>self.report(Code::Storage,e)}
                        }
                        ui.label("Runs are checkpointed automatically. Keep this window open during execution.");
                    }
                    Page::Assistants=>{
                        ui.heading("Assistants and agents");
                        for (name,a) in &self.config.assistants {
                            ui.group(|ui|{ui.heading(name);ui.label(format!("Coordinator: {}",a.coordinator));ui.label(format!("Members: {}",a.members.join(", ")));ui.label(&a.rules);});
                        }
                        ui.separator();
                        for (name,a) in &self.config.agents {ui.group(|ui|{ui.strong(name);ui.label(&a.role);ui.label(format!("Concurrency: {}",a.concurrency));ui.label(&a.rules);});}
                        if ui.button("Edit assistant configurations").clicked(){self.page=Page::Settings;}
                    }
                    Page::Memory=>{
                        ui.heading("Shared Markdown memory");ui.label(self.config.vault.display().to_string());
                        ui.text_edit_singleline(&mut self.query);
                        if ui.button("Search vault").clicked(){
                            match memory::retrieve(&self.config.vault,&self.query,self.config.context_chars){Ok(s)=>self.notes=s,Err(e)=>self.report(Code::Storage,e)}
                        }
                        ui.add(egui::TextEdit::multiline(&mut self.notes).desired_width(f32::INFINITY).desired_rows(16).interactive(false));
                    }
                    Page::Tools=>{
                        ui.heading("Installed tools");
                        if ui.button("Scan PATH").clicked(){self.tools=serde_json::to_string_pretty(&discovery::discover()).unwrap_or_default();}
                        ui.add(egui::TextEdit::multiline(&mut self.tools).desired_width(f32::INFINITY).desired_rows(7).interactive(false));
                        ui.separator();ui.heading("MCP connections");
                        egui::ComboBox::from_id_salt("server").selected_text(&self.tool_server).show_ui(ui,|ui|{for n in self.config.mcp_servers.keys(){ui.selectable_value(&mut self.tool_server,n.clone(),n);}});
                        ui.checkbox(&mut self.approve,"Approve this MCP operation");
                        if ui.add_enabled(!busy&&!self.tool_server.is_empty(),egui::Button::new("List tools")).clicked(){self.launch(ctx,Work::Mcp(self.tool_server.clone(),None));}
                        ui.label("Tool name");ui.text_edit_singleline(&mut self.tool_name);
                        ui.label("JSON arguments");ui.text_edit_multiline(&mut self.tool_args);
                        if ui.add_enabled(!busy&&!self.tool_server.is_empty()&&!self.tool_name.is_empty(),egui::Button::new("Call tool")).clicked(){
                            match serde_json::from_str::<serde_json::Value>(&self.tool_args){
                                Ok(v) if v.is_object()=>self.launch(ctx,Work::Mcp(self.tool_server.clone(),Some((self.tool_name.clone(),v)))),
                                _=>self.report(Code::Configuration,"Arguments must be a JSON object")
                            }
                        }
                    }
                    Page::Settings=>{
                        ui.heading("Configuration");
                        ui.group(|ui|{
                            ui.heading("Comfort & autonomy");
                            let mut policy=self.policy_draft.clone();
                            let mut selected=match policy.mode {hive_mind::policy::Mode::Cautious=>0,hive_mind::policy::Mode::Balanced=>1,hive_mind::policy::Mode::Unattended=>2};
                            ui.radio_value(&mut selected,0,"Cautious — review plans");
                            ui.radio_value(&mut selected,1,"Balanced — automatic execution");
                            ui.radio_value(&mut selected,2,"Unattended — preauthorized operations");
                            policy.mode=match selected{0=>hive_mind::policy::Mode::Cautious,1=>hive_mind::policy::Mode::Balanced,_=>hive_mind::policy::Mode::Unattended};
                            ui.checkbox(&mut policy.allow_command_agents,"Allow external agent executables");
                            ui.checkbox(&mut policy.allow_external_api,"Allow compatible API requests");
                            ui.checkbox(&mut policy.allow_mcp_servers,"Allow configured MCP servers");
                            ui.checkbox(&mut policy.allow_mcp_calls,"Allow allowlisted MCP tool calls");
                            self.policy_draft=policy.clone();
                            if ui.add_enabled(!busy,egui::Button::new("Apply comfort settings")).clicked(){
                                let result=(||->Result<Config>{
                                    let mut raw:serde_json::Value=serde_json::from_str(&self.config_text)?;
                                    if !raw.is_object(){bail!("Configuration must be a JSON object");}
                                    raw["autonomy"]=serde_json::to_value(policy)?;
                                    let text=serde_json::to_string_pretty(&raw)?;
                                    let _:Config=serde_json::from_str(&text)?;
                                    self.config_text=text;
                                    fs::write(self.root.join("hive.json"),&self.config_text)?;
                                    load(&self.root)
                                })();
                                match result{Ok(c)=>{self.config=c;self.output="Comfort settings saved.".into();},Err(e)=>self.report(Code::Configuration,e)}
                            }
                        });
                        ui.label("Edit profiles, providers, comfort settings and MCP server definitions. Changes apply to new work.");
                        ui.add(egui::TextEdit::multiline(&mut self.config_text).code_editor().desired_width(f32::INFINITY).desired_rows(24));
                        if ui.add_enabled(!busy,egui::Button::new("Save configuration")).clicked(){
                            let result=(||->Result<Config>{
                                let candidate:Config=serde_json::from_str(&self.config_text)?;
                                if candidate.max_parallel==0||candidate.max_tasks==0||candidate.timeout_secs==0||candidate.agents.values().any(|a|a.concurrency==0){bail!("Limits must be positive");}
                                fs::write(self.root.join("hive.json"),&self.config_text)?;
                                load(&self.root)
                            })();
                            match result{Ok(c)=>{self.policy_draft=c.autonomy.clone();self.config=c;if !self.config.assistants.contains_key(&self.assistant){self.assistant=self.config.assistants.keys().next().cloned().unwrap_or_default();}self.output="Configuration saved.".into();},Err(e)=>self.report(Code::Configuration,e)}
                        }
                    }
                }
                if matches!(self.page,Page::Chat|Page::Objectives|Page::Tools|Page::Settings){
                    ui.separator();ui.heading("Output");
                    ui.add(egui::TextEdit::multiline(&mut self.output).desired_width(f32::INFINITY).desired_rows(14).interactive(false));
                }
            });
        });
        if let Some(message)=self.notice.clone(){
            egui::Window::new("Hive-Mind error").collapsible(false).resizable(true).anchor(egui::Align2::CENTER_CENTER,[0.0,0.0]).show(ctx,|ui|{
                ui.colored_label(egui::Color32::LIGHT_RED,&message);
                ui.label("Details are saved in .hive/errors.log");
                if ui.button("Dismiss").clicked(){self.notice=None;}
            });
        }
    }
}
fn main(){
    let root=std::env::current_dir().unwrap_or_else(|_|PathBuf::from("."));
    let panic_root=root.clone();
    std::panic::set_hook(Box::new(move|info|{let report=errors::record(&panic_root,Code::Panic,&info.to_string());eprintln!("{report}");}));
    let config=match load(&root){Ok(c)=>c,Err(e)=>{let report=errors::record(&root,Code::Configuration,&format!("{e:#}"));errors::popup(&report);std::process::exit(1);}};
    let options=eframe::NativeOptions{viewport:egui::ViewportBuilder::default().with_inner_size([1100.0,760.0]).with_min_inner_size([760.0,520.0]),..Default::default()};
    if let Err(e)=eframe::run_native("Hive-Mind",options,Box::new(move|cc|{cc.egui_ctx.set_visuals(egui::Visuals::dark());Ok(Box::new(App::new(root,config)))})){
        let report=errors::record(&std::env::current_dir().unwrap_or_else(|_|PathBuf::from(".")),Code::Startup,&e.to_string());
        errors::popup(&report);std::process::exit(1);
    }
}

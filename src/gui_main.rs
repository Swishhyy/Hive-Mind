#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
use anyhow::{bail,Context,Result};
use eframe::egui;
use hive_mind::{api::Client,errors::{self,Code}};
use reqwest::Method;
use serde_json::{json,Value};
use std::{path::PathBuf,sync::mpsc::{self,Receiver},thread};

struct App {
    url:String,token:String,client:Option<Client>,projects:Vec<String>,project:String,
    assistants:Vec<String>,assistant:String,page:usize,input:String,run:String,
    output:String,config:String,server:String,tool:String,args:String,approved:bool,
    pending:Option<Receiver<Result<(String,Value)>>>,error:Option<String>,root:PathBuf,
    live:bool,last_poll:std::time::Instant,task_view:Option<Value>,history:Vec<(String,String)>,draft:Option<Value>,
}
impl App{
    fn new()->Self{
        Self{live:false,last_poll:std::time::Instant::now(),task_view:None,history:vec![],draft:None,url:std::env::var("HIVE_API_URL").unwrap_or_else(|_|"http://127.0.0.1:8787".into()),token:std::env::var("HIVE_API_TOKEN").unwrap_or_default(),client:None,projects:vec![],project:String::new(),assistants:vec![],assistant:String::new(),page:0,input:String::new(),run:String::new(),output:String::new(),config:String::new(),server:String::new(),tool:String::new(),args:"{}".into(),approved:false,pending:None,error:None,root:std::env::current_dir().unwrap_or_else(|_|".".into())}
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
            let binary=std::env::current_exe()?.with_file_name(if cfg!(windows){"hive-mind-server.exe"}else{"hive-mind-server"});
            if !binary.is_file(){bail!("Bundled server executable missing. Use run.bat or run.sh to build both binaries.");}
            let root=self.root.clone();
            let token=format!("{}{}",uuid::Uuid::new_v4(),uuid::Uuid::new_v4());
            // An ephemeral port and token avoid interfering with another local server.
            let listener=std::net::TcpListener::bind("127.0.0.1:0")?;
            let port=listener.local_addr()?.port();drop(listener);
            let mut cmd=std::process::Command::new(binary);
            std::fs::create_dir_all(root.join(".hive"))?;
            let log=std::fs::OpenOptions::new().create(true).append(true).open(root.join(".hive/server.log"))?;
            let stderr=log.try_clone()?;
            cmd.current_dir(root).env("HIVE_API_TOKEN",&token).env("HIVE_BIND",format!("127.0.0.1:{port}")).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::from(log)).stderr(std::process::Stdio::from(stderr));
            #[cfg(windows)] {use std::os::windows::process::CommandExt;cmd.creation_flags(0x08000000);}
            cmd.spawn()?;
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
                    "projects"|"reconnect"=>{self.projects=value["projects"].as_array().into_iter().flatten().filter_map(|x|x.as_str().map(str::to_owned)).collect();self.project=self.projects.first().cloned().unwrap_or_default();if !self.project.is_empty(){self.start(ctx,"assistants",Method::GET,self.path("assistants"),None);}},
                    "assistants"=>{self.assistants=value["assistants"].as_object().map(|o|o.keys().cloned().collect()).unwrap_or_default();self.assistant=self.assistants.first().cloned().unwrap_or_default();self.output=serde_json::to_string_pretty(&value).unwrap_or_default();},
                    "config"=>{self.config=serde_json::to_string_pretty(&value).unwrap_or_default();self.draft=Some(value);},
                    "chat"=>{let text=value["message"].as_str().unwrap_or("").to_string();self.history.push(("Assistant".into(),text.clone()));self.output=text;},
                    "runs"=>{if value["tasks"].is_array(){self.run=value["id"].as_str().unwrap_or("").into();self.task_view=Some(value.clone());}self.output=serde_json::to_string_pretty(&value).unwrap_or_default();},
                    "auto_run"=>{self.run=value["id"].as_str().unwrap_or("").to_owned();self.task_view=Some(value.clone());self.live=true;self.last_poll=std::time::Instant::now();self.output="Objective planned and started.".into();},
                    "status"=>{self.task_view=Some(value.clone());self.output=serde_json::to_string_pretty(&value).unwrap_or_default();},
                    "execute"=>{self.live=true;self.last_poll=std::time::Instant::now();self.output="Run started. Progress refreshes automatically.".into();},
                    _=>{if let Some(id)=value["id"].as_str(){self.run=id.to_string();}self.output=value["message"].as_str().or_else(||value["notes"].as_str()).map(str::to_owned).unwrap_or_else(||serde_json::to_string_pretty(&value).unwrap_or_default());}
                }
            }
            Some(Ok(Err(e)))=>{self.pending=None;self.report(e);}
            Some(Err(mpsc::TryRecvError::Disconnected))=>{self.pending=None;self.report("Background worker failed");}
            _=>{}
        }
    }
    fn path(&self,tail:&str)->String{format!("/v1/projects/{}/{}",self.project,tail)}
}
impl eframe::App for App{
    fn update(&mut self,ctx:&egui::Context,_:&mut eframe::Frame){
        self.poll(ctx);let busy=self.pending.is_some();
        if self.live&&!busy&&!self.run.is_empty()&&self.last_poll.elapsed()>=std::time::Duration::from_secs(2){
            self.last_poll=std::time::Instant::now();
            if uuid::Uuid::parse_str(&self.run).is_ok(){self.start(ctx,"status",Method::GET,self.path(&format!("runs/{}",self.run)),None);}
        }
        if self.live{ctx.request_repaint_after(std::time::Duration::from_millis(500));}
        if busy{ctx.request_repaint_after(std::time::Duration::from_millis(200));}
        egui::TopBottomPanel::top("header").show(ctx,|ui|{ui.horizontal(|ui|{ui.heading("Hive-Mind");ui.label("API workspace");if busy{ui.spinner();}});});
        egui::SidePanel::left("nav").show(ctx,|ui|{
            for(i,n)in ["Connection","Chat","Objectives","Assistants","Memory","Tools & MCP","Settings"].iter().enumerate(){ui.selectable_value(&mut self.page,i,*n);}
            ui.separator();ui.label("Project");
            let old=self.project.clone();
            ui.add_enabled_ui(!busy,|ui|{egui::ComboBox::from_id_salt("project").selected_text(&self.project).show_ui(ui,|ui|{for p in &self.projects{ui.selectable_value(&mut self.project,p.clone(),p);}});});
            if old!=self.project&&!busy{self.assistants.clear();self.assistant.clear();self.run.clear();self.live=false;self.task_view=None;self.history.clear();self.output.clear();self.config.clear();self.draft=None;self.start(ctx,"assistants",Method::GET,self.path("assistants"),None);}
        });
        egui::CentralPanel::default().show(ctx,|ui|{
            egui::ScrollArea::vertical().show(ui,|ui|{
                if self.page==0{
                    ui.heading("Connect to Hive-Mind");
                    ui.add_enabled_ui(!busy,|ui|{
                        if ui.button("Start or reconnect local server").clicked(){self.local(ctx);}
                        if ui.button("Start new local session").clicked(){self.spawn_local(ctx);}
                        ui.separator();ui.label("Server URL");ui.text_edit_singleline(&mut self.url);
                        ui.label("Access token");ui.add(egui::TextEdit::singleline(&mut self.token).password(true));
                        if ui.button("Connect").clicked(){self.connect(ctx);}
                    });
                    ui.label("Remote servers require HTTPS. Local loopback supports HTTP.");
                    if ui.button("Copy connection details").clicked(){ui.ctx().copy_text(format!("Server: {}\nToken: {}",self.url,self.token));}
                    ui.label("Keep connection details private. A started local server stays running after the GUI closes; reconnect with its URL and token.");
                    if !self.projects.is_empty(){ui.label(format!("Connected: {}",self.projects.join(", ")));}
                }else if self.project.is_empty(){ui.label("Connect to a server and choose a project.");}
                else{
                    ui.add_enabled_ui(!busy,|ui|{
                        match self.page{
                            1|2=>{
                                ui.heading(if self.page==1{"Assistant chat"}else{"Objectives"});
                                egui::ComboBox::from_id_salt("assistant").selected_text(&self.assistant).show_ui(ui,|ui|{for a in &self.assistants{ui.selectable_value(&mut self.assistant,a.clone(),a);}});
                                ui.add(egui::TextEdit::multiline(&mut self.input).desired_width(f32::INFINITY).desired_rows(5));
                                if self.page==1{for (who,text) in &self.history{ui.group(|ui|{ui.strong(who);ui.label(text);});}}
                                if ui.button(if self.page==1{"Send"}else{"Create plan"}).clicked(){let tail=if self.page==1{"chat"}else{"runs"};if self.page==1{self.history.push(("You".into(),self.input.clone()));}self.start(ctx,tail,Method::POST,self.path(tail),Some(json!({"assistant":self.assistant,"objective":self.input})));}
                                if self.page==2{
                                    if ui.button("Plan and run automatically").clicked(){self.start(ctx,"auto_run",Method::POST,self.path("runs"),Some(json!({"assistant":self.assistant,"objective":self.input,"execute":true})));}
                                    ui.checkbox(&mut self.live,"Live progress");
                                    if let Some(view)=&self.task_view{
                                        if let Some(tasks)=view["tasks"].as_array(){
                                            let done=tasks.iter().filter(|t|t["status"]=="complete").count();
                                            ui.add(egui::ProgressBar::new(done as f32 / tasks.len().max(1) as f32).text(format!("{done}/{} completed",tasks.len())));
                                            for task in tasks{ui.group(|ui|{ui.strong(task["id"].as_str().unwrap_or("Task"));ui.label(task["objective"].as_str().unwrap_or(""));ui.label(format!("Agent: {} · {}",task["agent"].as_str().unwrap_or(""),task["status"].as_str().unwrap_or("")));if let Some(path)=task["workspace"].as_str(){ui.label(format!("Worktree: {path}"));}});}
                                        }
                                    }
                                    ui.label("Run ID");ui.text_edit_singleline(&mut self.run);
                                    if ui.button("List runs").clicked(){self.start(ctx,"runs",Method::GET,self.path("runs"),None);}
                                    if ui.button("Refresh status").clicked(){if uuid::Uuid::parse_str(&self.run).is_ok(){self.start(ctx,"status",Method::GET,self.path(&format!("runs/{}",self.run)),None);}else{self.report("Invalid run ID");}}
                                    if ui.button("Retry failed tasks").clicked(){if uuid::Uuid::parse_str(&self.run).is_ok(){self.start(ctx,"execute",Method::POST,self.path(&format!("runs/{}/execute?retry_failed=true",self.run)),None);}else{self.report("Invalid run ID");}}
                                    if ui.button("Approve and execute / resume").clicked(){if uuid::Uuid::parse_str(&self.run).is_ok(){self.start(ctx,"execute",Method::POST,self.path(&format!("runs/{}/execute",self.run)),None);}else{self.report("Invalid run ID");}}
                                }
                            }
                            3=>{ui.heading("Assistants");if ui.button("Refresh").clicked(){self.start(ctx,"assistants",Method::GET,self.path("assistants"),None);}}
                            4=>{ui.heading("Memory vault");ui.text_edit_singleline(&mut self.input);if ui.button("Search").clicked(){self.start(ctx,"memory",Method::POST,self.path("memory/search"),Some(json!({"query":self.input})));}}
                            5=>{ui.heading("Tools & MCP");if ui.button("Discover tools").clicked(){self.start(ctx,"tools",Method::GET,self.path("tools"),None);}ui.label("Server");ui.text_edit_singleline(&mut self.server);ui.label("Tool (empty to list)");ui.text_edit_singleline(&mut self.tool);ui.text_edit_multiline(&mut self.args);ui.checkbox(&mut self.approved,"Approve MCP operation");if ui.button("Invoke").clicked(){match serde_json::from_str::<Value>(&self.args){Ok(args)=>{let tool=if self.tool.is_empty(){None}else{Some(self.tool.clone())};self.start(ctx,"mcp",Method::POST,self.path("mcp"),Some(json!({"server":self.server,"tool":tool,"arguments":args,"approved":self.approved})));self.approved=false;},Err(e)=>self.report(e)}}}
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
                            _=>{}
                        }
                    });
                    ui.separator();ui.heading("Output");ui.add(egui::TextEdit::multiline(&mut self.output).desired_width(f32::INFINITY).desired_rows(15).interactive(false));
                }
            });
        });
        if let Some(e)=self.error.clone(){egui::Window::new("Hive-Mind error").collapsible(false).show(ctx,|ui|{ui.label(e);if ui.button("Dismiss").clicked(){self.error=None;}});}
    }
}
fn main(){
    let opts=eframe::NativeOptions{viewport:egui::ViewportBuilder::default().with_inner_size([1100.,760.]),..Default::default()};
    if let Err(e)=eframe::run_native("Hive-Mind",opts,Box::new(|cc|{cc.egui_ctx.set_visuals(egui::Visuals::dark());Ok(Box::new(App::new()))})){let report=errors::record(std::path::Path::new("."),Code::Startup,&e.to_string());errors::popup(&report);std::process::exit(1);}
}

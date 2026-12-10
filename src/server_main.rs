use anyhow::{bail, Context, Result};
use axum::{extract::{Path, State}, http::{HeaderMap, StatusCode}, response::IntoResponse, routing::{get, post}, Json, Router};
use hive_mind::{errors::{self,Code}, model::{Config,Run}, scheduler};
use serde::Deserialize;
use serde_json::{json,Value};
use std::{fs,path::{Path as FsPath,PathBuf},sync::Arc};
use tokio::sync::Mutex;

#[derive(Clone)]
struct App { config: Arc<Config>, root: PathBuf, token: Arc<String>, gate: Arc<Mutex<()>> }
type Reply = Result<Json<Value>, (StatusCode,Json<Value>)>;
fn err(status:StatusCode,code:Code,message:impl std::fmt::Display)->(StatusCode,Json<Value>){
    (status,Json(json!({"code":code.label(),"error":message.to_string()})))
}
fn auth(app:&App,headers:&HeaderMap)->Result<(),(StatusCode,Json<Value>)>{
    let supplied=headers.get("authorization").and_then(|v|v.to_str().ok()).and_then(|s|s.strip_prefix("Bearer "));
    if supplied==Some(app.token.as_str()){Ok(())}else{Err(err(StatusCode::UNAUTHORIZED,Code::Configuration,"Unauthorized"))}
}
fn checkpoint(root:&FsPath,id:&str)->Result<PathBuf>{
    Ok(root.join(".hive/runs").join(format!("{}.json",uuid::Uuid::parse_str(id)?)))
}
#[derive(Deserialize)]
struct Objective { assistant:String, objective:String }
async fn health()->impl IntoResponse{Json(json!({"status":"ok"}))}
async fn assistants(State(a):State<App>,h:HeaderMap)->Reply{
    auth(&a,&h)?;
    Ok(Json(json!({"assistants":a.config.assistants})))
}
async fn plan(State(a):State<App>,h:HeaderMap,Json(req):Json<Objective>)->Reply{
    auth(&a,&h)?;
    let _guard=a.gate.clone().try_lock_owned().map_err(|_|err(StatusCode::CONFLICT,Code::Task,"Another operation is active"))?;
    let r=scheduler::plan(&a.config,&req.assistant,req.objective,&a.root).await.map_err(|e|err(StatusCode::BAD_REQUEST,Code::Task,e))?;
    let p=checkpoint(&a.root,&r.id).map_err(|e|err(StatusCode::BAD_REQUEST,Code::Storage,e))?;
    scheduler::save(&p,&r).map_err(|e|err(StatusCode::INTERNAL_SERVER_ERROR,Code::Storage,e))?;
    Ok(Json(json!(r)))
}
async fn status(State(a):State<App>,h:HeaderMap,Path(id):Path<String>)->Reply{
    auth(&a,&h)?;
    let p=checkpoint(&a.root,&id).map_err(|e|err(StatusCode::BAD_REQUEST,Code::Storage,e))?;
    let s=fs::read(p).map_err(|e|err(StatusCode::NOT_FOUND,Code::Storage,e))?;
    Ok(Json(serde_json::from_slice(&s).map_err(|e|err(StatusCode::INTERNAL_SERVER_ERROR,Code::Storage,e))?))
}
async fn run(State(a):State<App>,h:HeaderMap,Path(id):Path<String>)->Reply{
    auth(&a,&h)?;
    let guard=a.gate.clone().try_lock_owned().map_err(|_|err(StatusCode::CONFLICT,Code::Task,"Another run is active"))?;
    let p=checkpoint(&a.root,&id).map_err(|e|err(StatusCode::BAD_REQUEST,Code::Storage,e))?;
    let mut r:Run=serde_json::from_slice(&fs::read(&p).map_err(|e|err(StatusCode::NOT_FOUND,Code::Storage,e))?).map_err(|e|err(StatusCode::INTERNAL_SERVER_ERROR,Code::Storage,e))?;
    tokio::spawn(async move {
        let _guard=guard;
        if let Err(e)=scheduler::execute(&a.config,&mut r,&p,&a.root).await {errors::record(&a.root,Code::Task,&format!("{e:#}"));}
    });
    Ok(Json(json!({"id":id,"status":"accepted"})))
}
#[tokio::main]
async fn main()->Result<()>{
    let root=std::env::current_dir()?;
    let token=std::env::var("HIVE_API_TOKEN").context("Set HIVE_API_TOKEN before starting server")?;
    if token.len()<24 {bail!("HIVE_API_TOKEN must be at least 24 characters");}
    let config_path=root.join("hive.json");
    if !config_path.exists(){fs::write(&config_path,include_str!("../examples/hive.json"))?;}
    let mut config:Config=serde_json::from_slice(&fs::read(config_path)?)?;
    if config.max_parallel==0||config.max_tasks==0||config.timeout_secs==0||config.agents.values().any(|a|a.concurrency==0){bail!("Limits must be positive");}
    if config.vault.is_relative(){config.vault=root.join(config.vault);}
    fs::create_dir_all(&config.vault)?;
    fs::create_dir_all(root.join(".hive/runs"))?;
    let state=App{config:Arc::new(config),root,token:Arc::new(token),gate:Arc::new(Mutex::new(()))};
    let app=Router::new().route("/health",get(health)).route("/v1/assistants",get(assistants)).route("/v1/runs",post(plan)).route("/v1/runs/{id}",get(status)).route("/v1/runs/{id}/execute",post(run)).with_state(state);
    let bind=std::env::var("HIVE_BIND").unwrap_or_else(|_|"127.0.0.1:8787".into());
    let listener=tokio::net::TcpListener::bind(&bind).await?;
    println!("Hive-Mind server listening on {bind}");
    axum::serve(listener,app).await?;
    Ok(())
}

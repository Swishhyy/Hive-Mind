use anyhow::{Context,Result};
use clap::{Parser,Subcommand};
use hive_mind::api::Client;
use reqwest::Method;
use serde_json::{json,Value};
#[derive(Parser)]
struct Cli {
    #[arg(long,default_value="http://127.0.0.1:8787")]
    url:String,
    #[arg(long,default_value="default")]
    project:String,
    #[command(subcommand)]
    command:Cmd,
}
#[derive(Subcommand)]
enum Cmd { Projects, Assistants, Chat{assistant:String,message:String}, Plan{assistant:String,objective:String}, Runs, Status{id:String}, Execute{id:String}, Search{query:String} }
#[tokio::main]
async fn main()->Result<()>{
    let cli=Cli::parse();
    let token=std::env::var("HIVE_API_TOKEN").context("Set HIVE_API_TOKEN")?;
    let c=Client::new(&cli.url,&token)?;
    let p=format!("/v1/projects/{}",cli.project);
    let (method,path,body):(Method,String,Option<Value>)=match cli.command{
        Cmd::Projects=>(Method::GET,"/v1/projects".into(),None),
        Cmd::Assistants=>(Method::GET,format!("{p}/assistants"),None),
        Cmd::Chat{assistant,message}=>(Method::POST,format!("{p}/chat"),Some(json!({"assistant":assistant,"objective":message}))),
        Cmd::Plan{assistant,objective}=>(Method::POST,format!("{p}/runs"),Some(json!({"assistant":assistant,"objective":objective}))),
        Cmd::Runs=>(Method::GET,format!("{p}/runs"),None),
        Cmd::Status{id}=>(Method::GET,format!("{p}/runs/{id}"),None),
        Cmd::Execute{id}=>(Method::POST,format!("{p}/runs/{id}/execute"),None),
        Cmd::Search{query}=>(Method::POST,format!("{p}/memory/search"),Some(json!({"query":query}))),
    };
    println!("{}",serde_json::to_string_pretty(&c.request(method,&path,body).await?)?);Ok(())
}

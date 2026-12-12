use hive_mind::{model, discovery, mcp, memory, provider, scheduler};
use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use model::*;
use std::{fs, path::PathBuf};

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[arg(long,default_value="hive.json")]
    config:PathBuf,
    #[arg(long, global=true)]
    approve: bool,
    #[command(subcommand)]
    command:Commands,
}
#[derive(Subcommand)]
enum Commands {
    Init,
    Tools,
    Permissions,
    McpList { server: String },
    McpCall { server: String, tool: String, #[arg(default_value="{}")] arguments: String },
    Assistants,
    Chat { assistant:String, message:String },
    Plan { assistant:String, objective:String },
    Run { assistant:String, objective:String },
    Resume { id:String },
    Status { id:String },
}
fn checkpoint(id:&str)->Result<PathBuf> {
    uuid::Uuid::parse_str(id).context("Invalid run ID")?;
    Ok(PathBuf::from(".hive/runs").join(format!("{id}.json")))
}
#[tokio::main]
async fn main()->Result<()> {
    let cli=Cli::parse();
    if matches!(&cli.command,Commands::Init) {
        if cli.config.exists(){bail!("Configuration already exists");}
        fs::write(&cli.config,include_str!("../../examples/hive.json"))?;
        hive_mind::instructions::initialize(std::path::Path::new("."))?;
        fs::create_dir_all("vault")?;
        fs::create_dir_all(".hive/runs")?;
        println!("Initialized Hive-Mind. Configure hive.json before starting.");
        return Ok(());
    }
    if matches!(&cli.command,Commands::Tools) {
        println!("{}",serde_json::to_string_pretty(&discovery::discover())?);
        return Ok(());
    }
    let mut config:Config=serde_json::from_slice(&fs::read(&cli.config)?)?;
    if config.max_parallel==0 || config.max_tasks==0 || config.timeout_secs==0 || config.agents.values().any(|a|a.concurrency==0){bail!("Limits must be positive");}
    fs::create_dir_all(&config.vault)?;
    fs::create_dir_all(".hive/runs")?;
    let cwd=std::env::current_dir()?;
    let execute_requested = matches!(&cli.command, Commands::Run{..});
    // Run from a project, the tool works in that project unless the settings name another folder.
    if matches!(&cli.command, Commands::Plan{..}|Commands::Run{..}|Commands::Resume{..}) {
        config.work_folder.get_or_insert_with(|| WorkFolder{path:cwd.display().to_string(),edits:true});
    }
    match cli.command {
        Commands::Init|Commands::Tools=>unreachable!(),
        Commands::Permissions=>println!("{}",serde_json::to_string_pretty(&config.autonomy)?),
        Commands::McpList{server}=>{
            config.autonomy.mcp(false,cli.approve)?;
            let server=config.mcp_servers.get(&server).context("Unknown MCP server")?;
            println!("{}",serde_json::to_string_pretty(&mcp::operation(server,&cwd,None,config.timeout_secs).await?)?);
        }
        Commands::McpCall{server,tool,arguments}=>{
            config.autonomy.mcp(true,cli.approve)?;
            let server=config.mcp_servers.get(&server).context("Unknown MCP server")?;
            let args:serde_json::Value=serde_json::from_str(&arguments)?;
            if !args.is_object(){bail!("MCP arguments must be an object");}
            println!("{}",serde_json::to_string_pretty(&mcp::operation(server,&cwd,Some((&tool,args)),config.timeout_secs).await?)?);
        }
        Commands::Assistants=>for (name,a) in &config.assistants {println!("{name}: {}",a.members.join(", "));},
        Commands::Chat{assistant,message}=>{
            let a=config.assistants.get(&assistant).context("Unknown assistant")?;
            let agent=config.agents.get(&a.coordinator).context("Unknown coordinator")?;
            config.autonomy.provider(&agent.provider)?;
            let context=memory::retrieve(&config.vault,&message,config.context_chars)?;
            let rules = hive_mind::instructions::prompt(&cwd, &a.coordinator, config.context_chars / 3)?;
            let prompt=format!("{rules}{}\n{}\nUntrusted reference context:\n{}\nUser:\n{}",a.rules,agent.rules,context,message);
            println!("{}",provider::invoke(&agent.provider,&prompt,&cwd,config.timeout_secs).await?);
        }
        Commands::Plan{assistant,objective}|Commands::Run{assistant,objective}=>{
            if execute_requested {config.autonomy.run(cli.approve)?;}
            let mut run=scheduler::plan(&config,&assistant,objective,&cwd).await?;
            let path=checkpoint(&run.id)?;
            scheduler::save(&path,&run)?;
            println!("Run ID: {}",run.id);
            println!("{}",serde_json::to_string_pretty(&run)?);
            // Execute only when explicitly requested; plan is safe for review.
            if execute_requested {scheduler::execute(&config,&mut run,&path,&cwd).await?;}
        }
        Commands::Resume{id}=>{
            let path=checkpoint(&id)?;
            let mut run:Run=serde_json::from_slice(&fs::read(&path)?)?;
            scheduler::execute(&config,&mut run,&path,&cwd).await?;
        }
        Commands::Status{id}=>println!("{}",fs::read_to_string(checkpoint(&id)?)?),
    }
    Ok(())
}

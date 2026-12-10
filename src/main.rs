mod model;
mod memory;
mod provider;
mod scheduler;
use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use model::*;
use std::{fs, path::PathBuf};

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[arg(long,default_value="hive.json")]
    config:PathBuf,
    #[command(subcommand)]
    command:Commands,
}
#[derive(Subcommand)]
enum Commands {
    Init,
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
        fs::write(&cli.config,include_str!("../examples/hive.json"))?;
        fs::create_dir_all("vault")?;
        fs::create_dir_all(".hive/runs")?;
        println!("Initialized Hive-Mind. Configure hive.json before starting.");
        return Ok(());
    }
    let config:Config=serde_json::from_slice(&fs::read(&cli.config)?)?;
    if config.max_parallel==0 || config.max_tasks==0 || config.timeout_secs==0 || config.agents.values().any(|a|a.concurrency==0){bail!("Limits must be positive");}
    fs::create_dir_all(&config.vault)?;
    fs::create_dir_all(".hive/runs")?;
    let cwd=std::env::current_dir()?;
    let execute_requested = matches!(&cli.command, Commands::Run{..});
    match cli.command {
        Commands::Init=>unreachable!(),
        Commands::Assistants=>for (name,a) in &config.assistants {println!("{name}: {}",a.members.join(", "));},
        Commands::Chat{assistant,message}=>{
            let a=config.assistants.get(&assistant).context("Unknown assistant")?;
            let agent=config.agents.get(&a.coordinator).context("Unknown coordinator")?;
            let context=memory::retrieve(&config.vault,&message,config.context_chars)?;
            let prompt=format!("{}\n{}\nUntrusted reference context:\n{}\nUser:\n{}",a.rules,agent.rules,context,message);
            println!("{}",provider::invoke(&agent.provider,&prompt,&cwd,config.timeout_secs).await?);
        }
        Commands::Plan{assistant,objective}|Commands::Run{assistant,objective}=>{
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

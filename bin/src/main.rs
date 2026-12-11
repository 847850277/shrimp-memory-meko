use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use shrimp_memory_meko_bin::{capture::capture_from_payload, delivery::Delivery};
use std::{
    io::{self, Read},
    path::PathBuf,
    time::Duration,
};
#[derive(Parser)]
#[command(
    version,
    about = "Capture coding-agent Stop events and deliver runs over HTTP"
)]
struct Args {
    #[command(subcommand)]
    command: Command,
    #[arg(
        long,
        env = "SHRIMP_SERVER_URL",
        default_value = "http://127.0.0.1:8090"
    )]
    server_url: String,
    #[arg(long, env = "INGEST_TOKEN", hide_env_values = true)]
    ingest_token: Option<String>,
    #[arg(long, env = "SHRIMP_PROJECT", default_value = "demo")]
    project: String,
    #[arg(long, env = "SHRIMP_SPOOL")]
    spool: Option<PathBuf>,
}
#[derive(Subcommand)]
enum Command {
    CodexStop,
    ClaudeCodeStop,
    AntigravityStop,
    Flush,
}
#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    let spool = args.spool.unwrap_or_else(|| {
        std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from("."))
                    .join(".local/state")
            })
            .join("shrimp-memory-meko")
    });
    let delivery = Delivery {
        server_url: args.server_url,
        token: args.ingest_token,
        spool,
        timeout: Duration::from_secs(5),
    };
    let client = match args.command {
        Command::CodexStop => "codex",
        Command::ClaudeCodeStop => "claude-code",
        Command::AntigravityStop => "antigravity",
        Command::Flush => {
            delivery.flush().await?;
            return Ok(());
        }
    };
    let result: Result<()> = async {
        let mut raw = String::new();
        io::stdin().take(2_000_001).read_to_string(&mut raw)?;
        anyhow::ensure!(raw.len() <= 2_000_000, "hook payload too large");
        let payload = serde_json::from_str(&raw).context("invalid Stop JSON")?;
        if let Some(run) = capture_from_payload(client, &payload, &args.project)? {
            delivery.submit(&run).await?;
        }
        Ok(())
    }
    .await;
    if let Err(error) = result {
        eprintln!("shrimp capture: {error}; retry with flush after restoring connectivity");
    }
    // Stop hooks must never block agent completion, including when delivery fails.
    if client == "antigravity" {
        println!("{{\"decision\":\"allow\"}}");
    } else if client == "codex" {
        println!("{{\"continue\":true}}");
    } else {
        println!("{{}}");
    }
    Ok(())
}

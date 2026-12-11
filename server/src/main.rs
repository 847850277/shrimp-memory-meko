use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use fs2::FileExt;
use shrimp_memory_meko_server::{
    api,
    config::Config,
    logging,
    service::Engine,
    storage::meko::{Store, probe},
};
use std::{fs::OpenOptions, sync::Arc};
#[derive(Parser)]
#[command(
    version,
    about = "Meko-backed ingestion, distillation and read-only memory console"
)]
struct Args {
    #[command(subcommand)]
    command: Option<Command>,
}
#[derive(Subcommand)]
enum Command {
    Serve,
    ProbeMeko,
    DistillOnce,
    Topics {
        #[arg(long)]
        all: bool,
    },
}
#[tokio::main]
async fn main() -> Result<()> {
    logging::init();
    let args = Args::parse();
    let config = Config::from_env()?;
    // Local lock contains no data. Cross-host replicas are intentionally unsupported.
    let lock_path = std::env::var("SHRIMP_WORKER_LOCK")
        .unwrap_or_else(|_| "/tmp/shrimp-memory-meko-worker.lock".into());
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)?;
    lock.try_lock_exclusive()
        .context("another Shrimp worker is running; use one writer process")?;
    let store = Arc::new(Store::new(config.clone())?);
    if matches!(args.command, Some(Command::ProbeMeko)) {
        println!(
            "{}",
            serde_json::to_string_pretty(&probe::run(&store).await?)?
        );
        return Ok(());
    }
    let engine = Arc::new(Engine::new(store)?);
    match args.command {
        Some(Command::DistillOnce) => {
            for project in engine.store.projects().await? {
                engine.distill_project(&project).await?;
            }
        }
        Some(Command::Topics { all }) => {
            for project in engine.store.projects().await? {
                engine.topic_project(&project, all).await?;
            }
        }
        _ => {
            let listener = tokio::net::TcpListener::bind(&config.listen).await?;
            let (stop, rx) = tokio::sync::watch::channel(false);
            let worker = tokio::spawn(engine.clone().run_workers(rx));
            tracing::info!("Shrimp HTTP ingestion and console ready");
            axum::serve(listener, api::router(engine))
                .with_graceful_shutdown(async move {
                    let _ = tokio::signal::ctrl_c().await;
                    let _ = stop.send(true);
                })
                .await?;
            tokio::time::timeout(std::time::Duration::from_secs(15), worker)
                .await
                .ok();
        }
    }
    Ok(())
}

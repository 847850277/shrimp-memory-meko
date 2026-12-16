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
    /// Export one reviewed public project. Includes the linked raw text. Use synthetic data only.
    ExportDemo {
        project: String,
        reader: String,
        file: std::path::PathBuf,
    },
    /// Public read-only server. Loads a reviewed snapshot and needs no credentials.
    Showcase {
        file: std::path::PathBuf,
        #[arg(long, default_value = "127.0.0.1:8090")]
        listen: std::net::SocketAddr,
    },
    /// Promote a reviewed, immutable copy. The live card remains editable.
    Publish {
        project: String,
        card_id: String,
        rev: u64,
    },
    /// Require real search hits and verify every source using its original writer.
    Recall {
        project: String,
        reader: String,
        card_id: String,
        query: String,
    },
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
    if let Some(Command::Showcase { file, listen }) = &args.command {
        let snapshot = serde_json::from_reader(std::fs::File::open(file)?)?;
        let listener = tokio::net::TcpListener::bind(listen).await?;
        axum::serve(listener, api::showcase::router(snapshot)).await?;
        return Ok(());
    }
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
    if let Some(Command::ExportDemo {
        project,
        reader,
        file,
    }) = &args.command
    {
        let snapshot = api::showcase::Snapshot::export(&store, project, reader).await?;
        let mut options = OpenOptions::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let f = options.create_new(true).write(true).open(file)?;
        serde_json::to_writer_pretty(f, &snapshot)?;
        println!(
            "exported {} topics with verified sources",
            snapshot.topics.len()
        );
        return Ok(());
    }
    if matches!(args.command, Some(Command::ProbeMeko)) {
        println!(
            "{}",
            serde_json::to_string_pretty(&probe::run(&store).await?)?
        );
        return Ok(());
    }
    if let Some(Command::Publish {
        project,
        card_id,
        rev,
    }) = &args.command
    {
        let id = store.publish(project, card_id, *rev).await?;
        println!("published memory {id}");
        return Ok(());
    }
    if let Some(Command::Recall {
        project,
        reader,
        card_id,
        query,
    }) = &args.command
    {
        println!(
            "{}",
            serde_json::to_string_pretty(&store.recall(project, reader, query, card_id).await?)?
        );
        return Ok(());
    }
    let engine = Arc::new(Engine::new(store)?);
    match args.command {
        Some(Command::DistillOnce) => {
            for project in engine.store.projects().await? {
                let n = engine.distill_project(&project).await?;
                println!("distill processed={n}");
            }
        }
        Some(Command::Topics { all }) => {
            for project in engine.store.projects().await? {
                let n = engine.topic_project(&project, all).await?;
                println!("topics classified={n}");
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

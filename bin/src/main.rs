use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use serde_json::{Value, json};
use shrimp_memory_meko_bin::{capture::capture_from_payload, delivery::Delivery, stable_id};
use std::{
    collections::BTreeMap,
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command as Process, Stdio},
    time::Duration,
};

#[derive(Parser)]
#[command(
    name = "meko-bin",
    version,
    about = "Capture visible coding turns and send them to the private collector"
)]
struct Args {
    #[command(subcommand)]
    command: Command,
    /// Owner-only KEY=value file. Installed hooks pin this path, endpoint and outbox.
    #[arg(long, conflicts_with = "no_config")]
    config: Option<PathBuf>,
    /// Use explicit CLI settings and environment only (for isolated fixtures).
    #[arg(long)]
    no_config: bool,
    #[arg(long)]
    background: bool,
    #[arg(long, env = "SHRIMP_SERVER_URL")]
    server_url: Option<String>,
    #[arg(long, env = "INGEST_TOKEN", hide_env_values = true)]
    ingest_token: Option<String>,
    #[arg(long, env = "SHRIMP_PROJECT")]
    project: Option<String>,
    #[arg(long, env = "SHRIMP_SPOOL")]
    spool: Option<PathBuf>,
}
#[derive(Clone, Copy, Subcommand)]
enum Command {
    CodexStop,
    ClaudeCodeStop,
    AntigravityStop,
    /// Deliver pending turns, including turns retained after an outage.
    Flush,
    /// Show the exact project and datapack for native MCP recall. Never prints credentials.
    Context,
}
fn home() -> Result<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .context("HOME missing")
}
fn read_config(path: &Path) -> Result<BTreeMap<String, String>> {
    let meta = path.symlink_metadata()?;
    ensure!(meta.is_file(), "config must be a regular file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            meta.permissions().mode() & 0o077 == 0,
            "config must be private (chmod 600)"
        );
    }
    let mut map = BTreeMap::new();
    for line in std::fs::read_to_string(path)?.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (k, v) = line.split_once('=').context("invalid config line")?;
        ensure!(
            matches!(
                k,
                "SHRIMP_SERVER_URL"
                    | "INGEST_TOKEN"
                    | "SHRIMP_PROJECT"
                    | "SHRIMP_SPOOL"
                    | "MEKO_DATAPACK_ID"
            ),
            "unexpected config key"
        );
        ensure!(
            !v.trim().is_empty() && map.insert(k.to_owned(), v.trim().to_owned()).is_none(),
            "empty or duplicate config value"
        );
    }
    Ok(map)
}
fn project_for(cwd: &Path) -> String {
    let cwd = cwd.canonicalize().unwrap_or_else(|_| cwd.to_owned());
    let root = cwd
        .ancestors()
        .find(|parent| parent.join(".git").exists())
        .unwrap_or(&cwd);
    let name = root
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("workspace");
    let slug: String = name
        .chars()
        .take(50)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let id = stable_id(&["meko-project", &root.to_string_lossy()]);
    format!("{slug}-{}", &id[..12])
}
impl Args {
    fn resolve(&self) -> Result<(Delivery, String, Option<String>, Option<PathBuf>)> {
        let cfg_path = if self.no_config {
            None
        } else if let Some(path) = &self.config {
            Some(path.clone())
        } else {
            let default = home()?.join(".config/shrimp-memory-meko/config.env");
            default.try_exists()?.then_some(default)
        };
        let (url, token, project, spool, pack) = if let Some(path) = &cfg_path {
            let mut c = read_config(path)?;
            let url = c
                .remove("SHRIMP_SERVER_URL")
                .context("missing collector URL")?;
            let token = c
                .remove("INGEST_TOKEN")
                .context("missing ingestion token")?;
            let spool = PathBuf::from(c.remove("SHRIMP_SPOOL").context("missing spool")?);
            ensure!(spool.is_absolute(), "spool must be absolute");
            (
                url,
                Some(token),
                c.remove("SHRIMP_PROJECT").unwrap_or("auto".into()),
                spool,
                c.remove("MEKO_DATAPACK_ID"),
            )
        } else {
            // Isolated replays can use a temporary spool without access to HOME.
            let spool = if let Some(spool) = &self.spool {
                spool.clone()
            } else {
                let base = match std::env::var_os("XDG_STATE_HOME") {
                    Some(state) => PathBuf::from(state),
                    None => home()?.join(".local/state"),
                };
                base.join("shrimp-memory-meko")
            };
            (
                self.server_url
                    .clone()
                    .unwrap_or_else(|| "http://127.0.0.1:8090".into()),
                self.ingest_token.clone(),
                self.project.clone().unwrap_or_else(|| "demo".into()),
                spool,
                None,
            )
        };
        Ok((
            Delivery {
                server_url: url,
                token,
                spool,
                timeout: Duration::from_secs(35),
            },
            project,
            pack,
            cfg_path,
        ))
    }
    async fn dispatch(&self, client: Option<&str>) -> Result<()> {
        let (delivery, project, pack, cfg) = self.resolve()?;
        let mut cwd = std::env::current_dir()?;
        let Some(client) = client else {
            if matches!(self.command, Command::Context) {
                let project = if project == "auto" {
                    project_for(&cwd)
                } else {
                    project
                };
                println!("{}", json!({"project":project,"datapack_id":pack}));
            } else {
                delivery.flush().await?;
            }
            return Ok(());
        };
        let mut raw = String::new();
        io::stdin().take(2_000_001).read_to_string(&mut raw)?;
        ensure!(raw.len() <= 2_000_000, "hook payload too large");
        let payload: Value = serde_json::from_str(&raw).context("invalid Stop JSON")?;
        if let Some(path) = payload["cwd"]
            .as_str()
            .or_else(|| payload["common"]["cwd"].as_str())
            .map(Path::new)
            .filter(|p| p.is_absolute())
        {
            cwd = path.to_owned();
        }
        let project = if project == "auto" {
            project_for(&cwd)
        } else {
            project
        };
        if let Some(run) = capture_from_payload(client, &payload, &project)? {
            if self.background {
                let path = cfg.context("background delivery requires an owner-only config file")?;
                delivery.enqueue(&run)?;
                let mut child = Process::new(std::env::current_exe()?);
                child
                    .arg("--config")
                    .arg(path)
                    .arg("flush")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                #[cfg(unix)]
                {
                    use std::os::unix::process::CommandExt;
                    child.process_group(0);
                }
                child.spawn()?;
            } else {
                delivery.submit(&run).await?;
            }
        }
        Ok(())
    }
}
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let args = Args::parse();
    let client = match args.command {
        Command::CodexStop => "codex",
        Command::ClaudeCodeStop => "claude-code",
        Command::AntigravityStop => "antigravity",
        Command::Flush | Command::Context => return args.dispatch(None).await,
    };
    if args.dispatch(Some(client)).await.is_err() && !args.background {
        eprintln!(
            "meko-bin: capture or delivery failed; check configuration and retry queued runs with flush"
        );
    }
    if client == "antigravity" {
        println!("{{\"decision\":\"allow\"}}");
    } else if client == "codex" {
        println!("{{\"continue\":true}}");
    } else {
        println!("{{}}");
    }
    Ok(())
}

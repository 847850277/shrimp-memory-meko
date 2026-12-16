//! Atomic durable outbox. Only acknowledged runs are marked delivered.
use crate::PromptRun;
use anyhow::{Context, Result, ensure};
use fs2::FileExt;
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Clone)]
pub struct Delivery {
    pub server_url: String,
    pub token: Option<String>,
    pub spool: PathBuf,
    pub timeout: Duration,
}
fn private_file(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    Ok(options.open(path)?)
}
fn atomic_write(path: &Path, data: &[u8]) -> Result<()> {
    let temp = path.with_extension(format!(
        "{}.{}.tmp",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    let mut file = private_file(&temp)?;
    file.set_len(0)?;
    file.write_all(data)?;
    file.sync_all()?;
    fs::rename(temp, path)?;
    File::open(path.parent().context("no spool parent")?)?.sync_all()?;
    Ok(())
}
impl Delivery {
    fn prepare(&self) -> Result<()> {
        fs::create_dir_all(&self.spool)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&self.spool, fs::Permissions::from_mode(0o700))?;
        }
        Ok(())
    }
    fn lock(&self) -> Result<File> {
        self.prepare()?;
        let lock = private_file(&self.spool.join(".lock"))?;
        lock.try_lock_exclusive()
            .context("another hook is delivering; queued runs can be retried with flush")?;
        Ok(lock)
    }
    fn pending(&self, id: &str) -> PathBuf {
        self.spool.join(format!("{id}.json"))
    }
    pub fn enqueue(&self, run: &PromptRun) -> Result<bool> {
        ensure!(
            run.run_id.len() == 32 && run.run_id.chars().all(|c| c.is_ascii_hexdigit()),
            "invalid run id"
        );
        self.prepare()?;
        if !self.spool.join(format!("{}.done", run.run_id)).exists() {
            atomic_write(&self.pending(&run.run_id), &serde_json::to_vec(run)?)?;
            return Ok(true);
        }
        Ok(false)
    }
    pub async fn submit(&self, run: &PromptRun) -> Result<usize> {
        self.enqueue(run)?;
        let _lock = self.lock()?;
        self.flush_locked().await
    }
    pub async fn flush(&self) -> Result<usize> {
        self.prepare()?;
        let file = private_file(&self.spool.join(".lock"))?;
        // Only explicit flushes and detached delivery processes wait on this lock.
        let _lock = tokio::task::spawn_blocking(move || {
            FileExt::lock_exclusive(&file)?;
            Ok::<_, std::io::Error>(file)
        })
        .await??;
        self.flush_locked().await
    }
    async fn flush_locked(&self) -> Result<usize> {
        let url = reqwest::Url::parse(&self.server_url)?;
        let local = url.host_str().is_some_and(|h| {
            h == "localhost" || h.parse::<std::net::IpAddr>().is_ok_and(|i| i.is_loopback())
        });
        ensure!(
            url.scheme() == "https" || (url.scheme() == "http" && local),
            "ingestion requires HTTPS except loopback"
        );
        ensure!(
            url.username().is_empty() && url.password().is_none() && url.query().is_none(),
            "credentials must be sent via INGEST_TOKEN"
        );
        let http = reqwest::Client::builder()
            .timeout(self.timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        let mut pending: Vec<_> = fs::read_dir(&self.spool)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|s| s == "json"))
            .collect();
        pending.sort();
        let mut delivered = 0;
        for path in pending {
            let run: PromptRun = serde_json::from_slice(&fs::read(&path)?)?;
            ensure!(
                run.run_id.len() == 32
                    && run.run_id.bytes().all(|c| c.is_ascii_hexdigit())
                    && path == self.pending(&run.run_id),
                "invalid pending run"
            );
            let mut receipt = None;
            for attempt in 0..3 {
                let mut request = http
                    .post(format!(
                        "{}/api/v1/prompt-runs",
                        self.server_url.trim_end_matches('/')
                    ))
                    .json(&run);
                if let Some(token) = &self.token {
                    request = request.bearer_auth(token);
                }
                match request.send().await {
                    Ok(r) if r.status().is_success() => {
                        let status = r.status().as_u16();
                        let ack: serde_json::Value = r
                            .json()
                            .await
                            .context("invalid ingestion acknowledgement")?;
                        ensure!(
                            ack["run_id"] == run.run_id
                                && ack["message_id"].as_str().is_some_and(|s| !s.is_empty()),
                            "ingestion acknowledgement mismatch"
                        );
                        receipt = Some(
                            serde_json::json!({"http_status":status,"run_id":run.run_id,"message_id":ack["message_id"],"conversation_id":ack["conversation_id"],"writer_agent_id":ack["writer_agent_id"]}),
                        );
                        break;
                    }
                    Ok(r) if r.status().is_client_error() && r.status().as_u16() != 429 => {
                        anyhow::bail!(
                            "ingestion rejected: HTTP {}; run remains queued",
                            r.status().as_u16()
                        )
                    }
                    _ => {
                        if attempt < 2 {
                            tokio::time::sleep(Duration::from_millis(100 << attempt)).await;
                        }
                    }
                }
            }
            let receipt =
                receipt.context("delivery unavailable; run remains queued (use flush)")?;
            atomic_write(&path.with_extension("done"), &serde_json::to_vec(&receipt)?)?;
            fs::remove_file(path)?;
            delivered += 1;
        }
        Ok(delivered)
    }
}

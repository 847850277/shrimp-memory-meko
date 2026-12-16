use anyhow::{Context, Result, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    time::Duration,
};

#[derive(Clone)]
pub struct Config {
    pub meko_url: String,
    pub meko_key: String,
    pub datapack: String,
    pub projects: BTreeMap<String, String>,
    pub writer: String,
    pub ingest_token: Option<String>,
    pub demo_project: Option<String>,
    pub demo_token: Option<String>,
    pub auto_promote: BTreeSet<String>,
    pub listen: String,
    pub timeout: Duration,
    pub retry_base: Duration,
    pub poll: Duration,
    pub window: usize,
    pub overlap: usize,
    pub llm: LlmConfig,
}
#[derive(Clone)]
pub struct LlmConfig {
    pub backend: String,
    pub url: String,
    pub key: String,
    pub model: String,
    pub rpm: u32,
    pub concurrency: usize,
}
fn var(name: &str, default: &str) -> String {
    env::var(name).unwrap_or_else(|_| default.into())
}
fn number<T: std::str::FromStr>(name: &str, default: &str) -> Result<T> {
    var(name, default)
        .parse()
        .map_err(|_| anyhow::anyhow!("invalid {name}"))
}
impl Config {
    pub fn from_env() -> Result<Self> {
        let config = Self {
            meko_url: var("MEKO_MCP_URL", "https://mcp.mekodata.ai/mcp"),
            meko_key: env::var("MEKO_API_KEY").context("MEKO_API_KEY is required")?,
            datapack: env::var("MEKO_DATAPACK_ID").context("MEKO_DATAPACK_ID is required")?,
            projects: serde_json::from_str(&var("MEKO_PROJECT_DATAPACKS", "{}"))
                .context("invalid MEKO_PROJECT_DATAPACKS")?,
            writer: var("MEKO_WRITER_AGENT_ID", "shrimp-collector"),
            ingest_token: env::var("INGEST_TOKEN").ok().filter(|s| !s.is_empty()),
            demo_project: env::var("MEKO_DEMO_PROJECT").ok(),
            demo_token: env::var("DEMO_INGEST_TOKEN").ok(),
            auto_promote: serde_json::from_str(&var("MEKO_AUTO_PROMOTE_PROJECTS", "[]"))
                .context("invalid promotion allowlist")?,
            listen: var("SHRIMP_LISTEN", "127.0.0.1:8090"),
            timeout: Duration::from_secs(number("MEKO_TIMEOUT_SECONDS", "30")?),
            retry_base: Duration::from_millis(250),
            poll: Duration::from_secs(number("WORKER_INTERVAL_SECONDS", "60")?),
            window: number("DISTILL_WINDOW", "12")?,
            overlap: number("DISTILL_OVERLAP", "3")?,
            llm: LlmConfig {
                backend: var("LLM_BACKEND", "disabled"),
                url: var("LLM_URL", ""),
                key: var("LLM_API_KEY", ""),
                model: var("LLM_MODEL", ""),
                rpm: number("LLM_RPM", "30")?,
                concurrency: number("LLM_CONCURRENCY", "2")?,
            },
        };
        config.validate()?;
        Ok(config)
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.meko_key.trim().is_empty() && !self.datapack.trim().is_empty(),
            "Meko credentials and datapack must be nonempty"
        );
        ensure!(!self.writer.trim().is_empty(), "writer must be nonempty");
        ensure!(
            self.window > 0 && self.overlap < self.window && self.window <= 100,
            "invalid window/overlap"
        );
        ensure!(
            !self.poll.is_zero() && !self.timeout.is_zero(),
            "intervals must be positive"
        );
        ensure!(
            self.llm.rpm > 0 && self.llm.concurrency > 0,
            "LLM limits must be positive"
        );
        ensure!(
            ["disabled", "openai", "vertex", "aiping"].contains(&self.llm.backend.as_str()),
            "unknown LLM_BACKEND"
        );
        if self.llm.backend != "disabled" {
            validate_url(&self.llm.url)?;
            ensure!(!self.llm.model.is_empty(), "LLM_MODEL is required");
        }
        ensure!(
            self.projects
                .iter()
                .all(|(k, v)| !k.trim().is_empty() && !v.trim().is_empty()),
            "empty datapack mapping"
        );
        ensure!(
            self.demo_project.is_some() == self.demo_token.is_some(),
            "demo routing requires both project and separate token"
        );
        if let (Some(project), Some(token)) = (&self.demo_project, &self.demo_token) {
            ensure!(
                self.ingest_token
                    .as_ref()
                    .is_some_and(|t| t.len() >= 32 && t != token)
                    && token.len() >= 32,
                "separate private and demo tokens of at least 32 bytes required"
            );
            let pack = self
                .projects
                .get(project)
                .context("explicit demo mapping required")?;
            ensure!(
                pack != &self.datapack
                    && self.projects.values().filter(|v| *v == pack).count() == 1,
                "demo datapack must be isolated"
            );
        }
        ensure!(
            self.auto_promote
                .iter()
                .all(|p| !p.trim().is_empty() && !p.contains('*')),
            "only explicit projects can be promoted"
        );
        validate_url(&self.meko_url)?;
        let listen: std::net::SocketAddr = self.listen.parse().context("invalid SHRIMP_LISTEN")?;
        ensure!(
            listen.ip().is_loopback() || self.ingest_token.is_some(),
            "non-loopback listener requires INGEST_TOKEN (also protects reads)"
        );
        Ok(())
    }
    pub fn datapack_for(&self, project: &str) -> &str {
        self.projects
            .get(project)
            .map(String::as_str)
            .unwrap_or(&self.datapack)
    }
    pub fn datapacks(&self) -> Vec<String> {
        let mut all = vec![self.datapack.clone()];
        all.extend(self.projects.values().cloned());
        all.sort();
        all.dedup();
        all
    }
}
pub fn validate_url(raw: &str) -> Result<()> {
    let u = reqwest::Url::parse(raw).context("invalid endpoint URL")?;
    ensure!(
        u.username().is_empty() && u.password().is_none() && u.query().is_none(),
        "endpoint must not contain credentials or query parameters"
    );
    let local = u.host_str().is_some_and(|h| {
        h == "localhost"
            || h.parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    });
    ensure!(
        u.scheme() == "https" || (u.scheme() == "http" && local),
        "HTTPS required except loopback"
    );
    Ok(())
}

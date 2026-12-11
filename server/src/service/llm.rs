//! Port of the original shared request gate and OpenAI/Vertex/AI Ping adapters.
use crate::config::LlmConfig;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio::{
    sync::{Mutex, Semaphore},
    time::Instant,
};
struct Gate {
    slots: Semaphore,
    next: Mutex<Instant>,
    interval: Duration,
    rpm: u32,
    concurrency: usize,
}
impl Gate {
    async fn pace(&self) {
        let mut next = self.next.lock().await;
        let at = (*next).max(Instant::now());
        *next = at + self.interval;
        drop(next);
        tokio::time::sleep_until(at).await;
    }
}
static GATE: OnceLock<Arc<Gate>> = OnceLock::new();
pub struct Llm {
    config: LlmConfig,
    http: reqwest::Client,
    gate: Arc<Gate>,
}
impl Llm {
    pub fn new(config: LlmConfig) -> Result<Self> {
        ensure!(
            config.rpm > 0 && config.concurrency > 0,
            "LLM limits must be positive"
        );
        let gate = GATE
            .get_or_init(|| {
                Arc::new(Gate {
                    slots: Semaphore::new(config.concurrency),
                    next: Mutex::new(Instant::now()),
                    interval: Duration::from_nanos(60_000_000_000_u64.div_ceil(config.rpm as u64)),
                    rpm: config.rpm,
                    concurrency: config.concurrency,
                })
            })
            .clone();
        ensure!(
            gate.rpm == config.rpm && gate.concurrency == config.concurrency,
            "all LLM clients must share process limits"
        );
        Ok(Self {
            config,
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(120))
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
            gate,
        })
    }
    pub fn enabled(&self) -> bool {
        self.config.backend != "disabled"
    }
    pub async fn complete(&self, task: &str, prompt: &str, input: Value) -> Result<Value> {
        ensure!(self.enabled(), "LLM disabled; raw runs remain unprocessed");
        let _permit = self.gate.slots.acquire().await?;
        let mut body = json!({"model":self.config.model,"messages":[{"role":"system","content":prompt},{"role":"user","content":serde_json::to_string(&json!({"task":task,"input":input}))?}],"max_tokens":12000,"temperature":0.1,"stream":false});
        if self.config.backend == "aiping" {
            body["enable_thinking"] = false.into();
        }
        for attempt in 0..3u32 {
            self.gate.pace().await;
            let mut request = self.http.post(&self.config.url).json(&body);
            if !self.config.key.is_empty() {
                let mut key = reqwest::header::HeaderValue::from_str(&self.config.key)
                    .context("invalid LLM key header")?;
                key.set_sensitive(true);
                if self.config.backend == "vertex" {
                    request = request.header("x-goog-api-key", key);
                } else {
                    request = request.bearer_auth(&self.config.key);
                }
            }
            let response = request.send().await;
            match response {
                Ok(r) if r.status().is_success() => {
                    let v: Value = r.json().await.context("invalid LLM JSON envelope")?;
                    ensure!(
                        v["choices"][0]["finish_reason"] != "length",
                        "LLM output truncated; no checkpoint"
                    );
                    let text = v["choices"][0]["message"]["content"]
                        .as_str()
                        .context("missing LLM content")?;
                    let text = text
                        .trim()
                        .strip_prefix("```json")
                        .or_else(|| text.trim().strip_prefix("```"))
                        .unwrap_or(text.trim())
                        .trim()
                        .trim_end_matches("```")
                        .trim();
                    return serde_json::from_str(text)
                        .context("invalid structured LLM output; no checkpoint");
                }
                Ok(r) if r.status().as_u16() == 429 || r.status().is_server_error() => {
                    let delay = r
                        .headers()
                        .get("retry-after")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|s| s.parse::<u64>().ok())
                        .map(|s| Duration::from_secs(s.min(60)))
                        .unwrap_or(Duration::from_millis(250 * (1 << attempt)));
                    let mut next = self.gate.next.lock().await;
                    *next = (*next).max(Instant::now() + delay);
                }
                Ok(r) => anyhow::bail!(
                    "LLM rejected request: HTTP {} (body omitted)",
                    r.status().as_u16()
                ),
                Err(_) => tokio::time::sleep(Duration::from_millis(250 * (1 << attempt))).await,
            }
        }
        anyhow::bail!("LLM unavailable after bounded retries")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    #[tokio::test(start_paused = true)]
    async fn shared_gate_limits_concurrency_and_spaces_requests() {
        let gate = Arc::new(Gate {
            slots: Semaphore::new(2),
            next: Mutex::new(Instant::now()),
            interval: Duration::from_secs(2),
            rpm: 30,
            concurrency: 2,
        });
        let active = Arc::new(AtomicUsize::new(0));
        let maximum = Arc::new(AtomicUsize::new(0));
        let times = Arc::new(Mutex::new(Vec::new()));
        let mut tasks = Vec::new();
        for _ in 0..6 {
            let (gate, active, maximum, times) =
                (gate.clone(), active.clone(), maximum.clone(), times.clone());
            tasks.push(tokio::spawn(async move {
                let _permit = gate.slots.acquire().await.unwrap();
                gate.pace().await;
                let n = active.fetch_add(1, Ordering::SeqCst) + 1;
                maximum.fetch_max(n, Ordering::SeqCst);
                times.lock().await.push(Instant::now());
                tokio::time::sleep(Duration::from_secs(5)).await;
                active.fetch_sub(1, Ordering::SeqCst);
            }));
        }
        for task in tasks {
            task.await.unwrap();
        }
        assert_eq!(maximum.load(Ordering::SeqCst), 2);
        let times = times.lock().await;
        assert_eq!(times.len(), 6);
        assert!(
            times
                .windows(2)
                .all(|w| w[1] - w[0] >= Duration::from_secs(2))
        );
    }
}

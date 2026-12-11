use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub const CARD_MARKER: &str = "[SHRIMP_CARD v1]\n";
pub const INDEX_MARKER: &str = "[SHRIMP_TOPIC_INDEX v1]\n";
pub const RUN_MARKER: &str = "[SHRIMP_RUN v1]\n";
pub const STATE_MARKER: &str = "[SHRIMP_STATE v1]\n";
pub fn key(parts: &[&str]) -> String {
    let mut h = Sha256::new();
    for p in parts {
        h.update((p.len() as u64).to_be_bytes());
        h.update(p.as_bytes());
    }
    format!("{:x}", h.finalize())[..32].into()
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PromptRun {
    pub run_id: String,
    pub project: String,
    pub session_id: String,
    pub source_client: String,
    pub request: String,
    pub response: String,
    pub captured_at: DateTime<Utc>,
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub metadata: Value,
}
impl PromptRun {
    pub fn validate(&self) -> Result<()> {
        for v in [&self.run_id, &self.project, &self.session_id] {
            ensure!(
                !v.trim().is_empty() && v.len() <= 256,
                "invalid run identity"
            );
        }
        ensure!(
            ["codex", "claude-code", "antigravity"].contains(&self.source_client.as_str()),
            "unsupported source_client"
        );
        ensure!(
            !self.request.trim().is_empty() || !self.response.trim().is_empty(),
            "empty run"
        );
        ensure!(
            self.request.len() + self.response.len() <= 1_000_000,
            "run too large"
        );
        Ok(())
    }
    pub fn fingerprint(&self) -> String {
        key(&[&self.run_id, &self.project, &self.request, &self.response])
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceRef {
    pub conversation_id: String,
    pub message_id: String,
    pub writer_agent_id: String,
    pub run_id: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StoredRun {
    pub run: PromptRun,
    pub source: SourceRef,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Card {
    pub card_id: String,
    pub project: String,
    pub topic_key: String,
    pub topic_title: String,
    pub rev: u64,
    pub extract_batch_id: String,
    pub updated_at: DateTime<Utc>,
    pub sources: Vec<SourceRef>,
    pub writer_agent_id: String,
    pub title: String,
    pub body: String,
    #[serde(default)]
    pub applied_batches: Vec<String>,
}
impl Card {
    pub fn encode(&self) -> Result<String> {
        Ok(format!("{CARD_MARKER}{}", serde_json::to_string(self)?))
    }
    pub fn decode(text: &str) -> Result<Self> {
        let c: Self = serde_json::from_str(
            text.strip_prefix(CARD_MARKER)
                .ok_or_else(|| anyhow::anyhow!("not a Shrimp card"))?,
        )?;
        ensure!(
            !c.card_id.is_empty() && c.rev > 0 && !c.body.trim().is_empty(),
            "invalid Shrimp card"
        );
        Ok(c)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Memory {
    pub id: String,
    pub text: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StoredCard {
    pub memory_id: String,
    #[serde(flatten)]
    pub card: Card,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BatchPlan {
    pub batch_id: String,
    pub processed: BTreeMap<String, String>,
    pub writes: Vec<Card>,
    pub watermark: DateTime<Utc>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StateEvent {
    Plan {
        plan: BatchPlan,
    },
    Commit {
        batch_id: String,
        processed: BTreeMap<String, String>,
        watermark: DateTime<Utc>,
    },
    AddAttempt {
        card_id: String,
    },
}
#[derive(Default)]
pub struct WorkerState {
    pub processed: BTreeMap<String, String>,
    pub plans: BTreeMap<String, BatchPlan>,
    pub attempts: std::collections::BTreeSet<String>,
}
impl WorkerState {
    pub fn from_events(events: Vec<StateEvent>) -> Self {
        let mut s = Self::default();
        let mut committed = std::collections::BTreeSet::new();
        for e in events {
            match e {
                StateEvent::Plan { plan } => {
                    s.plans.insert(plan.batch_id.clone(), plan);
                }
                StateEvent::Commit {
                    batch_id,
                    processed,
                    ..
                } => {
                    s.processed.extend(processed);
                    committed.insert(batch_id);
                }
                StateEvent::AddAttempt { card_id } => {
                    s.attempts.insert(card_id);
                }
            }
        }
        s.plans.retain(|id, _| !committed.contains(id));
        s
    }
}

pub mod capture;
pub mod delivery;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PromptRun {
    pub run_id: String,
    pub project: String,
    pub session_id: String,
    pub source_client: String,
    pub request: String,
    pub response: String,
    pub captured_at: DateTime<Utc>,
    pub duration_ms: Option<u64>,
    pub metadata: Value,
}
pub fn stable_id(parts: &[&str]) -> String {
    let mut h = Sha256::new();
    for p in parts {
        h.update((p.len() as u64).to_be_bytes());
        h.update(p.as_bytes());
    }
    format!("{:x}", h.finalize())[..32].into()
}

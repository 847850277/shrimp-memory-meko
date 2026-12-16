pub mod llm;
pub mod topics;
use crate::{domain::*, storage::meko::Store};
use anyhow::{Context, Result, ensure};
use chrono::Utc;
use llm::Llm;
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
use tokio::sync::{Mutex, Notify, watch};

pub struct Engine {
    pub store: Arc<Store>,
    pub llm: Llm,
    wake: Notify,
    queue: Mutex<BTreeMap<String, BTreeSet<String>>>,
    locks: Mutex<BTreeMap<String, Arc<Mutex<()>>>>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Extraction {
    #[serde(default)]
    selected_run_ids: Vec<String>,
    #[serde(default)]
    skip_run_ids: Vec<String>,
    #[serde(default)]
    title: String,
    #[serde(default)]
    body: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Decision {
    decision: String,
    #[serde(default)]
    target_card_id: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    body: Option<String>,
}
fn validate_body(title: &str, body: &str) -> Result<()> {
    ensure!(
        !title.trim().is_empty() && title.chars().count() <= 500,
        "invalid card title"
    );
    ensure!(
        !body.trim().is_empty() && body.chars().count() <= 9000,
        "invalid complete card body"
    );
    Ok(())
}
impl Engine {
    pub fn new(store: Arc<Store>) -> Result<Self> {
        Ok(Self {
            llm: Llm::new(store.config.llm.clone())?,
            store,
            wake: Notify::new(),
            queue: Mutex::new(BTreeMap::new()),
            locks: Mutex::new(BTreeMap::new()),
        })
    }
    pub async fn project_lock(&self, project: &str) -> Arc<Mutex<()>> {
        self.locks
            .lock()
            .await
            .entry(project.into())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }
    async fn apply_plan(&self, project: &str, plan: &BatchPlan) -> Result<()> {
        for card in &plan.writes {
            // A persisted plan is replayed byte-for-byte. No second LLM decision after a crash.
            self.store.write_card(card).await?;
        }
        self.store
            .state_event(
                project,
                &format!("commit:{}", plan.batch_id),
                &StateEvent::Commit {
                    batch_id: plan.batch_id.clone(),
                    processed: plan.processed.clone(),
                    watermark: plan.watermark,
                },
            )
            .await
    }
    pub async fn distill_project(&self, project: &str) -> Result<usize> {
        let lock = self.project_lock(project).await;
        let _guard = lock.lock().await;
        let state = self.store.state(project).await?;
        let mut count = 0;
        for plan in state.plans.values() {
            self.apply_plan(project, plan).await?;
            count += plan.processed.len();
        }
        if !self.llm.enabled() {
            return Ok(count);
        }
        let mut state = self.store.state(project).await?;
        let runs = self.store.runs(project).await?;
        let pending: Vec<_> = runs
            .into_iter()
            .filter(|r| state.processed.get(&r.run.run_id) != Some(&r.run.fingerprint()))
            .collect();
        let step = self.store.config.window - self.store.config.overlap;
        for start in (0..pending.len()).step_by(step) {
            let window: Vec<_> = pending
                [start..pending.len().min(start + self.store.config.window)]
                .iter()
                .filter(|r| state.processed.get(&r.run.run_id) != Some(&r.run.fingerprint()))
                .collect();
            if window.is_empty() {
                continue;
            }
            let input = json!({"project":project,"source_documents":window.iter().map(|r|&r.run).collect::<Vec<_>>()});
            let extracted: Extraction = serde_json::from_value(
                self.llm
                    .complete(
                        "extract",
                        include_str!("../../../prompts/extract.md"),
                        input,
                    )
                    .await?,
            )
            .context("invalid extraction schema")?;
            let selected: BTreeSet<_> = extracted.selected_run_ids.iter().cloned().collect();
            let skipped: BTreeSet<_> = extracted.skip_run_ids.iter().cloned().collect();
            ensure!(
                selected.len() == extracted.selected_run_ids.len()
                    && skipped.len() == extracted.skip_run_ids.len()
                    && selected.is_disjoint(&skipped),
                "duplicate or conflicting source selection"
            );
            let allowed: BTreeSet<_> = window.iter().map(|r| r.run.run_id.clone()).collect();
            ensure!(
                selected.is_subset(&allowed) && skipped.is_subset(&allowed),
                "LLM selected unknown evidence"
            );
            let used: BTreeSet<_> = selected.union(&skipped).cloned().collect();
            if used.is_empty() {
                continue;
            }
            let processed: BTreeMap<_, _> = window
                .iter()
                .filter(|r| used.contains(&r.run.run_id))
                .map(|r| (r.run.run_id.clone(), r.run.fingerprint()))
                .collect();
            let batch_id = key(&["extract-v1", project, &serde_json::to_string(&processed)?]);
            let mut writes = Vec::new();
            if !selected.is_empty() {
                validate_body(&extracted.title, &extracted.body)?;
                let cards = self.store.cards(project).await?;
                let decision:Decision=serde_json::from_value(self.llm.complete("dedup",include_str!("../../../prompts/dedup.md"),json!({"project":project,"candidate":{"title":extracted.title,"body":extracted.body},"selected_sources":window.iter().filter(|r|selected.contains(&r.run.run_id)).map(|r|&r.run).collect::<Vec<_>>(),"existing_cards":cards})).await?).context("invalid dedup schema")?;
                let mut card = match decision.decision.as_str() {
                    "create" => {
                        ensure!(
                            decision.target_card_id.is_none(),
                            "create must not target existing card"
                        );
                        Card {
                            card_id: key(&[project, &batch_id]),
                            project: project.into(),
                            topic_key: String::new(),
                            topic_title: String::new(),
                            rev: 1,
                            extract_batch_id: batch_id.clone(),
                            updated_at: Utc::now(),
                            sources: Vec::new(),
                            writer_agent_id: self.store.config.writer.clone(),
                            title: decision.title.unwrap_or(extracted.title),
                            body: decision.body.unwrap_or(extracted.body),
                            applied_batches: Vec::new(),
                        }
                    }
                    "merge" | "update_memory" => {
                        let id = decision.target_card_id.context("missing target card")?;
                        let mut card = cards
                            .into_iter()
                            .find(|c| c.card.card_id == id)
                            .context("target is not a managed card in this project")?
                            .card;
                        if decision.decision == "update_memory" {
                            card.title = decision.title.unwrap_or(card.title);
                            card.body = decision
                                .body
                                .context("update_memory requires complete replacement body")?;
                        }
                        card.rev += 1;
                        card.updated_at = Utc::now();
                        card.extract_batch_id = batch_id.clone();
                        card
                    }
                    "skip" => {
                        // Explicit noise judgement consumes evidence but never mutates a memory.
                        let plan = BatchPlan {
                            batch_id: batch_id.clone(),
                            processed: processed.clone(),
                            writes,
                            watermark: Utc::now(),
                        };
                        self.store
                            .state_event(
                                project,
                                &format!("plan:{batch_id}"),
                                &StateEvent::Plan { plan: plan.clone() },
                            )
                            .await?;
                        self.apply_plan(project, &plan).await?;
                        count += processed.len();
                        state.processed.extend(processed);
                        continue;
                    }
                    _ => anyhow::bail!("unknown dedup decision"),
                };
                validate_body(&card.title, &card.body)?;
                for r in &window {
                    if selected.contains(&r.run.run_id) && !card.sources.contains(&r.source) {
                        card.sources.push(r.source.clone());
                    }
                }
                if !card.applied_batches.contains(&batch_id) {
                    card.applied_batches.push(batch_id.clone());
                }
                writes.push(card);
            }
            let plan = BatchPlan {
                batch_id: batch_id.clone(),
                processed: processed.clone(),
                writes,
                watermark: Utc::now(),
            };
            self.store
                .state_event(
                    project,
                    &format!("plan:{batch_id}"),
                    &StateEvent::Plan { plan: plan.clone() },
                )
                .await?;
            self.apply_plan(project, &plan).await?;
            count += processed.len();
            state.processed.extend(processed);
        }
        Ok(count)
    }
    pub async fn enqueue(&self, project: &str, id: &str) {
        self.queue
            .lock()
            .await
            .entry(project.into())
            .or_default()
            .insert(id.into());
        self.wake.notify_one();
    }
    async fn process(&self, project: &str, expected: &BTreeSet<String>) -> Result<()> {
        let count = self.distill_project(project).await?;
        if !self.llm.enabled() {
            return Ok(());
        }
        let topics = self.topic_project(project, false).await?;
        let mut promoted = 0;
        if self.store.config.auto_promote.contains(project) {
            let shared = self.store.promoted(project).await?;
            for item in self.store.cards(project).await? {
                let c = item.card;
                let (_, text) = crate::storage::meko::publish::publication(&c)?;
                if !shared.iter().any(|m| m.text == text) {
                    self.store.publish(project, &c.card_id, c.rev).await?;
                    promoted += 1;
                }
            }
        }
        if count + topics + promoted > 0 {
            tracing::info!(
                processed = count,
                classified = topics,
                promoted,
                "Meko worker pass"
            );
        }
        if !expected.is_empty() {
            let state = self.store.state(project).await?;
            ensure!(
                expected.iter().all(|id| state.processed.contains_key(id)),
                "new turn not yet visible or deferred"
            );
        }
        Ok(())
    }
    pub async fn run_workers(self: Arc<Self>, mut shutdown: watch::Receiver<bool>) {
        let mut interval = tokio::time::interval(self.store.config.poll);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            let scan = tokio::select! {
                _=interval.tick()=>true,
                _=self.wake.notified()=>false,
                _=shutdown.changed()=>return,
            };
            let mut jobs = std::mem::take(&mut *self.queue.lock().await);
            if scan {
                match self.store.projects().await {
                    Ok(projects) => {
                        for project in projects {
                            jobs.entry(project).or_default();
                        }
                    }
                    Err(error) => tracing::warn!(%error,"project discovery deferred"),
                }
            }
            // Meko accepts a turn before its trace is searchable. Retry the affected project
            // only. A slow periodic scan recovers pending work across process restarts.
            for (project, expected) in jobs {
                if *shutdown.borrow() {
                    return;
                }
                let retries = if expected.is_empty() { 0 } else { 3 };
                for attempt in 0..=retries {
                    if attempt > 0 {
                        tokio::select! {
                            _=tokio::time::sleep(self.store.config.retry_base*(16<<attempt))=>{},
                            _=shutdown.changed()=>return,
                        };
                    }
                    match self.process(&project, &expected).await {
                        Ok(()) => break,
                        Err(error) => {
                            tracing::warn!(attempt,%error,"worker deferred; evidence retained")
                        }
                    }
                }
            }
        }
    }
}

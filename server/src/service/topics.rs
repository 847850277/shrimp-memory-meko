use super::Engine;
use crate::domain::*;
use anyhow::{Result, ensure};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Assignment {
    card_id: String,
    topic_key: String,
    topic_title: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Assignments {
    assignments: Vec<Assignment>,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Topic {
    topic_key: String,
    topic_title: String,
    card_ids: Vec<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Topics {
    topics: Vec<Topic>,
}
fn valid_topic(key: &str, title: &str) -> bool {
    !key.is_empty()
        && key.len() <= 96
        && key
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !key.starts_with('-')
        && !key.ends_with('-')
        && !key.contains("--")
        && !title.trim().is_empty()
        && title.chars().count() <= 255
}
pub(crate) fn signature(cards: &[StoredCard]) -> Result<String> {
    let sorted: BTreeMap<_, _> = cards.iter().map(|c| (&c.card.card_id, &c.card)).collect();
    Ok(key(&[&serde_json::to_string(&sorted)?]))
}
impl Engine {
    pub async fn topic_project(&self, project: &str, all: bool) -> Result<usize> {
        if !self.llm.enabled() {
            return Ok(0);
        }
        let lock = self.project_lock(project).await;
        let _guard = lock.lock().await;
        // An interrupted distillation must finish before topics can revise its cards.
        for plan in self.store.state(project).await?.plans.values() {
            self.apply_plan(project, plan).await?;
        }
        let mut cards = self.store.cards(project).await?;
        if cards.is_empty() {
            return Ok(0);
        }
        cards.sort_by(|a, b| a.card.card_id.cmp(&b.card.card_id));
        let before = signature(&cards)?;
        let index_id = key(&["topic-index", project, &self.store.config.writer]);
        let mut existing_index = None;
        for m in self.store.memories(project).await? {
            if let Some(body) = m.text.strip_prefix(INDEX_MARKER) {
                let v: serde_json::Value = serde_json::from_str(body)?;
                if v["card_id"] == index_id
                    && v["project"] == project
                    && v["writer_agent_id"] == self.store.config.writer
                {
                    existing_index = Some(v);
                }
            }
        }
        if !all
            && existing_index
                .as_ref()
                .is_some_and(|v| v["signature"] == before)
        {
            return Ok(0);
        }
        let targets: Vec<_> = cards
            .iter()
            .filter(|c| all || c.card.topic_key.is_empty())
            .collect();
        if !targets.is_empty() {
            let valid: BTreeSet<_> = targets.iter().map(|c| c.card.card_id.clone()).collect();
            let assignments: Assignments = serde_json::from_value(
                self.llm
                    .complete(
                        "topic_refine",
                        include_str!("../../../prompts/topic-refine.md"),
                        json!({"cards":targets,"existing_index":existing_index}),
                    )
                    .await?,
            )?;
            let mut seen = BTreeSet::new();
            for a in assignments.assignments {
                ensure!(
                    valid.contains(&a.card_id)
                        && seen.insert(a.card_id.clone())
                        && valid_topic(&a.topic_key, &a.topic_title),
                    "invalid topic assignment"
                );
                let c = cards
                    .iter_mut()
                    .find(|c| c.card.card_id == a.card_id)
                    .expect("validated id");
                c.card.topic_key = a.topic_key;
                c.card.topic_title = a.topic_title;
            }
            ensure!(seen == valid, "topic refinement omitted cards");
        }
        let consolidated: Topics = serde_json::from_value(
            self.llm
                .complete(
                    "topic_consolidate",
                    include_str!("../../../prompts/topic-consolidate.md"),
                    json!({"cards":cards}),
                )
                .await?,
        )?;
        let valid: BTreeSet<_> = cards.iter().map(|c| c.card.card_id.clone()).collect();
        let mut seen = BTreeSet::new();
        let mut keys = BTreeSet::new();
        for topic in &consolidated.topics {
            ensure!(
                valid_topic(&topic.topic_key, &topic.topic_title)
                    && keys.insert(topic.topic_key.clone())
                    && !topic.card_ids.is_empty(),
                "invalid topic catalog"
            );
            for id in &topic.card_ids {
                ensure!(
                    valid.contains(id) && seen.insert(id.clone()),
                    "duplicate/foreign topic card"
                );
                let card = cards
                    .iter_mut()
                    .find(|c| c.card.card_id == *id)
                    .expect("validated id");
                card.card.topic_key = topic.topic_key.clone();
                card.card.topic_title = topic.topic_title.clone();
            }
        }
        ensure!(seen == valid, "topic consolidation omitted cards");
        let after = signature(&cards)?;
        if before == after
            && existing_index
                .as_ref()
                .is_some_and(|v| v["signature"] == after)
        {
            return Ok(0);
        }
        let plan = BatchPlan {
            batch_id: key(&["topic-plan", project, &before, &after]),
            processed: BTreeMap::new(),
            writes: cards.iter().map(|c| c.card.clone()).collect(),
            watermark: cards
                .iter()
                .map(|c| c.card.updated_at)
                .max()
                .expect("nonempty cards"),
        };
        self.store
            .state_event(
                project,
                &format!("plan:{}", plan.batch_id),
                &StateEvent::Plan { plan: plan.clone() },
            )
            .await?;
        self.apply_plan(project, &plan).await?;
        let index = json!({"card_id":index_id,"project":project,"writer_agent_id":self.store.config.writer,"updated_at":Utc::now(),"signature":after,"topics":consolidated.topics});
        self.store
            .upsert_text(
                project,
                &index_id,
                &format!("{INDEX_MARKER}{}", serde_json::to_string(&index)?),
            )
            .await?;
        Ok(cards.len())
    }
}

//! Explicit, reviewed publication. The worker never promotes a live working memory.
use super::{Store, memory};
use crate::domain::*;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

pub fn publication(card: &Card) -> Result<(String, String)> {
    let id = key(&["publication-v1", &card.encode()?]);
    let mut body = serde_json::to_value(card)?;
    body["publication_id"] = id.clone().into();
    Ok((id, format!("{CARD_MARKER}{body}")))
}

impl Store {
    pub async fn promoted(&self, project: &str) -> Result<Vec<Memory>> {
        self.memory_scan(project, true, &self.config.writer).await
    }

    pub async fn publish(&self, project: &str, card_id: &str, rev: u64) -> Result<String> {
        let card = self
            .cards(project)
            .await?
            .into_iter()
            .find(|c| c.card.card_id == card_id && c.card.rev == rev)
            .context("no working card with the reviewed project, id and revision")?
            .card;
        ensure!(
            !card.topic_key.is_empty() && !card.sources.is_empty(),
            "verify topics and evidence before publishing"
        );
        let (publication_id, text) = publication(&card)?;
        if let Some(found) = self
            .promoted(project)
            .await?
            .into_iter()
            .find(|m| m.text == text)
        {
            return Ok(found.id);
        }
        // memory_promote evicts the original. Only the separately keyed copy may be moved.
        let id = self.upsert_text(project, &publication_id, &text).await?;
        ensure!(
            self.get_memory(project, &id).await?.text == text,
            "publication copy mismatch"
        );
        let mut args = self.args(project, &self.trace(project));
        args["memory_ids"] = json!([id]);
        let promotion = self.client.call("memory_promote", args, false).await;
        // Lost promotion responses are reconciled by content, never by creating another copy.
        for i in 0..6 {
            if let Some(found) = self
                .promoted(project)
                .await?
                .into_iter()
                .find(|m| m.text == text)
            {
                return Ok(found.id);
            }
            tokio::time::sleep(self.config.retry_base * (1 << i.min(4))).await;
        }
        promotion?;
        anyhow::bail!("promoted copy not yet visible; inspect promoted memories")
    }

    /// Exercise all three discovery paths as a different client and resolve every evidence ID.
    pub async fn recall(
        &self,
        project: &str,
        reader: &str,
        query: &str,
        card_id: &str,
    ) -> Result<Value> {
        ensure!(
            !reader.trim().is_empty() && reader != self.config.writer,
            "use a distinct reader"
        );
        let trace = key(&["recall", reader, project, query]);
        let mut args = self.args(project, &trace);
        args["agent_id"] = reader.into();
        let mut request = args.clone();
        request["query"] = query.into();
        request["limit"] = 10.into();
        let context = self
            .client
            .call("context_search", request.clone(), true)
            .await?;
        let search = self.client.call("memory_search", request, true).await?;
        let listed = self.memory_scan(project, false, reader).await?;
        let row = listed
            .iter()
            .find(|m| {
                Card::decode(&m.text).is_ok_and(|c| {
                    c.project == project
                        && c.writer_agent_id == self.config.writer
                        && c.card_id == card_id
                }) && super::managed_identity(&m.text).is_some_and(|(id, _, _)| id == card_id)
            })
            .context("card absent from reader listing")?;
        let card = Card::decode(&row.text)?;
        let hit = |v: &Value| {
            v.as_array().is_some_and(|rows| {
                rows.iter().any(|x| {
                    x["id"] == row.id || x["memory_id"] == row.id || x.to_string().contains(card_id)
                })
            })
        };
        ensure!(
            hit(&context["results"]["memory"]) || hit(&context["results"]["knowledge_base"]),
            "context_search missed card; allow time for indexing"
        );
        ensure!(hit(&search["results"]), "memory_search missed card");
        args["memory_id"] = row.id.clone().into();
        let readback = memory(&self.client.call("memory_get_by_id", args, true).await?)?;
        ensure!(
            readback.id == row.id && readback.text == row.text,
            "reader lookup differs from listing"
        );
        ensure!(!card.sources.is_empty(), "missing source references");
        for reference in &card.sources {
            let messages = self
                .messages(
                    project,
                    &reference.conversation_id,
                    &reference.writer_agent_id,
                )
                .await?;
            let message = messages
                .iter()
                .find(|m| {
                    super::string_id(m, &["message_id", "id"])
                        .is_ok_and(|id| id == reference.message_id)
                })
                .context("source message missing")?;
            let run: PromptRun = serde_json::from_str(
                message["input"]
                    .as_str()
                    .and_then(|s| s.strip_prefix(RUN_MARKER))
                    .context("missing raw run")?,
            )?;
            ensure!(
                run.project == project
                    && run.run_id == reference.run_id
                    && run.response == message["output"],
                "source run mismatch"
            );
        }
        let (_, published) = publication(&card)?;
        let shared = self
            .memory_scan(project, true, reader)
            .await?
            .iter()
            .any(|m| m.text == published);
        Ok(
            json!({"reader":reader,"context_search":true,"memory_search":true,"memory_get_all":true,"memory_get_by_id":true,"verified_sources":card.sources.len(),"shared":shared,"memory_id":row.id,"card":card}),
        )
    }
}

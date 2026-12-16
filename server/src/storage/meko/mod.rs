pub mod client;
pub mod probe;
pub mod publish;
use crate::{config::Config, domain::*};
use anyhow::{Context, Result, ensure};
use client::McpClient;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

pub struct Store {
    pub config: Config,
    pub client: Arc<McpClient>,
}
fn object(v: &Value) -> &Value {
    v.get("data").filter(|x| x.is_object()).unwrap_or(v)
}
fn rows<'a>(v: &'a Value, keys: &[&str]) -> Result<&'a Vec<Value>> {
    let v = object(v);
    if let Some(a) = v.as_array() {
        return Ok(a);
    }
    for k in keys {
        if let Some(a) = v.get(k).and_then(Value::as_array) {
            return Ok(a);
        }
    }
    anyhow::bail!("unrecognized Meko list response; run probe-meko")
}
fn string_id(v: &Value, keys: &[&str]) -> Result<String> {
    let v = object(v);
    for k in keys {
        if let Some(s) = v.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()) {
            return Ok(s.into());
        }
    }
    anyhow::bail!("Meko response omitted identifier; run probe-meko")
}
fn memory(v: &Value) -> Result<Memory> {
    let v = object(v);
    let v = v.get("memory").filter(|v| v.is_object()).unwrap_or(v);
    Ok(Memory {
        id: string_id(v, &["id", "memory_id"])?,
        text: v
            .get("memory")
            .or_else(|| v.get("text"))
            .or_else(|| v.get("data"))
            .and_then(Value::as_str)
            .context("missing memory text")?
            .into(),
    })
}
fn managed_identity(text: &str) -> Option<(String, String, String)> {
    let body = text
        .strip_prefix(CARD_MARKER)
        .or_else(|| text.strip_prefix(INDEX_MARKER))?;
    let v: Value = serde_json::from_str(body).ok()?;
    Some((
        v.get("publication_id")
            .unwrap_or(&v["card_id"])
            .as_str()?
            .into(),
        v["project"].as_str()?.into(),
        v["writer_agent_id"].as_str()?.into(),
    ))
}
// v3.2.4 lists the title and writer, but no metadata. Only consider our
// own titles, then check the full run and project on the message itself.
fn run_project(c: &Value, writer: &str) -> Option<String> {
    if c["agent_id"] != writer {
        return None;
    }
    if c["metadata"]["namespace"] == "shrimp-memory-meko" && c["metadata"]["kind"] == "runs" {
        return c["metadata"]["project"].as_str().map(str::to_owned);
    }
    let (project, client) = c["title"].as_str()?.rsplit_once(" / ")?;
    (!project.is_empty() && ["codex", "claude-code", "antigravity"].contains(&client))
        .then(|| project.to_owned())
}
impl Store {
    pub fn new(config: Config) -> Result<Self> {
        let client = Arc::new(McpClient::new(&config)?);
        Ok(Self { config, client })
    }
    pub fn args(&self, project: &str, conversation: &str) -> Value {
        json!({"datapack_id":self.config.datapack_for(project),"agent_id":self.config.writer,"conversation_id":conversation})
    }
    pub fn trace(&self, project: &str) -> String {
        key(&["shrimp-trace", project, &self.config.writer])
    }
    pub async fn conversation(
        &self,
        project: &str,
        session: &str,
        title: &str,
        metadata: Value,
    ) -> Result<String> {
        let v=self.client.call("conversation_create",json!({"agent_id":self.config.writer,"datapack_id":self.config.datapack_for(project),"session_id":session,"title":title,"metadata":metadata.to_string()}),true).await?;
        string_id(&v, &["conversation_id", "id"])
    }
    pub async fn state_conversation(&self, project: &str) -> Result<String> {
        self.conversation(
            project,
            &key(&["shrimp-state", project, &self.config.writer]),
            &format!("shrimp-worker-state:{project}"),
            json!({"namespace":"shrimp-memory-meko","kind":"worker-state","project":project}),
        )
        .await
    }
    pub async fn ingest(&self, run: &PromptRun) -> Result<SourceRef> {
        run.validate()?;
        let session = key(&[
            "shrimp-session",
            &run.project,
            &run.source_client,
            &run.session_id,
            &self.config.writer,
        ]);
        let conversation=self.conversation(&run.project,&session,&format!("{} / {}",run.project,run.source_client),json!({"namespace":"shrimp-memory-meko","kind":"runs","project":run.project,"source_client":run.source_client})).await?;
        let mut args = self.args(&run.project, &conversation);
        args["input"] = format!("{RUN_MARKER}{}", serde_json::to_string(run)?).into();
        args["output"] = run.response.clone().into();
        args["seed"] = run.run_id.clone().into();
        args["metadata"] = json!({"namespace":"shrimp-memory-meko","project":run.project,"run_id":run.run_id,"source_client":run.source_client,"duration_ms":run.duration_ms,"capture":run.metadata}).to_string().into();
        let v = self
            .client
            .call("conversation_add_message", args, true)
            .await?;
        Ok(SourceRef {
            conversation_id: conversation,
            message_id: string_id(&v, &["message_id", "trace_id", "id"])?,
            writer_agent_id: self.config.writer.clone(),
            run_id: run.run_id.clone(),
        })
    }
    pub async fn conversations_in(&self, datapack: &str) -> Result<Vec<Value>> {
        let mut all = Vec::new();
        let mut seen = BTreeSet::new();
        for _ in 0..10000 {
            let result=self.client.call("conversation_list",json!({"datapack_id":datapack,"agent_id":self.config.writer,"conversation_id":self.trace(datapack),"limit":100,"offset":all.len()}),true).await?;
            let batch = rows(&result, &["conversations", "results"])?;
            for v in batch {
                let id = string_id(v, &["conversation_id", "id"])?;
                ensure!(
                    seen.insert(id),
                    "conversation pagination shifted; retry later"
                );
                all.push(v.clone());
            }
            ensure!(
                !batch.is_empty() || object(&result)["has_more"] != true,
                "empty nonfinal conversation page"
            );
            if !object(&result)["has_more"]
                .as_bool()
                .unwrap_or(batch.len() == 100)
            {
                return Ok(all);
            }
        }
        anyhow::bail!("conversation pagination safety bound exceeded")
    }
    pub async fn projects(&self) -> Result<Vec<String>> {
        let mut names: BTreeSet<String> = self.config.projects.keys().cloned().collect();
        for pack in self.config.datapacks() {
            for c in self.conversations_in(&pack).await? {
                if let Some(p) = run_project(&c, &self.config.writer)
                    && self.config.datapack_for(&p) == pack
                {
                    names.insert(p);
                }
            }
        }
        Ok(names.into_iter().collect())
    }
    pub async fn messages(
        &self,
        project: &str,
        conversation: &str,
        writer: &str,
    ) -> Result<Vec<Value>> {
        let mut all = Vec::new();
        let mut seen = BTreeSet::new();
        for page in 0..10000 {
            let mut args = self.args(project, conversation);
            args["agent_id"] = writer.into();
            args["include_messages"] = true.into();
            args["limit"] = 100.into();
            args["offset"] = (page * 100).into();
            let result = self.client.call("conversation_get", args, true).await?;
            let result = object(&result);
            let result = result.get("conversation").unwrap_or(result);
            let batch = rows(result, &["messages"])?;
            for m in batch {
                let id = string_id(m, &["message_id", "trace_id", "id"])?;
                ensure!(seen.insert(id), "message pagination shifted; retry later");
                all.push(m.clone());
            }
            if batch.len() < 100 {
                if let Some(n) = result["message_count"].as_u64() {
                    ensure!(all.len() as u64 == n, "incomplete conversation readback");
                }
                return Ok(all);
            }
        }
        anyhow::bail!("message pagination safety bound exceeded")
    }
    pub async fn runs(&self, project: &str) -> Result<Vec<StoredRun>> {
        let mut runs = BTreeMap::new();
        for c in self
            .conversations_in(self.config.datapack_for(project))
            .await?
        {
            if run_project(&c, &self.config.writer).as_deref() != Some(project) {
                continue;
            }
            let conversation = string_id(&c, &["conversation_id", "id"])?;
            let writer = c["agent_id"].as_str().unwrap_or(&self.config.writer);
            for m in self.messages(project, &conversation, writer).await? {
                let Some(body) = m["input"].as_str().and_then(|s| s.strip_prefix(RUN_MARKER))
                else {
                    continue;
                };
                let run: PromptRun =
                    serde_json::from_str(body).context("malformed stored Shrimp run")?;
                ensure!(run.project == project, "stored run project mismatch");
                run.validate()?;
                ensure!(
                    m["output"] == run.response,
                    "run output differs from recorded evidence"
                );
                let source = SourceRef {
                    conversation_id: conversation.clone(),
                    message_id: string_id(&m, &["message_id", "trace_id", "id"])?,
                    writer_agent_id: writer.into(),
                    run_id: run.run_id.clone(),
                };
                runs.insert(run.run_id.clone(), StoredRun { run, source });
            }
        }
        let mut runs: Vec<_> = runs.into_values().collect();
        runs.sort_by(|a, b| {
            a.run
                .captured_at
                .cmp(&b.run.captured_at)
                .then(a.run.run_id.cmp(&b.run.run_id))
        });
        Ok(runs)
    }
    async fn memory_scan(
        &self,
        project: &str,
        promoted: bool,
        reader: &str,
    ) -> Result<Vec<Memory>> {
        let mut all = BTreeMap::new();
        for page in 1..=10000 {
            let mut args = self.args(project, &self.trace(project));
            args["agent_id"] = reader.into();
            if promoted {
                args["promoted"] = true.into();
            } else {
                args["mine"] = true.into();
            }
            args["page"] = page.into();
            args["page_size"] = 100.into();
            let result = self.client.call("memory_get_all", args, true).await?;
            let result = object(&result);
            let pages = result["total_pages"]
                .as_u64()
                .context("Meko pagination required: upgrade deployment or run probe-meko")?;
            let total = result["total"].as_u64().context("missing memory total")?;
            for v in rows(result, &["results", "memories", "promoted_memories"])? {
                let m = memory(v)?;
                all.insert(m.id.clone(), m);
            }
            if page >= pages {
                ensure!(
                    all.len() as u64 == total,
                    "memory pagination changed; retry later"
                );
                return Ok(all.into_values().collect());
            }
        }
        anyhow::bail!("memory pagination safety bound exceeded")
    }
    pub async fn memories(&self, project: &str) -> Result<Vec<Memory>> {
        // Automatic Meko extraction can change pages concurrently. Require two stable scans.
        let mut previous = self
            .memory_scan(project, false, &self.config.writer)
            .await?;
        for _ in 0..3 {
            let current = self
                .memory_scan(project, false, &self.config.writer)
                .await?;
            if previous
                .iter()
                .map(|m| (&m.id, &m.text))
                .eq(current.iter().map(|m| (&m.id, &m.text)))
            {
                return Ok(current);
            }
            previous = current;
        }
        anyhow::bail!("memory listing is changing; refusing an incomplete snapshot")
    }
    pub async fn cards(&self, project: &str) -> Result<Vec<StoredCard>> {
        let mut cards = Vec::new();
        let mut ids = BTreeSet::new();
        for m in self.memories(project).await? {
            if !m.text.starts_with(CARD_MARKER) {
                continue;
            }
            let card = Card::decode(&m.text)?;
            if card.project != project
                || card.writer_agent_id != self.config.writer
                || !managed_identity(&m.text).is_some_and(|(id, _, _)| id == card.card_id)
            {
                continue;
            }
            ensure!(
                ids.insert(card.card_id.clone()),
                "duplicate managed card identity; manual reconciliation required"
            );
            cards.push(StoredCard {
                memory_id: m.id,
                card,
            });
        }
        Ok(cards)
    }
    pub async fn get_memory(&self, project: &str, id: &str) -> Result<Memory> {
        let mut args = self.args(project, &self.trace(project));
        args["memory_id"] = id.into();
        memory(&self.client.call("memory_get_by_id", args, true).await?)
    }
    pub async fn state(&self, project: &str) -> Result<WorkerState> {
        let conversation = self.state_conversation(project).await?;
        let mut events = Vec::new();
        for m in self
            .messages(project, &conversation, &self.config.writer)
            .await?
        {
            if let Some(body) = m["input"]
                .as_str()
                .and_then(|s| s.strip_prefix(STATE_MARKER))
            {
                events.push(serde_json::from_str(body).context("malformed worker state")?);
            }
        }
        Ok(WorkerState::from_events(events))
    }
    pub async fn state_event(&self, project: &str, seed: &str, event: &StateEvent) -> Result<()> {
        let conversation = self.state_conversation(project).await?;
        let mut args = self.args(project, &conversation);
        args["input"] = format!("{STATE_MARKER}{}", serde_json::to_string(event)?).into();
        args["output"] =
            "Shrimp worker state; operational bookkeeping, not project knowledge.".into();
        args["seed"] = key(&[project, &self.config.writer, seed]).into();
        args["metadata"] =
            json!({"namespace":"shrimp-memory-meko","kind":"worker-state","project":project})
                .to_string()
                .into();
        let result = self
            .client
            .call("conversation_add_message", args.clone(), true)
            .await?;
        let id = string_id(&result, &["message_id", "id"])?;
        // Acceptance is asynchronous. The next irreversible step requires a visible journal entry.
        for i in 0..10 {
            for m in self
                .messages(project, &conversation, &self.config.writer)
                .await?
            {
                if string_id(&m, &["message_id", "id"])? == id {
                    ensure!(
                        m["input"] == args["input"],
                        "journal seed collision or changed event"
                    );
                    return Ok(());
                }
            }
            tokio::time::sleep(self.config.retry_base * (1 << i.min(4))).await;
        }
        anyhow::bail!("journal acknowledgement not yet visible; checkpoint withheld")
    }
    async fn find_managed(&self, project: &str, card_id: &str) -> Result<Option<Memory>> {
        let hits: Vec<_> = self
            .memories(project)
            .await?
            .into_iter()
            .filter(|m| {
                managed_identity(&m.text).is_some_and(|(id, p, w)| {
                    id == card_id && p == project && w == self.config.writer
                })
            })
            .collect();
        ensure!(
            hits.len() <= 1,
            "duplicate managed memory identity; manual reconciliation required"
        );
        Ok(hits.into_iter().next())
    }
    pub async fn upsert_text(&self, project: &str, card_id: &str, text: &str) -> Result<String> {
        ensure!(
            managed_identity(text)
                == Some((card_id.into(), project.into(), self.config.writer.clone())),
            "invalid managed memory identity"
        );
        if let Some(existing) = self.find_managed(project, card_id).await? {
            if existing.text != text {
                let mut args = self.args(project, &self.trace(project));
                args["memory_id"] = existing.id.clone().into();
                args["text"] = text.into();
                self.client.call("memory_update", args, true).await?;
                ensure!(
                    self.get_memory(project, &existing.id).await?.text == text,
                    "memory update readback mismatch; checkpoint withheld"
                );
            }
            return Ok(existing.id);
        }
        // Persist the attempt BEFORE a non-idempotent write. On uncertainty we only reconcile.
        // This deliberately sacrifices automatic availability when the remote outcome is unknown.
        let attempted = self.state(project).await?.attempts.contains(card_id);
        if !attempted {
            self.state_event(
                project,
                &format!("add-attempt:{card_id}"),
                &StateEvent::AddAttempt {
                    card_id: card_id.into(),
                },
            )
            .await?;
            let conversation = self.state_conversation(project).await?;
            let mut args = self.args(project, &conversation);
            args["text"] = text.into();
            args["metadata"] =
                json!({"namespace":"shrimp-memory-meko","card_id":card_id,"project":project})
                    .to_string()
                    .into();
            match self.client.call("memory_add", args, false).await {
                Ok(result) => {
                    if let Ok(list) = rows(&result, &["results", "memories"])
                        && let Some(row) = list.first()
                        && let Ok(id) = string_id(row, &["id", "memory_id"])
                        && self
                            .get_memory(project, &id)
                            .await
                            .is_ok_and(|m| m.text == text)
                    {
                        return Ok(id);
                    }
                }
                Err(e) => {
                    tracing::warn!(kind=?e.kind,"memory_add uncertain or rejected; reconciling before any further action");
                }
            }
        }
        for attempt in 0..3 {
            if let Some(found) = self.find_managed(project, card_id).await? {
                ensure!(
                    found.text == text,
                    "reconciled memory content differs; checkpoint withheld"
                );
                return Ok(found.id);
            }
            tokio::time::sleep(self.config.retry_base * (1 << attempt)).await;
        }
        anyhow::bail!(
            "ambiguous memory_add for managed identity {card_id}; attempt persisted, no blind retry; inspect Meko and retry after visibility recovers"
        )
    }
    pub async fn write_card(&self, card: &Card) -> Result<String> {
        self.upsert_text(&card.project, &card.card_id, &card.encode()?)
            .await
    }
    pub async fn source_run(&self, project: &str, id: &str) -> Result<Option<StoredRun>> {
        Ok(self
            .runs(project)
            .await?
            .into_iter()
            .find(|r| r.run.run_id == id))
    }
}

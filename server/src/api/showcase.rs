//! Offline public view. No MCP client, arbitrary upstream proxy, token, or write route.
use crate::{
    domain::*,
    service::topics::signature,
    storage::meko::{Store, publish::publication},
    web,
};
use anyhow::{Context, Result, ensure};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::get,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

#[derive(Serialize, Deserialize)]
pub struct Snapshot {
    pub project: String,
    pub generated_at: DateTime<Utc>,
    pub index_memory_id: String,
    pub topics: Vec<Value>,
    runs: BTreeMap<String, StoredRun>,
}

impl Snapshot {
    pub async fn export(store: &Store, project: &str, reader: &str) -> Result<Self> {
        let cards = store.cards(project).await?;
        ensure!(!cards.is_empty(), "no cards for export");
        let sig = signature(&cards)?;
        let index_id = key(&["topic-index", project, &store.config.writer]);
        let (index_memory_id, index) = store
            .memories(project)
            .await?
            .into_iter()
            .filter_map(|m| {
                Some((
                    m.id,
                    serde_json::from_str::<Value>(m.text.strip_prefix(INDEX_MARKER)?).ok()?,
                ))
            })
            .find(|(_, v)| {
                v["card_id"] == index_id
                    && v["project"] == project
                    && v["writer_agent_id"] == store.config.writer
                    && v["signature"] == sig
            })
            .context("missing or stale topic index; run topics first")?;
        let published = store.promoted(project).await?;
        let raw = store.runs(project).await?;
        let mut runs = BTreeMap::new();
        let mut seen = BTreeSet::new();
        let mut topics = Vec::new();
        for t in index["topics"].as_array().context("invalid topic index")? {
            let mut children = Vec::new();
            for id in t["card_ids"].as_array().context("missing card ids")? {
                let item = cards
                    .iter()
                    .find(|c| id == &c.card.card_id)
                    .context("unknown card in index")?;
                let c = &item.card;
                ensure!(
                    seen.insert(&c.card_id)
                        && t["topic_key"] == c.topic_key
                        && t["topic_title"] == c.topic_title
                        && !c.sources.is_empty(),
                    "invalid topic or evidence"
                );
                let (_, text) = publication(c)?;
                let shared = published
                    .iter()
                    .find(|m| m.text == text)
                    .context("review and publish every card before exporting the demo")?;
                let mut v = serde_json::to_value(item)?;
                v["shared_memory_id"] = shared.id.clone().into();
                let check = store.recall(project, reader, &c.title, &c.card_id).await?;
                ensure!(
                    check["shared"] == true
                        && check["memory_id"] == item.memory_id
                        && check["card"] == serde_json::to_value(c)?,
                    "reader returned a different revision"
                );
                v["recall"] = json!({"reader":reader,"context_search":check["context_search"],"memory_search":check["memory_search"],"memory_get_all":check["memory_get_all"],"verified_sources":check["verified_sources"]});
                let mut clients = BTreeSet::new();
                for src in &c.sources {
                    let mut run = raw
                        .iter()
                        .find(|r| r.source == *src)
                        .context("source identity mismatch")?
                        .clone();
                    // Never copy arbitrary capture metadata, device identity or original session name.
                    run.run.metadata = Value::Null;
                    run.run.session_id = key(&["public-session", &run.run.session_id]);
                    clients.insert(run.run.source_client.clone());
                    runs.insert(src.run_id.clone(), run);
                }
                v["recall"]["clients"] = json!(clients);
                children.push(v);
            }
            ensure!(!children.is_empty(), "empty topic");
            topics.push(
                json!({"topic_key":t["topic_key"],"topic_title":t["topic_title"],"cards":children}),
            );
        }
        ensure!(seen.len() == cards.len(), "incomplete topic index");
        Ok(Self {
            project: project.to_owned(),
            generated_at: Utc::now(),
            index_memory_id,
            topics,
            runs,
        })
    }
}
type View = State<Arc<Snapshot>>;
async fn projects(State(s): View) -> Json<Value> {
    Json(json!({"projects":[s.project],"mode":"snapshot","generated_at":s.generated_at}))
}
async fn tree(State(s): View, Path(p): Path<String>) -> Result<Json<Value>, StatusCode> {
    if p != s.project {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok(Json(
        json!({"project":p,"index_memory_id":s.index_memory_id,"topics":s.topics}),
    ))
}
async fn run(
    State(s): View,
    Path((p, id)): Path<(String, String)>,
) -> Result<Json<StoredRun>, StatusCode> {
    if p != s.project {
        return Err(StatusCode::NOT_FOUND);
    }
    s.runs
        .get(&id)
        .cloned()
        .map(Json)
        .ok_or(StatusCode::NOT_FOUND)
}
pub fn router(snapshot: Snapshot) -> Router {
    Router::new()
        .route("/", get(web::ui))
        .route("/ui", get(web::ui))
        .route("/ui/", get(web::ui))
        .route(
            "/health",
            get(|| async { Json(json!({"status":"ok","mode":"snapshot"})) }),
        )
        .route("/api/v1/projects", get(projects))
        .route("/api/v1/projects/{project}/tree", get(tree))
        .route("/api/v1/projects/{project}/runs/{id}", get(run))
        .with_state(Arc::new(snapshot))
}

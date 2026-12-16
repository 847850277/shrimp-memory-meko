use super::{Store, rows, string_id};
use crate::domain::key;
use anyhow::{Result, ensure};
use serde_json::{Value, json};
pub fn validate_tools(tools: &[Value]) -> Result<()> {
    let requirements = [
        (
            "conversation_create",
            vec!["agent_id", "session_id", "datapack_id", "metadata", "title"],
        ),
        (
            "conversation_add_message",
            vec![
                "conversation_id",
                "input",
                "output",
                "agent_id",
                "seed",
                "metadata",
                "datapack_id",
            ],
        ),
        (
            "conversation_get",
            vec![
                "conversation_id",
                "agent_id",
                "include_messages",
                "limit",
                "offset",
                "datapack_id",
            ],
        ),
        (
            "conversation_list",
            vec![
                "datapack_id",
                "conversation_id",
                "agent_id",
                "limit",
                "offset",
            ],
        ),
        (
            "memory_add",
            vec![
                "text",
                "conversation_id",
                "agent_id",
                "metadata",
                "datapack_id",
            ],
        ),
        (
            "memory_update",
            vec![
                "memory_id",
                "text",
                "conversation_id",
                "agent_id",
                "datapack_id",
            ],
        ),
        (
            "memory_get_all",
            vec![
                "conversation_id",
                "agent_id",
                "datapack_id",
                "page",
                "page_size",
                "mine",
                "promoted",
            ],
        ),
        (
            "memory_get_by_id",
            vec!["memory_id", "conversation_id", "agent_id", "datapack_id"],
        ),
        (
            "context_search",
            vec![
                "query",
                "conversation_id",
                "agent_id",
                "datapack_id",
                "limit",
            ],
        ),
        (
            "memory_promote",
            vec!["conversation_id", "memory_ids", "agent_id", "datapack_id"],
        ),
        (
            "memory_search",
            vec![
                "conversation_id",
                "query",
                "limit",
                "agent_id",
                "datapack_id",
            ],
        ),
    ];
    for (name, fields) in requirements {
        let t = tools
            .iter()
            .find(|t| t["name"] == name)
            .ok_or_else(|| anyhow::anyhow!("deployment missing tool {name}"))?;
        for required in t["inputSchema"]["required"]
            .as_array()
            .into_iter()
            .flatten()
        {
            ensure!(
                fields.contains(&required.as_str().unwrap_or_default()),
                "new required argument for {name}"
            );
        }
        if fields.contains(&"metadata") {
            let schema = &t["inputSchema"]["properties"]["metadata"];
            ensure!(
                schema["type"] == "string"
                    || schema["anyOf"]
                        .as_array()
                        .is_some_and(|types| types.iter().any(|t| t["type"] == "string")),
                "unsupported metadata type for {name}"
            );
        }
        for field in fields {
            ensure!(
                t["inputSchema"]["properties"].get(field).is_some(),
                "deployment tool {name} lacks documented argument {field}"
            );
        }
    }
    Ok(())
}
pub async fn run(store: &Store) -> Result<Value> {
    let tools = store.client.tools().await?;
    validate_tools(&tools)?;
    let project = "shrimp-probe";
    let seed = key(&[
        "probe",
        &std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
            .to_string(),
    ]);
    let conv = store
        .conversation(
            project,
            &seed,
            "Shrimp disposable compatibility probe",
            json!({"kind":"shrimp-probe"}),
        )
        .await?;
    let again = store
        .conversation(
            project,
            &seed,
            "Shrimp disposable compatibility probe",
            json!({"kind":"shrimp-probe"}),
        )
        .await?;
    ensure!(conv == again, "conversation session dedup failed");
    let mut args = store.args(project, &conv);
    args["input"] = "Synthetic probe input".into();
    args["output"] = "Synthetic probe output".into();
    args["seed"] = seed.clone().into();
    let first = store
        .client
        .call("conversation_add_message", args.clone(), true)
        .await?;
    let second = store
        .client
        .call("conversation_add_message", args, true)
        .await?;
    ensure!(
        string_id(&first, &["message_id", "trace_id", "id"])?
            == string_id(&second, &["message_id", "trace_id", "id"])?,
        "message seed dedup failed"
    );
    let mut visible = false;
    for i in 0..10 {
        let listed = store
            .conversations_in(store.config.datapack_for(project))
            .await?;
        if listed.iter().any(|c| {
            string_id(c, &["id", "conversation_id"]).is_ok_and(|id| id == conv)
                && c["agent_id"] == store.config.writer
        }) {
            let messages = store.messages(project, &conv, &store.config.writer).await?;
            if !messages.is_empty() {
                ensure!(
                    messages.len() == 1
                        && string_id(&messages[0], &["message_id", "id"])?
                            == string_id(&first, &["message_id", "id"])?
                        && messages[0]["input"] == "Synthetic probe input",
                    "seed dedup or message readback failed"
                );
                visible = true;
                break;
            }
        }
        tokio::time::sleep(store.config.retry_base * (1 << i.min(4))).await;
    }
    ensure!(visible, "conversation listing or messages still pending");
    let mut args = store.args(project, &conv);
    args["text"] = format!("[SHRIMP_PROBE v1] {seed}").into();
    let added = store.client.call("memory_add", args, false).await?;
    let row = rows(&added, &["results", "memories"])?
        .first()
        .ok_or_else(|| anyhow::anyhow!("empty memory_add response"))?;
    let id = string_id(row, &["id", "memory_id"])?;
    let updated = format!("[SHRIMP_PROBE v1] {seed} updated");
    let mut args = store.args(project, &conv);
    args["memory_id"] = id.clone().into();
    args["text"] = updated.clone().into();
    store.client.call("memory_update", args, true).await?;
    ensure!(
        store.get_memory(project, &id).await?.text == updated,
        "memory update/readback mismatch"
    );
    ensure!(
        store.memories(project).await?.iter().any(|m| m.id == id),
        "memory_get_all missed probe"
    );
    let reader = "shrimp-probe-other-agent";
    let mut args = store.args(project, &conv);
    args["agent_id"] = reader.into();
    args["memory_id"] = id.clone().into();
    let memory_cross = store
        .client
        .call("memory_get_by_id", args, true)
        .await
        .is_ok();
    ensure!(memory_cross, "cross-agent memory read failed");
    let mut args = store.args(project, &conv);
    args["agent_id"] = reader.into();
    args["include_messages"] = true.into();
    let cross = store.client.call("conversation_get", args, true).await;
    let denied = matches!(cross,Err(ref e) if e.code=="agent_id_mismatch");
    ensure!(
        denied,
        "expected explicit agent_id_mismatch for conversation ownership probe"
    );
    let mut args = store.args(project, &conv);
    args["agent_id"] = reader.into();
    args["query"] = seed.clone().into();
    args["limit"] = 5.into();
    let search = store
        .client
        .call("context_search", args.clone(), true)
        .await?;
    let matches = store.client.call("memory_search", args, true).await?;
    ensure!(
        matches["results"].is_array(),
        "missing memory search results"
    );
    ensure!(
        search.get("results").is_some(),
        "context_search response missing results"
    );
    Ok(
        json!({"status":"passed","tools":tools.len(),"memory_search_completed":true,"conversation_id":conv,"memory_id":id,"session_and_seed_dedup":true,"memory_add_update_get_all":true,"cross_agent_memory_read":memory_cross,"cross_agent_conversation_denied":denied,"context_search_completed":true,"search_visibility":"indexing may be asynchronous; inspect source statuses","cleanup":"Probe records retained; remove manually in Meko if desired"}),
    )
}

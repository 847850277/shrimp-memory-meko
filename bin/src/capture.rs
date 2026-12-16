//! Adapted from shrimp-memory-rs Stop handlers, turn parsing and deterministic pair hashing.
use crate::{PromptRun, stable_id};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn field<'a>(v: &'a Value, names: &[&str]) -> Option<&'a Value> {
    for part in [v, &v["common"], &v["stopHookArgs"], &v["stop_hook_args"]] {
        for name in names {
            if let Some(x) = part.get(name) {
                return Some(x);
            }
        }
    }
    None
}
fn string(v: &Value, names: &[&str]) -> Option<String> {
    field(v, names)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
}
fn text(v: &Value) -> String {
    if let Some(s) = v.as_str() {
        return s.into();
    }
    v.as_array()
        .map(|a| {
            a.iter()
                .filter(|v| {
                    matches!(
                        v["type"].as_str(),
                        Some("text" | "input_text" | "output_text")
                    )
                })
                .filter_map(|v| v["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}
// Codex can serialize runtime context as user-role text before the actual message.
// Prefer its completed UserMessage records. For older transcripts filter each
// block separately, so a prompt next to repository instructions is retained.
fn codex_user_text(v: &Value) -> String {
    fn injected(s: &str) -> bool {
        let s = s.trim_start();
        if let Some((heading, body)) = s.split_once('\n')
            && (heading.trim_end() == "# AGENTS.md instructions"
                || heading.starts_with("# AGENTS.md instructions for "))
            && body.trim_start().starts_with("<INSTRUCTIONS>")
        {
            return true;
        }
        [
            "<app-context>",
            "<apps_instructions>",
            "<collaboration_mode>",
            "<environment_context>",
            "<model_switch>",
            "<permissions instructions>",
            "<plugins_instructions>",
            "<recommended_plugins>",
            "<skills_instructions>",
            "<subagent_notification>",
            "<turn_aborted>",
        ]
        .iter()
        .any(|prefix| s.starts_with(prefix))
    }
    if let Some(s) = v.as_str() {
        return if injected(s) { String::new() } else { s.into() };
    }
    v.as_array()
        .into_iter()
        .flatten()
        .filter(|block| matches!(block["type"].as_str(), Some("text" | "input_text" | "Text")))
        .filter_map(|block| block["text"].as_str())
        .filter(|s| !injected(s))
        .collect::<Vec<_>>()
        .join("\n")
}
fn clean_user(s: String) -> String {
    let s = s.trim();
    if let Some(s) = s.strip_prefix("<USER_REQUEST>") {
        return s
            .rsplit_once("</USER_REQUEST>")
            .map(|(s, _)| s)
            .unwrap_or(s)
            .trim()
            .into();
    }
    s.split("<ADDITIONAL_METADATA>")
        .next()
        .unwrap_or(s)
        .split("<USER_SETTINGS_CHANGE>")
        .next()
        .unwrap_or(s)
        .trim()
        .into()
}
fn timestamp(v: &Value) -> Option<DateTime<Utc>> {
    v.as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.with_timezone(&Utc))
        .or_else(|| v.as_i64().and_then(DateTime::from_timestamp_millis))
}
#[derive(Default)]
struct Turn {
    request: String,
    response: String,
    started: Option<DateTime<Utc>>,
    ended: Option<DateTime<Utc>>,
    identity: String,
    model: Option<String>,
    incomplete: bool,
}
fn parse_transcript(client: &str, content: &str, target: Option<&str>) -> Result<Turn> {
    let mut rows = Vec::new();
    for line in content.lines().filter(|s| !s.trim().is_empty()) {
        // Do not silently skip corrupted evidence and accidentally capture an older turn.
        rows.push(serde_json::from_str::<Value>(line).context("invalid transcript JSONL")?);
    }
    if client == "antigravity" {
        rows.sort_by_key(|v| v["step_index"].as_i64().unwrap_or(0));
    }
    let scoped = client == "codex"
        && target.is_some()
        && rows
            .iter()
            .any(|v| v["payload"]["turn_id"].as_str() == target);
    let has_turn_ids = rows.iter().any(|v| v["payload"]["turn_id"].is_string());
    ensure!(
        !(client == "codex" && target.is_some() && has_turn_ids && !scoped),
        "requested Codex turn not present; refusing unrelated evidence"
    );
    let mut active = !scoped;
    let completed_user = scoped
        && rows.iter().any(|row| {
            let p = &row["payload"];
            p["turn_id"].as_str() == target
                && p["type"] == "item_completed"
                && p["item"]["type"] == "UserMessage"
                && !codex_user_text(&p["item"]["content"]).trim().is_empty()
        });
    let mut turn = Turn::default();
    let mut last_request = String::new();
    for (index, row) in rows.iter().enumerate() {
        let kind = row["type"].as_str().unwrap_or("");
        let p = row.get("payload").unwrap_or(row);
        let event = p["type"].as_str().unwrap_or("");
        if scoped && (event == "task_started" || kind == "turn_context") && p["turn_id"].is_string()
        {
            active = p["turn_id"].as_str() == target;
        }
        if !active {
            continue;
        }
        if let Some(m) = p["model"].as_str() {
            turn.model = Some(m.into());
        }
        let stamp = timestamp(&row["timestamp"]).or_else(|| timestamp(&row["created_at"]));
        let role = p["role"]
            .as_str()
            .or_else(|| row["message"]["role"].as_str())
            .unwrap_or("");
        let request = if client == "codex" && completed_user {
            if event == "item_completed"
                && p["item"]["type"] == "UserMessage"
                && p["turn_id"].as_str() == target
            {
                codex_user_text(&p["item"]["content"])
            } else {
                String::new()
            }
        } else if client == "codex" && event == "user_message" {
            codex_user_text(&p["message"])
        } else if client == "codex" && role == "user" {
            codex_user_text(&p["content"])
        } else if client == "antigravity"
            && (kind == "USER_INPUT" || row["source"] == "USER_EXPLICIT")
        {
            clean_user(text(&row["content"]))
        } else if client == "claude-code" && kind == "user" {
            // Tool-result blocks and synthetic replay records are not user prompts.
            if row["isMeta"] == true {
                String::new()
            } else {
                text(&row["message"]["content"])
            }
        } else if event == "user_message" {
            text(&p["message"])
        } else if role == "user" {
            text(&p["content"])
        } else {
            String::new()
        };
        if !request.trim().is_empty() {
            if request != last_request || !turn.response.is_empty() {
                let append = scoped && !turn.request.is_empty();
                last_request = request.clone();
                if append {
                    turn.request.push_str("\n\n");
                    turn.request.push_str(&request);
                } else {
                    turn.request = request;
                    turn.started = stamp;
                    turn.identity = row["uuid"]
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| index.to_string());
                }
                turn.response.clear();
                turn.ended = None;
            }
            continue;
        }
        let response = if client == "claude-code" && kind == "assistant" {
            text(&row["message"]["content"])
        } else if client == "antigravity" && row["source"] == "MODEL" && kind == "PLANNER_RESPONSE"
        {
            text(&row["content"])
        } else if event == "agent_message" {
            text(&p["message"])
        } else if role == "assistant" && p["channel"] != "analysis" {
            text(&p["content"])
        } else {
            String::new()
        };
        if !response.trim().is_empty() {
            turn.response = response;
            turn.ended = stamp;
        }
        if event == "turn_aborted" {
            turn.incomplete = true;
        }
        if scoped && matches!(event, "task_complete" | "turn_aborted") {
            active = false;
        }
    }
    Ok(turn)
}
fn normalize_path(raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME")
    {
        return PathBuf::from(home).join(rest);
    }
    if let Ok(url) = reqwest::Url::parse(raw)
        && url.scheme() == "file"
        && let Ok(path) = url.to_file_path()
    {
        return path;
    }
    PathBuf::from(raw)
}
fn find_session(root: &Path, session: &str, depth: usize) -> Option<PathBuf> {
    if depth > 5 {
        return None;
    }
    let entries = fs::read_dir(root).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_type().ok()?.is_dir() {
            if let Some(found) = find_session(&path, session, depth + 1) {
                return Some(found);
            }
        } else if path.extension().is_some_and(|s| s == "jsonl")
            && path
                .file_name()
                .is_some_and(|s| s.to_string_lossy().contains(session))
        {
            return Some(path);
        }
    }
    None
}
pub fn transcript_path(payload: &Value, client: &str) -> Option<PathBuf> {
    let explicit = string(payload, &["transcript_path", "transcriptPath"]);
    if let Some(path) = explicit {
        let path = normalize_path(&path);
        if client == "antigravity" && path.file_name().is_some_and(|s| s == "transcript.jsonl") {
            let full = path.with_file_name("transcript_full.jsonl");
            if full.is_file() {
                return Some(full);
            }
        }
        return Some(path);
    }
    if client == "antigravity"
        && let Some(dir) = string(
            payload,
            &["artifactDirectoryPath", "artifact_directory_path"],
        )
    {
        for name in [
            ".system_generated/logs/transcript_full.jsonl",
            ".system_generated/logs/transcript.jsonl",
            "transcript_full.jsonl",
            "transcript.jsonl",
        ] {
            let p = normalize_path(&dir).join(name);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    if client == "codex"
        && let Some(session) = string(payload, &["session_id", "thread-id"])
    {
        let base = std::env::var_os("CODEX_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".codex")));
        if let Some(base) = base {
            for dir in ["sessions", "archived_sessions"] {
                if let Some(path) = find_session(&base.join(dir), &session, 0) {
                    return Some(path);
                }
            }
        }
    }
    None
}
pub fn capture(
    client: &str,
    payload: &Value,
    transcript: Option<&str>,
    project: &str,
) -> Result<Option<PromptRun>> {
    ensure!(
        ["codex", "claude-code", "antigravity"].contains(&client),
        "unknown client"
    );
    if client == "antigravity"
        && field(payload, &["fullyIdle", "fully_idle"]) == Some(&Value::Bool(false))
    {
        let reason = string(payload, &["terminationReason", "termination_reason"])
            .unwrap_or_default()
            .to_lowercase();
        if !reason.contains("error") && !reason.contains("cancel") {
            return Ok(None);
        }
    }
    // Recursion guard; the normal Stop event has stop_hook_active=false.
    if client == "claude-code" && payload["stop_hook_active"] == true {
        return Ok(None);
    }
    let session = string(
        payload,
        &[
            "session_id",
            "conversationId",
            "conversation_id",
            "thread-id",
        ],
    )
    .context("missing session id")?;
    let target = string(
        payload,
        &["turn_id", "turn-id", "executionId", "execution_id"],
    );
    let turn = parse_transcript(client, transcript.unwrap_or(""), target.as_deref())?;
    let request = string(
        payload,
        &["lastUserInput", "last_user_input", "request", "prompt"],
    )
    .map(clean_user)
    .unwrap_or(turn.request);
    let request = if request.is_empty() {
        payload["input-messages"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default()
    } else {
        request
    };
    let response = string(
        payload,
        &[
            "last_assistant_message",
            "last-assistant-message",
            "finalModelOutput",
            "final_model_output",
            "response",
        ],
    )
    .unwrap_or(turn.response);
    ensure!(
        !request.is_empty() || !response.is_empty(),
        "no captured evidence"
    );
    ensure!(
        request.len() + response.len() <= 1_000_000,
        "run exceeds one megabyte; not silently truncated"
    );
    ensure!(
        !project.trim().is_empty() && project.len() <= 256,
        "invalid project"
    );
    let captured_at = turn.ended.unwrap_or_else(Utc::now);
    let duration_ms = turn
        .started
        .and_then(|s| (captured_at - s).num_milliseconds().try_into().ok());
    let identity = target.as_deref().unwrap_or(&turn.identity);
    let run_id = stable_id(&[
        "shrimp-meko-run-v1",
        client,
        project,
        &session,
        identity,
        &request,
        &response,
    ]);
    Ok(Some(PromptRun {
        run_id,
        project: project.into(),
        session_id: session,
        source_client: client.into(),
        request,
        response,
        captured_at,
        duration_ms,
        metadata: json!({"capture_version":1,"model":turn.model,"incomplete":turn.incomplete,"transcript_available":transcript.is_some()}),
    }))
}
pub fn capture_from_payload(
    client: &str,
    payload: &Value,
    project: &str,
) -> Result<Option<PromptRun>> {
    let path = transcript_path(payload, client);
    let transcript = path
        .as_ref()
        .map(fs::read_to_string)
        .transpose()
        .context("cannot read supplied transcript")?;
    capture(client, payload, transcript.as_deref(), project)
}

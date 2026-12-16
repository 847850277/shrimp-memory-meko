mod support;
use chrono::Utc;
use serde_json::{Value, json};
use shrimp_memory_meko_bin::{capture::capture, delivery::Delivery};
use shrimp_memory_meko_server::{
    api,
    domain::*,
    service::Engine,
    storage::meko::{Store, client::ErrorKind, probe},
};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use support::Mock;

fn fixture(client: &str, n: usize) -> (Value, String) {
    let transcript=match client {
        "codex"=>vec![json!({"type":"event_msg","timestamp":"2026-01-01T00:00:00Z","payload":{"type":"task_started","turn_id":format!("turn-{n}")}}),json!({"type":"event_msg","timestamp":"2026-01-01T00:00:01Z","payload":{"type":"user_message","message":format!("Check transport {n}")}}),json!({"type":"response_item","timestamp":"2026-01-01T00:00:04Z","payload":{"role":"assistant","content":[{"type":"output_text","text":"Locally verified"}]}})],
        "antigravity"=>vec![json!({"step_index":0,"type":"USER_INPUT","source":"USER_EXPLICIT","created_at":"2026-01-01T00:00:01Z","content":format!("<USER_REQUEST>Check transport {n}</USER_REQUEST>")}),json!({"step_index":1,"type":"PLANNER_RESPONSE","source":"MODEL","created_at":"2026-01-01T00:00:04Z","content":"Locally verified"})],
        _=>vec![json!({"type":"user","uuid":format!("user-{n}"),"timestamp":"2026-01-01T00:00:01Z","message":{"role":"user","content":[{"type":"text","text":format!("Check transport {n}")}]}}),json!({"type":"assistant","timestamp":"2026-01-01T00:00:04Z","message":{"role":"assistant","content":[{"type":"thinking","thinking":"not captured"},{"type":"text","text":"Locally verified"}]}})],
    }.into_iter().map(|v|v.to_string()).collect::<Vec<_>>().join("\n");
    let payload = if client == "antigravity" {
        json!({"common":{"conversationId":"shared-session","executionId":format!("turn-{n}")},"stopHookArgs":{"fullyIdle":true}})
    } else {
        json!({"session_id":"shared-session","turn_id":format!("turn-{n}"),"stop_hook_active":false})
    };
    (payload, transcript)
}
fn raw(project: &str, n: usize) -> PromptRun {
    PromptRun {
        run_id: key(&[project, &n.to_string()]),
        project: project.into(),
        session_id: "session".into(),
        source_client: "codex".into(),
        request: format!("Synthetic request {n}"),
        response: "Synthetic response".into(),
        captured_at: Utc::now(),
        duration_ms: Some(100),
        metadata: json!({}),
    }
}
async fn start_api(engine: Arc<Engine>) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let handle = tokio::spawn(async move {
        axum::serve(listener, api::router(engine)).await.unwrap();
    });
    (url, handle)
}
#[tokio::test]
async fn all_agents_http_distillation_timeout_recovery_topics_and_console() {
    let mock = Mock::start().await;
    {
        let mut db = mock.db.lock().unwrap();
        db.delay_add = true;
        db.decisions = ["create", "merge", "update_memory", "create"]
            .into_iter()
            .map(str::to_owned)
            .collect();
    }
    let store = Arc::new(Store::new(mock.config()).unwrap());
    let mut engine = Arc::new(Engine::new(store.clone()).unwrap());
    let (url, server) = start_api(engine.clone()).await;
    let spool = tempfile::tempdir().unwrap();
    let delivery = Delivery {
        server_url: url.clone(),
        token: Some("synthetic-ingest".into()),
        spool: spool.path().into(),
        timeout: Duration::from_secs(3),
    };
    let mut runs = Vec::new();
    for (i, client) in ["codex", "antigravity", "claude-code"].iter().enumerate() {
        let (payload, transcript) = fixture(client, i);
        let run = capture(client, &payload, Some(&transcript), "demo")
            .unwrap()
            .unwrap();
        assert_eq!(run.duration_ms, Some(3000));
        assert_eq!(delivery.submit(&run).await.unwrap(), 1);
        assert_eq!(delivery.submit(&run).await.unwrap(), 0);
        runs.push(run);
        if i == 2 {
            mock.db.lock().unwrap().fail_commits = true;
            assert!(engine.distill_project("demo").await.is_err());
            assert_eq!(store.cards("demo").await.unwrap()[0].card.rev, 3);
            assert_eq!(store.state("demo").await.unwrap().processed.len(), 2);
            let llm_calls = mock.db.lock().unwrap().llm_calls.len();
            mock.db.lock().unwrap().fail_commits = false;
            let fresh_store = Arc::new(Store::new(mock.config()).unwrap());
            engine = Arc::new(Engine::new(fresh_store).unwrap());
            assert_eq!(engine.distill_project("demo").await.unwrap(), 1);
            assert_eq!(
                mock.db.lock().unwrap().llm_calls.len(),
                llm_calls,
                "restart must replay saved plan without invoking LLM"
            );
        } else {
            assert_eq!(engine.distill_project("demo").await.unwrap(), 1);
        }
    }
    assert_eq!(store.runs("demo").await.unwrap().len(), 3);
    assert_eq!(mock.cards(), 1);
    assert_eq!(
        mock.count("memory_add"),
        1,
        "lost reply must not create a second memory"
    );
    let card = store.cards("demo").await.unwrap().remove(0);
    assert_eq!(card.card.rev, 3);
    assert_eq!(card.card.sources.len(), 3);
    assert!(card.card.body.contains("Updated evidence"));
    for source in &card.card.sources {
        assert_eq!(source.writer_agent_id, "shrimp-collector");
        assert!(runs.iter().any(|r| r.run_id == source.run_id));
    }
    let state = store.state("demo").await.unwrap();
    assert_eq!(state.processed.len(), 3);
    assert!(state.plans.is_empty());
    assert_eq!(engine.distill_project("demo").await.unwrap(), 0);
    // A second independent card lets the topic worker converge two fine topics.
    store.ingest(&raw("demo", 10)).await.unwrap();
    engine.distill_project("demo").await.unwrap();
    assert_eq!(mock.cards(), 2);
    let before: Vec<_> = store
        .cards("demo")
        .await
        .unwrap()
        .iter()
        .map(|c| {
            (
                c.card.card_id.clone(),
                (c.card.body.clone(), c.card.rev, c.card.sources.clone()),
            )
        })
        .collect();
    assert_eq!(engine.topic_project("demo", false).await.unwrap(), 2);
    for c in store.cards("demo").await.unwrap() {
        assert_eq!(c.card.topic_key, "memory-platform");
        let original = &before
            .iter()
            .find(|(id, _)| id == &c.card.card_id)
            .unwrap()
            .1;
        assert_eq!(
            (&c.card.body, c.card.rev, &c.card.sources),
            (&original.0, original.1, &original.2)
        );
    }
    assert_eq!(
        engine.topic_project("demo", false).await.unwrap(),
        0,
        "unchanged catalog avoids repeated LLM work"
    );
    assert_eq!(
        store
            .memories("demo")
            .await
            .unwrap()
            .iter()
            .filter(|m| m.text.starts_with(INDEX_MARKER))
            .count(),
        1
    );
    {
        let db = mock.db.lock().unwrap();
        assert!(
            db.memories
                .iter()
                .filter(|(id, _)| id.starts_with("fact-"))
                .all(|(_, m)| m["memory"] == "Automatic fact: synthetic demo uses Rust.")
        );
        for (name, args) in &db.calls {
            if name == "conversation_add_message" {
                let meta: Value = serde_json::from_str(args["metadata"].as_str().unwrap()).unwrap();
                assert_eq!(args["agent_id"], "shrimp-collector");
                if meta["source_client"].is_string() {
                    assert_eq!(args["seed"], meta["run_id"]);
                }
            }
        }
    }
    let http = reqwest::Client::new();
    for route in ["/health", "/ui", "/"] {
        assert_eq!(
            http.get(format!("{url}{route}"))
                .send()
                .await
                .unwrap()
                .status(),
            200
        );
    }
    assert_eq!(
        http.get(format!("{url}/api/v1/projects"))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    for route in [
        "/api/v1/projects".to_string(),
        "/api/v1/projects/demo/tree".into(),
        format!("/api/v1/projects/demo/runs/{}", runs[0].run_id),
    ] {
        assert!(
            http.get(format!("{url}{route}"))
                .bearer_auth("synthetic-ingest")
                .send()
                .await
                .unwrap()
                .status()
                .is_success()
        );
    }
    assert_eq!(
        http.post(format!("{url}/api/v1/projects/demo/tree"))
            .bearer_auth("synthetic-ingest")
            .send()
            .await
            .unwrap()
            .status(),
        405
    );
    assert_eq!(
        http.post(format!("{url}/mcp"))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    let mut bad = raw("demo", 11);
    bad.project.clear();
    assert_eq!(
        http.post(format!("{url}/api/v1/prompt-runs"))
            .bearer_auth("synthetic-ingest")
            .json(&bad)
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    server.abort();
}
#[tokio::test]
async fn transport_session_recovery_sse_and_error_categories() {
    let mock = Mock::start().await;
    let store = Store::new(mock.config()).unwrap();
    let args = json!({"query":"test","conversation_id":"12345678901234567890123456789012","agent_id":"shrimp-collector","datapack_id":"demo-pack"});
    mock.db.lock().unwrap().sse = true;
    assert!(
        store
            .client
            .call("context_search", args.clone(), true)
            .await
            .is_ok()
    );
    mock.db.lock().unwrap().status_once = Some(404);
    assert!(
        store
            .client
            .call("context_search", args.clone(), true)
            .await
            .is_ok()
    );
    assert_eq!(mock.db.lock().unwrap().initializes, 2);
    mock.db.lock().unwrap().status_once = Some(429);
    let before = mock.count("context_search");
    assert!(
        store
            .client
            .call("context_search", args.clone(), true)
            .await
            .is_ok()
    );
    assert_eq!(mock.count("context_search"), before + 2);
    mock.db.lock().unwrap().tool_error = Some("free_tier_limit_reached".into());
    let before = mock.count("context_search");
    assert_eq!(
        store
            .client
            .call("context_search", args.clone(), true)
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Quota
    );
    assert_eq!(mock.count("context_search"), before + 1);
    let mut config = mock.config();
    config.meko_key = "invalid-synthetic".into();
    let denied = Store::new(config).unwrap();
    assert_eq!(
        denied
            .client
            .call("context_search", args, true)
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Authentication
    );
}
#[tokio::test]
async fn probe_checks_live_schema_ownership_and_readback_against_mock() {
    let mock = Mock::start().await;
    let store = Store::new(mock.config()).unwrap();
    let report = probe::run(&store).await.unwrap();
    assert_eq!(report["status"], "passed");
    assert_eq!(report["cross_agent_conversation_denied"], true);
}
#[tokio::test]
async fn rejects_hallucinated_sources_and_invalid_topics_without_advancing() {
    let mock = Mock::start().await;
    let store = Arc::new(Store::new(mock.config()).unwrap());
    let engine = Engine::new(store.clone()).unwrap();
    store.ingest(&raw("demo", 1)).await.unwrap();
    mock.db.lock().unwrap().bad_extract = true;
    assert!(engine.distill_project("demo").await.is_err());
    assert!(store.state("demo").await.unwrap().processed.is_empty());
    assert_eq!(mock.cards(), 0);
    mock.db.lock().unwrap().bad_extract = false;
    engine.distill_project("demo").await.unwrap();
    mock.db.lock().unwrap().bad_topics = true;
    assert!(engine.topic_project("demo", false).await.is_err());
    assert!(
        store.cards("demo").await.unwrap()[0]
            .card
            .topic_key
            .is_empty()
    );
}
#[tokio::test]
async fn pagination_project_overrides_disabled_mode_and_durable_state() {
    let mock = Mock::start().await;
    let mut config = mock.config();
    config.projects.insert("other".into(), "other-pack".into());
    config.llm.backend = "disabled".into();
    let store = Arc::new(Store::new(config).unwrap());
    let engine = Engine::new(store.clone()).unwrap();
    store.ingest(&raw("demo", 1)).await.unwrap();
    store.ingest(&raw("other", 2)).await.unwrap();
    assert_eq!(store.runs("demo").await.unwrap().len(), 1);
    assert_eq!(store.runs("other").await.unwrap().len(), 1);
    assert_eq!(engine.distill_project("demo").await.unwrap(), 0);
    assert!(store.state("demo").await.unwrap().processed.is_empty());
    {
        let mut db = mock.db.lock().unwrap();
        for i in 0..205 {
            let id = format!("page-{i}");
            db.memories.insert(id.clone(),json!({"id":id,"memory":"synthetic auto fact","datapack_id":"demo-pack","agent_id":"automatic"}));
        }
    }
    assert_eq!(store.memories("demo").await.unwrap().len(), 206);
    assert!(store.cards("demo").await.unwrap().is_empty());
    for i in 0..105 {
        store
            .state_event(
                "demo",
                &format!("batch-{i}"),
                &StateEvent::Commit {
                    batch_id: format!("batch-{i}"),
                    processed: BTreeMap::from([(format!("run-{i}"), format!("fingerprint-{i}"))]),
                    watermark: Utc::now(),
                },
            )
            .await
            .unwrap();
    }
    assert_eq!(store.state("demo").await.unwrap().processed.len(), 105);
}
#[tokio::test]
async fn unresolved_non_idempotent_add_stays_blocked_across_restart() {
    let mock = Mock::start().await;
    let store = Arc::new(Store::new(mock.config()).unwrap());
    let engine = Engine::new(store.clone()).unwrap();
    store.ingest(&raw("demo", 1)).await.unwrap();
    // Force a permanent tool error specifically when memory_add is reached by pre-recording
    // an uncertain attempt for the deterministic card identity, as after a process crash.
    let run = raw("demo", 1);
    let stored = store.runs("demo").await.unwrap().remove(0);
    let processed = BTreeMap::from([(run.run_id.clone(), stored.run.fingerprint())]);
    let batch = key(&[
        "extract-v1",
        "demo",
        &serde_json::to_string(&processed).unwrap(),
    ]);
    let card_id = key(&["demo", &batch]);
    store
        .state_event(
            "demo",
            &format!("add-attempt:{card_id}"),
            &StateEvent::AddAttempt { card_id },
        )
        .await
        .unwrap();
    assert!(engine.distill_project("demo").await.is_err());
    assert_eq!(mock.count("memory_add"), 0);
    assert!(store.state("demo").await.unwrap().processed.is_empty());
    let fresh = Engine::new(Arc::new(Store::new(mock.config()).unwrap())).unwrap();
    assert!(fresh.distill_project("demo").await.is_err());
    assert_eq!(mock.count("memory_add"), 0);
}
#[tokio::test]
async fn ingestion_wakes_background_workers_without_waiting_for_poll() {
    let mock = Mock::start().await;
    let store = Arc::new(Store::new(mock.config()).unwrap());
    let engine = Arc::new(Engine::new(store.clone()).unwrap());
    let (stop, rx) = tokio::sync::watch::channel(false);
    let worker = tokio::spawn(engine.clone().run_workers(rx));
    let (url, server) = start_api(engine).await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    let response = reqwest::Client::new()
        .post(format!("{url}/api/v1/prompt-runs"))
        .bearer_auth("synthetic-ingest")
        .json(&raw("demo", 7))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if mock.cards() == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    stop.send(true).unwrap();
    worker.await.unwrap();
    server.abort();
}

#[tokio::test]
async fn raw_ingestion_does_not_wait_for_distiller_project_lock() {
    let mock = Mock::start().await;
    let engine = Arc::new(Engine::new(Arc::new(Store::new(mock.config()).unwrap())).unwrap());
    let lock = engine.project_lock("demo").await;
    let _guard = lock.lock().await;
    let (url, server) = start_api(engine).await;
    let response = reqwest::Client::new()
        .post(format!("{url}/api/v1/prompt-runs"))
        .bearer_auth("synthetic-ingest")
        .json(&raw("demo", 9))
        .timeout(Duration::from_secs(1))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    server.abort();
}

#[tokio::test]
async fn llm_provider_auth_formats_and_truncated_outputs() {
    use shrimp_memory_meko_server::service::llm::Llm;
    let mock = Mock::start().await;
    for backend in ["openai", "vertex", "aiping"] {
        let mut config = mock.config().llm;
        config.backend = backend.into();
        config.key = "synthetic-model-key".into();
        let llm = Llm::new(config).unwrap();
        llm.complete("extract", "Only JSON", json!({"source_documents":[]}))
            .await
            .unwrap();
        let db = mock.db.lock().unwrap();
        let (headers, body) = db.llm_requests.last().unwrap();
        if backend == "vertex" {
            assert_eq!(headers["x-goog-api-key"], "synthetic-model-key");
            assert!(!headers.contains_key("authorization"));
        } else {
            assert_eq!(headers["authorization"], "Bearer synthetic-model-key");
        }
        assert_eq!(body["stream"], false);
        if backend == "aiping" {
            assert_eq!(body["enable_thinking"], false);
        } else {
            assert!(body.get("enable_thinking").is_none());
        }
    }
    mock.db.lock().unwrap().truncated_llm = true;
    let llm = Llm::new(mock.config().llm).unwrap();
    assert!(
        llm.complete("extract", "Only JSON", json!({"source_documents":[]}))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn skip_records_progress_without_fabricating_memory() {
    let mock = Mock::start().await;
    mock.db.lock().unwrap().decisions.push_back("skip".into());
    let store = Arc::new(Store::new(mock.config()).unwrap());
    let engine = Engine::new(store.clone()).unwrap();
    store.ingest(&raw("demo", 1)).await.unwrap();
    assert_eq!(engine.distill_project("demo").await.unwrap(), 1);
    assert_eq!(mock.cards(), 0);
    assert_eq!(mock.count("memory_add"), 0);
    assert_eq!(store.state("demo").await.unwrap().processed.len(), 1);
    assert_eq!(engine.distill_project("demo").await.unwrap(), 0);
}

#[test]
fn full_meko_catalog_rejects_contract_drift() {
    let mut tools = support::schemas().clone();
    assert_eq!(tools.len(), 49);
    probe::validate_tools(&tools).unwrap();
    let create = tools
        .iter_mut()
        .find(|t| t["name"] == "conversation_create")
        .unwrap();
    create["inputSchema"]["properties"]["metadata"] = json!({"type":"object"});
    assert!(probe::validate_tools(&tools).is_err());
    let mut tools = support::schemas().clone();
    tools.retain(|t| t["name"] != "memory_promote");
    assert!(probe::validate_tools(&tools).is_err());
}

#[tokio::test]
async fn overlapping_windows_ingest_seed_and_late_evidence_survive_restart() {
    let mock = Mock::start().await;
    let store = Arc::new(Store::new(mock.config()).unwrap());
    for i in 0..8 {
        let run = raw("demo", i);
        let a = store.ingest(&run).await.unwrap();
        let b = store.ingest(&run).await.unwrap();
        assert_eq!(a, b);
    }
    assert_eq!(store.runs("demo").await.unwrap().len(), 8);
    let engine = Engine::new(store.clone()).unwrap();
    assert_eq!(engine.distill_project("demo").await.unwrap(), 8);
    let sizes: Vec<_> = mock
        .db
        .lock()
        .unwrap()
        .llm_requests
        .iter()
        .filter_map(|(_, v)| {
            let payload: Value =
                serde_json::from_str(v["messages"][1]["content"].as_str().unwrap()).unwrap();
            payload["input"]["source_documents"]
                .as_array()
                .map(Vec::len)
        })
        .collect();
    assert_eq!(sizes, vec![4, 3, 1]);
    let fresh = Engine::new(Arc::new(Store::new(mock.config()).unwrap())).unwrap();
    assert_eq!(fresh.distill_project("demo").await.unwrap(), 0);
    let mut late = raw("demo", 9);
    late.captured_at -= chrono::Duration::days(7);
    store.ingest(&late).await.unwrap();
    assert_eq!(fresh.distill_project("demo").await.unwrap(), 1);
    assert_eq!(store.state("demo").await.unwrap().processed.len(), 9);
}

#[tokio::test]
async fn publication_is_explicit_retry_safe_and_does_not_freeze_the_working_card() {
    let mock = Mock::start().await;
    let store = Arc::new(Store::new(mock.config()).unwrap());
    let engine = Engine::new(store.clone()).unwrap();
    store.ingest(&raw("demo", 0)).await.unwrap();
    engine.distill_project("demo").await.unwrap();
    engine.topic_project("demo", false).await.unwrap();
    let before = store.cards("demo").await.unwrap().remove(0);
    let id = &before.card.card_id;
    assert!(store.publish("demo", id, 2).await.is_err());
    assert!(store.publish("demo", "automatic-fact", 1).await.is_err());
    assert_eq!(mock.count("memory_promote"), 0);
    mock.db.lock().unwrap().fail_promotion = true;
    assert!(store.publish("demo", id, 1).await.is_err());
    assert_eq!(store.cards("demo").await.unwrap().len(), 1);
    mock.db.lock().unwrap().fail_promotion = false;
    let adds = mock.count("memory_add");
    let fresh = Store::new(mock.config()).unwrap();
    let published = fresh.publish("demo", id, 1).await.unwrap();
    assert_eq!(fresh.publish("demo", id, 1).await.unwrap(), published);
    assert_eq!(mock.count("memory_add"), adds);
    assert_eq!(mock.count("memory_promote"), 2);
    assert_ne!(before.memory_id, published);
    let receipt = fresh
        .recall("demo", "claude_code:demo", "transport", id)
        .await
        .unwrap();
    assert_eq!(receipt["shared"], true);
    assert_eq!(receipt["verified_sources"], 1);
    mock.db
        .lock()
        .unwrap()
        .decisions
        .push_back("update_memory".into());
    store.ingest(&raw("demo", 1)).await.unwrap();
    engine.distill_project("demo").await.unwrap();
    let after = store.cards("demo").await.unwrap().remove(0);
    assert_eq!(after.memory_id, before.memory_id);
    assert_eq!(after.card.rev, 2);
    assert_eq!(
        Card::decode(&fresh.promoted("demo").await.unwrap()[0].text)
            .unwrap()
            .rev,
        1
    );
    assert!(
        api::showcase::Snapshot::export(&store, "demo", "other")
            .await
            .is_err()
    );
    engine.topic_project("demo", false).await.unwrap();
    let list = store.memories("demo").await.unwrap();
    assert_eq!(
        list.iter()
            .filter(|m| m.text.starts_with(INDEX_MARKER))
            .count(),
        1
    );
    assert!(
        api::showcase::Snapshot::export(&store, "demo", "other")
            .await
            .is_err()
    );
}

#[tokio::test]
async fn mounted_snapshot_only_serves_reviewed_evidence_with_zero_upstream_calls() {
    let mock = Mock::start().await;
    let store = Arc::new(Store::new(mock.config()).unwrap());
    let engine = Engine::new(store.clone()).unwrap();
    let mut run = raw("demo", 15);
    run.metadata = json!({"device":"private-device-marker"});
    run.session_id = "private-session-marker".into();
    let src = store.ingest(&run).await.unwrap();
    engine.distill_project("demo").await.unwrap();
    engine.topic_project("demo", false).await.unwrap();
    let card = store.cards("demo").await.unwrap().remove(0);
    store.publish("demo", &card.card.card_id, 1).await.unwrap();
    let other = store.ingest(&raw("demo", 16)).await.unwrap();
    let snap = api::showcase::Snapshot::export(&store, "demo", "claude_code:demo")
        .await
        .unwrap();
    let json = serde_json::to_string(&snap).unwrap();
    assert!(!json.contains("private-") && !json.contains(&other.run_id));
    assert!(json.contains("shared_memory_id"));
    let count = mock.db.lock().unwrap().calls.len();
    let app = axum::Router::new().nest("/meko", api::showcase::router(snap));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/meko", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let client = reqwest::Client::new();
    for path in [
        "ui",
        "ui/",
        "api/v1/projects",
        "api/v1/projects/demo/tree",
        &format!("api/v1/projects/demo/runs/{}", src.run_id),
    ] {
        let url = format!("{base}/{path}");
        assert_eq!(client.get(&url).send().await.unwrap().status(), 200);
        assert_eq!(client.post(&url).send().await.unwrap().status(), 405);
    }
    for path in [
        "api/v1/projects/unknown/tree",
        &format!("api/v1/projects/demo/runs/{}", other.run_id),
        "api/v1/prompt-runs",
        "mcp",
        "admin",
    ] {
        let url = format!("{base}/{path}");
        assert_eq!(client.get(&url).send().await.unwrap().status(), 404);
        assert_eq!(
            client.post(&url).json(&run).send().await.unwrap().status(),
            if path.starts_with("api/v1/projects/") {
                405
            } else {
                404
            }
        );
    }
    assert_eq!(count, mock.db.lock().unwrap().calls.len());
    task.abort();
}

#[tokio::test]
async fn authenticated_collector_rejects_anonymous_ingestion_before_parsing() {
    let mock = Mock::start().await;
    let store = Arc::new(Store::new(mock.config()).unwrap());
    let engine = Arc::new(Engine::new(store).unwrap());
    let (url, task) = start_api(engine).await;
    let resp = reqwest::Client::new()
        .post(format!("{url}/api/v1/prompt-runs"))
        .json(&raw("demo", 1))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 401);
    assert!(mock.db.lock().unwrap().calls.is_empty());
    task.abort();
}

#[tokio::test]
async fn split_ingestion_requires_distinct_scopes_and_only_promotes_allowlisted_copies() {
    let mock = Mock::start().await;
    let mut config = mock.config();
    let private = "p".repeat(40);
    let demo = "d".repeat(40);
    config.ingest_token = Some(private.clone());
    config.demo_project = Some("harbor-checkout".into());
    config.auto_promote.insert("harbor-checkout".into());
    assert!(config.validate().is_err());
    config.demo_token = Some(demo.clone());
    assert!(config.validate().is_err());
    config
        .projects
        .insert("harbor-checkout".into(), config.datapack.clone());
    assert!(config.validate().is_err());
    config
        .projects
        .insert("harbor-checkout".into(), "reviewed".into());
    config.validate().unwrap();
    let mut unsafe_config = config.clone();
    unsafe_config
        .projects
        .insert("alias".into(), "reviewed".into());
    assert!(unsafe_config.validate().is_err());
    unsafe_config = config.clone();
    unsafe_config.demo_token = Some(private.clone());
    assert!(unsafe_config.validate().is_err());
    unsafe_config = config.clone();
    unsafe_config.auto_promote.insert("*".into());
    assert!(unsafe_config.validate().is_err());
    let store = Arc::new(Store::new(config).unwrap());
    let engine = Arc::new(Engine::new(store.clone()).unwrap());
    let (url, server) = start_api(engine.clone()).await;
    let http = reqwest::Client::new();
    let post = |token: &str, project: &str| {
        http.post(format!("{url}/api/v1/prompt-runs"))
            .bearer_auth(token)
            .json(&raw(project, 1))
    };
    for (token, project, status) in [
        ("invalid", "private", 401),
        (&private, "harbor-checkout", 403),
        (&demo, "private", 403),
    ] {
        assert_eq!(post(token, project).send().await.unwrap().status(), status);
    }
    assert_eq!(
        http.get(format!("{url}/api/v1/projects"))
            .bearer_auth(&demo)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert!(mock.db.lock().unwrap().calls.is_empty());
    for (token, project) in [(&private, "private"), (&demo, "harbor-checkout")] {
        assert_eq!(post(token, project).send().await.unwrap().status(), 200);
    }
    let (stop, rx) = tokio::sync::watch::channel(false);
    let worker = tokio::spawn(engine.run_workers(rx));
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            if mock.count("memory_promote") == 1
                && mock.cards() == 2
                && store
                    .cards("private")
                    .await
                    .unwrap()
                    .iter()
                    .any(|c| !c.card.topic_key.is_empty())
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    stop.send(true).unwrap();
    worker.await.unwrap();
    assert_eq!(mock.count("memory_promote"), 1);
    assert_eq!(store.cards("harbor-checkout").await.unwrap().len(), 1);
    assert_eq!(store.cards("private").await.unwrap().len(), 1);
    assert!(store.promoted("private").await.unwrap().is_empty());
    let published = store.promoted("harbor-checkout").await.unwrap();
    assert_eq!(published.len(), 1);
    assert_eq!(
        Card::decode(&published[0].text).unwrap().project,
        "harbor-checkout"
    );
    server.abort();
}

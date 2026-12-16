use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
};
use serde_json::{Value, json};
use shrimp_memory_meko_server::{
    config::{Config, LlmConfig},
    domain::{CARD_MARKER, STATE_MARKER, key},
};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};
use tokio::task::JoinHandle;

#[derive(Default)]
pub struct Db {
    pub conversations: BTreeMap<String, Value>,
    pub messages: BTreeMap<String, Vec<Value>>,
    pub promoted: BTreeMap<String, Value>,
    pub memories: BTreeMap<String, Value>,
    pub calls: Vec<(String, Value)>,
    pub llm_calls: Vec<String>,
    pub llm_requests: Vec<(HeaderMap, Value)>,
    pub truncated_llm: bool,
    pub decisions: VecDeque<String>,
    pub delay_add: bool,
    pub fail_commits: bool,
    pub fail_promotion: bool,
    pub bad_extract: bool,
    pub bad_topics: bool,
    pub status_once: Option<u16>,
    pub tool_error: Option<String>,
    pub sse: bool,
    pub initializes: usize,
    pub serial: usize,
}
pub struct Mock {
    pub db: Arc<Mutex<Db>>,
    pub url: String,
    task: JoinHandle<()>,
}
impl Drop for Mock {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Mock {
    pub async fn start() -> Self {
        let db = Arc::new(Mutex::new(Db::default()));
        let app = Router::new()
            .route("/mcp", post(mcp))
            .route("/llm", post(llm))
            .with_state(db.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        Self { db, url, task }
    }
    pub fn config(&self) -> Config {
        Config {
            meko_url: format!("{}/mcp", self.url),
            meko_key: "synthetic-fixture".into(),
            datapack: "demo-pack".into(),
            projects: BTreeMap::new(),
            writer: "shrimp-collector".into(),
            ingest_token: Some("synthetic-ingest".into()),
            demo_project: None,
            demo_token: None,
            auto_promote: Default::default(),
            listen: "127.0.0.1:0".into(),
            timeout: Duration::from_millis(200),
            retry_base: Duration::from_millis(2),
            poll: Duration::from_secs(3600),
            window: 4,
            overlap: 1,
            llm: LlmConfig {
                backend: "openai".into(),
                url: format!("{}/llm", self.url),
                key: String::new(),
                model: "mock-model".into(),
                rpm: 600000,
                concurrency: 2,
            },
        }
    }
    pub fn count(&self, name: &str) -> usize {
        self.db
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|(n, _)| n == name)
            .count()
    }
    pub fn cards(&self) -> usize {
        self.db
            .lock()
            .unwrap()
            .memories
            .values()
            .filter(|m| {
                m["memory"]
                    .as_str()
                    .is_some_and(|s| s.starts_with(CARD_MARKER))
            })
            .count()
    }
}
pub fn schemas() -> &'static Vec<Value> {
    static CATALOG: OnceLock<Vec<Value>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let mut catalog: Value =
            serde_json::from_str(include_str!("../../../docs/meko-tools-v3.2.4.json")).unwrap();
        assert_eq!(catalog["serverInfo"]["version"], "3.2.4");
        catalog["tools"].as_array_mut().unwrap().drain(..).collect()
    })
}
fn matches_type(v: &Value, spec: &Value) -> bool {
    if let Some(types) = spec["anyOf"].as_array() {
        return types.iter().any(|t| matches_type(v, t));
    }
    match spec["type"].as_str().unwrap() {
        "string" => v.is_string(),
        "boolean" => v.is_boolean(),
        "integer" => v.is_i64() || v.is_u64(),
        "null" => v.is_null(),
        "number" => v.is_number(),
        "object" => v.is_object(),
        "array" => v
            .as_array()
            .is_some_and(|items| items.iter().all(|item| matches_type(item, &spec["items"]))),
        _ => false,
    }
}
async fn mcp(
    State(state): State<Arc<Mutex<Db>>>,
    headers: HeaderMap,
    Json(v): Json<Value>,
) -> Response {
    if headers.get("authorization").and_then(|s| s.to_str().ok())
        != Some("Bearer synthetic-fixture")
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    assert!(headers.contains_key("user-agent"));
    assert!(
        headers["accept"]
            .to_str()
            .unwrap()
            .contains("text/event-stream")
    );
    if v["method"] == "initialize" {
        state.lock().unwrap().initializes += 1;
        return ([("Mcp-Session-Id","mock-session")],Json(json!({"jsonrpc":"2.0","id":v["id"],"result":{"protocolVersion":"2025-03-26","capabilities":{"tools":{}},"serverInfo":{"name":"mock","version":"1"}}}))).into_response();
    }
    assert_eq!(headers.get("mcp-session-id").unwrap(), "mock-session");
    assert_eq!(headers.get("mcp-protocol-version").unwrap(), "2025-03-26");
    if v["method"] == "notifications/initialized" {
        return StatusCode::ACCEPTED.into_response();
    }
    if v["method"] == "tools/list" {
        let tools = schemas();
        return Json(json!({"jsonrpc":"2.0","id":v["id"],"result":{"tools":tools}}))
            .into_response();
    }
    assert_eq!(v["method"], "tools/call");
    let name = v["params"]["name"].as_str().unwrap();
    let a = &v["params"]["arguments"];
    let (response, delay, sse) = {
        let mut db = state.lock().unwrap();
        db.calls.push((name.into(), a.clone()));
        if let Some(status) = db.status_once.take() {
            return (
                StatusCode::from_u16(status).unwrap(),
                [("retry-after", "0")],
            )
                .into_response();
        }
        if let Some(error) = db.tool_error.take() {
            return Json(json!({"jsonrpc":"2.0","id":v["id"],"result":{"isError":true,"content":[{"type":"text","text":error}]}})).into_response();
        }
        let schema = &schemas()
            .iter()
            .find(|t| t["name"] == name)
            .expect("unknown tool")["inputSchema"];
        for k in schema["required"].as_array().into_iter().flatten() {
            assert!(
                a.get(k.as_str().unwrap()).is_some(),
                "missing {k} in {name}"
            );
        }
        for (k, v) in a.as_object().unwrap() {
            let prop = schema["properties"].get(k).expect("undocumented argument");
            assert!(matches_type(v, prop), "wrong type for {name}.{k}");
        }
        let metadata: Value = a["metadata"]
            .as_str()
            .map(|m| serde_json::from_str(m).unwrap())
            .unwrap_or(Value::Null);
        let conv = a["conversation_id"].as_str().unwrap_or("");
        let pack = a["datapack_id"].as_str().unwrap();
        let agent = a["agent_id"].as_str().unwrap_or("");
        let mut delay = false;
        let result = match name {
            "conversation_create" => {
                let id = key(&[pack, a["session_id"].as_str().unwrap()]);
                db.conversations.entry(id.clone()).or_insert_with(
                    || json!({"id":id,"agent_id":agent,"datapack_id":pack,"title":a["title"]}),
                );
                db.messages.entry(id.clone()).or_default();
                json!({"id":id})
            }
            "conversation_add_message" => {
                assert_eq!(db.conversations[conv]["agent_id"], agent);
                if db.fail_commits
                    && a["input"].as_str().is_some_and(|s| {
                        s.starts_with(STATE_MARKER) && s.contains("\"kind\":\"commit\"")
                    })
                {
                    return StatusCode::SERVICE_UNAVAILABLE.into_response();
                }
                let id = key(&[a["seed"].as_str().unwrap()]);
                let list = db.messages.get_mut(conv).unwrap();
                let duplicate = list.iter().any(|m| m["id"] == id);
                if !duplicate {
                    list.push(json!({"id":id,"input":a["input"],"output":a["output"],"metadata":metadata}));
                }
                if !duplicate && metadata["source_client"].is_string() {
                    let fact_id = format!("fact-{id}");
                    db.memories.insert(fact_id.clone(),json!({"id":fact_id,"memory":"Automatic fact: synthetic demo uses Rust.","agent_id":agent,"datapack_id":pack}));
                }
                json!({"message_id":id})
            }
            "conversation_list" => {
                let offset = a["offset"].as_u64().unwrap_or(0) as usize;
                let limit = a["limit"].as_u64().unwrap_or(20) as usize;
                json!({"conversations":db.conversations.values().filter(|c|c["datapack_id"]==pack).skip(offset).take(limit).cloned().collect::<Vec<_>>()})
            }
            "conversation_get" => {
                if db.conversations[conv]["agent_id"] != agent {
                    json!({"error":"agent_id_mismatch"})
                } else {
                    let offset = a["offset"].as_u64().unwrap_or(0) as usize;
                    let limit = a["limit"].as_u64().unwrap_or(100) as usize;
                    json!({"id":conv,"messages":db.messages[conv].iter().skip(offset).take(limit).cloned().collect::<Vec<_>>()})
                }
            }
            "memory_get_all" => {
                let page = a["page"].as_u64().unwrap_or(1) as usize;
                let size = a["page_size"].as_u64().unwrap_or(20) as usize;
                let promoted = a["promoted"] == true;
                let bucket = if promoted { &db.promoted } else { &db.memories };
                let memories: Vec<_> = bucket
                    .values()
                    .filter(|m| m["datapack_id"] == pack)
                    .cloned()
                    .collect();
                let key = if promoted {
                    "promoted_memories"
                } else {
                    "memories"
                };
                json!({(key):memories.iter().skip((page-1)*size).take(size).map(|m| json!({"id":m["id"],"data":m["memory"],"agent_id":m["agent_id"]})).collect::<Vec<_>>(),"total":memories.len(),"total_pages":memories.len().div_ceil(size).max(1)})
            }
            "memory_get_by_id" => db
                .memories
                .get(a["memory_id"].as_str().unwrap())
                .cloned()
                .unwrap_or(json!({"error":"not_found"})),
            "memory_add" => {
                db.serial += 1;
                let id = format!("memory-{}", db.serial);
                db.memories.insert(
                    id.clone(),
                    json!({"id":id,"memory":a["text"],"agent_id":agent,"datapack_id":pack}),
                );
                delay = db.delay_add;
                db.delay_add = false;
                json!({"results":[{"id":id,"memory":a["text"]}]})
            }
            "memory_update" => {
                let m = db
                    .memories
                    .get_mut(a["memory_id"].as_str().unwrap())
                    .unwrap();
                assert_eq!(m["agent_id"], agent);
                m["memory"] = a["text"].clone();
                json!({"success":true})
            }
            "memory_promote" => {
                if db.fail_promotion {
                    return StatusCode::SERVICE_UNAVAILABLE.into_response();
                }
                let id = a["memory_ids"][0].as_str().unwrap();
                let m = db.memories.remove(id).expect("unknown promotion id");
                assert!(m["memory"].as_str().unwrap().contains("publication_id"));
                db.promoted.insert(id.into(), m);
                json!({"success":true})
            }
            "memory_search" => json!({"results":db.memories.values().collect::<Vec<_>>()}),
            "context_search" => {
                json!({"results":{"memory":db.memories.values().collect::<Vec<_>>(),"knowledge_base":[],"conversation":{"hits":[],"thread":[]}},"source_status":{"memory":"ok","knowledge_base":"ok","conversation":"ok"}})
            }
            _ => unreachable!(),
        };
        let content = if db.calls.len() % 2 == 0 {
            json!({"structuredContent":result})
        } else {
            json!({"content":[{"type":"text","text":result.to_string()}]})
        };
        (
            json!({"jsonrpc":"2.0","id":v["id"],"result":content}),
            delay,
            db.sse,
        )
    };
    if delay {
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    if sse {
        // Keep the SSE connection open after the reply to test incremental consumption.
        use futures_util::StreamExt;
        let event = format!(
            "event: message\r\ndata: {{\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\"}}\r\n\r\nevent: message\r\ndata: {response}\r\n\r\n"
        );
        let chunks: Vec<_> = event
            .as_bytes()
            .chunks(19)
            .map(|b| Ok::<_, std::convert::Infallible>(axum::body::Bytes::copy_from_slice(b)))
            .collect();
        let stream = futures_util::stream::iter(chunks).chain(futures_util::stream::pending());
        (
            [("content-type", "text/event-stream")],
            axum::body::Body::from_stream(stream),
        )
            .into_response()
    } else {
        Json(response).into_response()
    }
}
async fn llm(
    State(state): State<Arc<Mutex<Db>>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Json<Value> {
    assert!(headers.contains_key("content-type"));
    let input: Value =
        serde_json::from_str(body["messages"][1]["content"].as_str().unwrap()).unwrap();
    let task = input["task"].as_str().unwrap();
    let input = &input["input"];
    let mut db = state.lock().unwrap();
    db.llm_calls.push(task.into());
    db.llm_requests.push((headers.clone(), body.clone()));
    let output = match task {
        "extract" => {
            let ids: Vec<_> = input["source_documents"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r["run_id"].clone())
                .collect();
            json!({"selected_run_ids":if db.bad_extract {vec![json!("invented")]}else{ids},"skip_run_ids":[],"title":"Demo transport contract","body":"Use a deterministic seed and preserve the original evidence. Validation is local."})
        }
        "dedup" => {
            let decision = db.decisions.pop_front().unwrap_or("create".into());
            if decision == "create" || decision == "skip" {
                json!({"decision":decision})
            } else if decision == "merge" {
                json!({"decision":decision,"target_card_id":input["existing_cards"][0]["card_id"]})
            } else {
                json!({"decision":decision,"target_card_id":input["existing_cards"][0]["card_id"],"title":"Updated transport contract","body":"Keep deterministic seeds. Updated evidence confirms retry and restart tests locally; live verification remains pending."})
            }
        }
        "topic_refine" => {
            json!({"assignments":input["cards"].as_array().unwrap().iter().enumerate().map(|(i,c)|json!({"card_id":c["card_id"],"topic_key":format!("storage-detail-{i}"),"topic_title":format!("Storage detail {i}")})).collect::<Vec<_>>()})
        }
        "topic_consolidate" => {
            json!({"topics":[{"topic_key":"memory-platform","topic_title":"Memory platform","card_ids":if db.bad_topics{vec![]}else{input["cards"].as_array().unwrap().iter().map(|c|c["card_id"].clone()).collect::<Vec<_>>()}}]})
        }
        _ => panic!("unknown LLM task"),
    };
    Json(
        json!({"choices":[{"message":{"content":output.to_string()},"finish_reason":if db.truncated_llm {"length"} else {"stop"}}]}),
    )
}

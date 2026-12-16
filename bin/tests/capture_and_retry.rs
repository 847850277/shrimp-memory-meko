use axum::{Json, Router, routing::post};
use serde_json::json;
use shrimp_memory_meko_bin::{
    capture::{capture, capture_from_payload},
    delivery::Delivery,
};
use std::{
    io::Write,
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

#[test]
fn codex_turn_scoping_preserves_steering_and_excludes_reasoning() {
    let rows = vec![
        json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"old"}}),
        json!({"type":"event_msg","payload":{"type":"user_message","message":"Old request"}}),
        json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"current"}}),
        json!({"type":"event_msg","timestamp":"2026-01-01T00:00:01Z","payload":{"type":"user_message","message":"Implement cache"}}),
        json!({"type":"event_msg","timestamp":"2026-01-01T00:00:02Z","payload":{"type":"user_message","message":"Include TTL"}}),
        json!({"type":"response_item","payload":{"role":"assistant","channel":"analysis","content":[{"type":"output_text","text":"Hidden reasoning"}]}}),
        json!({"type":"response_item","timestamp":"2026-01-01T00:00:03Z","payload":{"role":"assistant","content":[{"type":"output_text","text":"Cache implemented; not tested"}]}}),
        json!({"type":"event_msg","payload":{"type":"task_complete","turn_id":"current"}}),
        json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"later"}}),
        json!({"type":"event_msg","payload":{"type":"user_message","message":"Later request"}}),
    ];
    let transcript = rows
        .into_iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    let p = json!({"session_id":"s","turn_id":"current"});
    let a = capture("codex", &p, Some(&transcript), "demo")
        .unwrap()
        .unwrap();
    let b = capture("codex", &p, Some(&transcript), "demo")
        .unwrap()
        .unwrap();
    assert_eq!(a.request, "Implement cache\n\nInclude TTL");
    assert_eq!(a.response, "Cache implemented; not tested");
    assert_eq!(a.run_id, b.run_id);
    assert!(
        !serde_json::to_string(&a)
            .unwrap()
            .contains("Hidden reasoning")
    );
}
#[test]
fn antigravity_nested_flat_idle_and_transcript_preference() {
    assert!(
        capture(
            "antigravity",
            &json!({"common":{"conversationId":"s"},"stopHookArgs":{"fullyIdle":false}}),
            None,
            "demo"
        )
        .unwrap()
        .is_none()
    );
    let flat = json!({"conversation_id":"s","fully_idle":true,"last_user_input":"<USER_REQUEST>Question</USER_REQUEST>\n<ADDITIONAL_METADATA>private","final_model_output":"Answer"});
    let a = capture("antigravity", &flat, None, "demo")
        .unwrap()
        .unwrap();
    assert_eq!(a.request, "Question");
    assert_eq!(a.response, "Answer");
    let temp = tempfile::tempdir().unwrap();
    let p = temp.path().join("transcript.jsonl");
    std::fs::write(&p, "invalid").unwrap();
    std::fs::write(temp.path().join("transcript_full.jsonl"),"{\"step_index\":0,\"source\":\"USER_EXPLICIT\",\"type\":\"USER_INPUT\",\"content\":\"Full question\"}\n{\"step_index\":1,\"source\":\"MODEL\",\"type\":\"PLANNER_RESPONSE\",\"content\":\"Full response\"}").unwrap();
    let run = capture_from_payload(
        "antigravity",
        &json!({"conversationId":"s","transcriptPath":p}),
        "demo",
    )
    .unwrap()
    .unwrap();
    assert_eq!(run.request, "Full question");
    assert_eq!(run.response, "Full response");
}
#[test]
fn claude_blocks_tool_results_and_recursive_stop_are_handled() {
    let p = json!({"session_id":"s","stop_hook_active":false});
    let text = "{\"type\":\"user\",\"uuid\":\"u1\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"text\",\"text\":\"Fix demo\"}]}}\n{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"tool_result\",\"content\":\"tool output\"}]}}\n{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"thinking\",\"thinking\":\"private\"},{\"type\":\"text\",\"text\":\"Done\"}]}}";
    let a = capture("claude-code", &p, Some(text), "demo")
        .unwrap()
        .unwrap();
    assert_eq!(a.request, "Fix demo");
    assert_eq!(a.response, "Done");
    assert!(
        capture(
            "claude-code",
            &json!({"stop_hook_active":true}),
            None,
            "demo"
        )
        .unwrap()
        .is_none()
    );
}
#[test]
fn malformed_missing_and_oversize_evidence_are_not_fabricated() {
    assert!(capture("codex", &json!({}), None, "demo").is_err());
    assert!(capture("codex", &json!({"session_id":"s"}), Some("invalid"), "demo").is_err());
    assert!(
        capture(
            "codex",
            &json!({"session_id":"s","request":"x".repeat(1_000_001)}),
            None,
            "demo"
        )
        .is_err()
    );
}
#[test]
fn hook_cli_failure_never_blocks_agent_completion() {
    for (command, expected) in [
        ("codex-stop", json!({"continue":true})),
        ("claude-code-stop", json!({})),
        ("antigravity-stop", json!({"decision":"allow"})),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_meko-bin"))
            .args([
                "--no-config",
                "--spool",
                temp.path().to_str().unwrap(),
                command,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"invalid JSON")
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap(),
            expected
        );
    }
}
#[tokio::test]
async fn http_outage_keeps_run_durable_then_flush_deduplicates() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let temp = tempfile::tempdir().unwrap();
    let delivery = Delivery {
        server_url: format!("http://{address}"),
        token: None,
        spool: temp.path().into(),
        timeout: Duration::from_millis(50),
    };
    let run = capture(
        "codex",
        &json!({"session_id":"s","request":"Question","response":"Answer"}),
        None,
        "demo",
    )
    .unwrap()
    .unwrap();
    assert!(delivery.submit(&run).await.is_err());
    assert!(temp.path().join(format!("{}.json", run.run_id)).exists());
    assert!(!temp.path().join(format!("{}.done", run.run_id)).exists());
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    let app = Router::new().route(
        "/api/v1/prompt-runs",
        post(move |Json(v): Json<serde_json::Value>| {
            let seen = seen.clone();
            async move {
                seen.fetch_add(1, Ordering::SeqCst);
                Json(json!({"run_id":v["run_id"],"message_id":"synthetic-message"}))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind(address).await.unwrap();
    let handle = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    assert_eq!(delivery.flush().await.unwrap(), 1);
    assert_eq!(delivery.submit(&run).await.unwrap(), 0);
    assert_eq!(count.load(Ordering::SeqCst), 1);
    handle.abort();
}

#[tokio::test]
async fn concurrent_capture_persists_before_delivery_lock() {
    use fs2::FileExt;
    let temp = tempfile::tempdir().unwrap();
    let lock = std::fs::File::create(temp.path().join(".lock")).unwrap();
    lock.lock_exclusive().unwrap();
    let delivery = Delivery {
        server_url: "http://127.0.0.1:1".into(),
        token: None,
        spool: temp.path().into(),
        timeout: Duration::from_millis(10),
    };
    let run = capture(
        "claude-code",
        &json!({"session_id":"s","request":"Keep this evidence","response":"Captured"}),
        None,
        "demo",
    )
    .unwrap()
    .unwrap();
    assert!(delivery.submit(&run).await.is_err());
    assert!(temp.path().join(format!("{}.json", run.run_id)).is_file());
}

#[test]
fn duplicate_codex_wire_records_do_not_duplicate_steering_or_reset_start() {
    let rows = vec![
        json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"t"}}),
        json!({"type":"event_msg","timestamp":"2026-01-01T00:00:00Z","payload":{"type":"user_message","message":"First"}}),
        json!({"type":"response_item","payload":{"role":"user","content":[{"type":"input_text","text":"First"}]}}),
        json!({"type":"event_msg","timestamp":"2026-01-01T00:00:02Z","payload":{"type":"user_message","message":"Second"}}),
        json!({"type":"response_item","payload":{"role":"user","content":[{"type":"input_text","text":"Second"}]}}),
        json!({"type":"event_msg","timestamp":"2026-01-01T00:00:05Z","payload":{"type":"agent_message","message":"Done"}}),
    ];
    let transcript = rows
        .into_iter()
        .map(|r| r.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    let run = capture(
        "codex",
        &json!({"session_id":"s","turn_id":"t"}),
        Some(&transcript),
        "demo",
    )
    .unwrap()
    .unwrap();
    assert_eq!(run.request, "First\n\nSecond");
    assert_eq!(run.duration_ms, Some(5000));
    assert!(
        capture(
            "codex",
            &json!({"session_id":"s","turn_id":"missing"}),
            Some(&transcript),
            "demo"
        )
        .is_err()
    );
}

#[test]
fn isolated_seed_without_home_does_not_fall_back_to_installed_credentials() {
    let temp = tempfile::tempdir().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_meko-bin"))
        .env_clear()
        .env("SHRIMP_PROJECT", "harbor-checkout")
        .env("SHRIMP_SPOOL", temp.path())
        .args(["--no-config", "context"])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap(),
        json!({"project":"harbor-checkout","datapack_id":null})
    );
}

#[cfg(unix)]
#[tokio::test]
async fn background_hook_pins_destination_groups_git_subdirs_and_records_only_receipt_ids() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("example");
    let nested = root.join("src");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::create_dir(root.join(".git")).unwrap();
    let outbox = temp.path().join("outbox");
    let config = temp.path().join("client");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let token = "t".repeat(40);
    std::fs::write(&config,format!("SHRIMP_SERVER_URL=http://{addr}/meko\nINGEST_TOKEN={token}\nMEKO_DATAPACK_ID=isolated\nSHRIMP_PROJECT=auto\nSHRIMP_SPOOL={}\n",outbox.display())).unwrap();
    let exec = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_meko-bin"));
        cmd.env_clear()
            .env("SHRIMP_SERVER_URL", "http://127.0.0.1:1")
            .env("SHRIMP_PROJECT", "wrong-project")
            .env("INGEST_TOKEN", "incorrect")
            .arg("--config")
            .arg(&config);
        cmd
    };
    std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(!exec().arg("context").output().unwrap().status.success());
    std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o600)).unwrap();
    let result = exec().current_dir(&root).arg("context").output().unwrap();
    let ctx: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    let project = ctx["project"].as_str().unwrap();
    assert!(project.starts_with("example-"));
    assert_eq!(ctx, json!({"project":project,"datapack_id":"isolated"}));
    let payload = json!({"session_id":"s","turn_id":"1","cwd":nested,"request":"Private question","last_assistant_message":"Private answer"});
    let mut child = exec()
        .args(["--background", "codex-stop"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(payload.to_string().as_bytes())
        .unwrap();
    // The HTTP listener cannot reply until after the hook has exited.
    let output = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::task::spawn_blocking(move || child.wait_with_output().unwrap()),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(output.status.success() && output.stderr.is_empty());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap(),
        json!({"continue":true})
    );
    let expected = capture("codex", &payload, None, project).unwrap().unwrap();
    let receipt = outbox.join(format!("{}.done", expected.run_id));
    assert!(receipt.with_extension("json").is_file());
    let app=Router::new().route("/meko/api/v1/prompt-runs",post(move |headers: axum::http::HeaderMap,Json(run):Json<serde_json::Value>| {
        let token=token.clone();
        async move{
            assert_eq!(headers["authorization"],format!("Bearer {token}"));
            Json(json!({"run_id":run["run_id"],"conversation_id":"c","writer_agent_id":"w","message_id":"m","debug":"Private answer"}))
        }
    }));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    tokio::time::timeout(Duration::from_secs(5), async {
        while !receipt.exists() || receipt.with_extension("json").exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&std::fs::read(receipt).unwrap()).unwrap(),
        json!({"http_status":200,"run_id":expected.run_id,"conversation_id":"c","writer_agent_id":"w","message_id":"m"})
    );
    server.abort();
}

#[test]
fn codex_completed_user_messages_exclude_injected_context_and_preserve_legacy_prompts() {
    let p = json!({"session_id":"synthetic","turn_id":"t","last_assistant_message":"Checked"});
    let mut lines = vec![
        json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"t"}}),
        json!({"type":"response_item","payload":{"type":"message","role":"user","content":[
            {"type":"input_text","text":"<environment_context>machine details</environment_context>"},
            {"type":"input_text","text":"# AGENTS.md instructions for fixture\n<INSTRUCTIONS>internal</INSTRUCTIONS>"},
            {"type":"input_text","text":"Please explain AGENTS.md."}
        ]}}),
        json!({"type":"turn_context","payload":{"turn_id":"t"}}),
    ];
    let parse = |rows: &[serde_json::Value]| {
        let transcript = rows
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        capture("codex", &p, Some(&transcript), "demo")
            .unwrap()
            .unwrap()
            .request
    };
    assert_eq!(parse(&lines), "Please explain AGENTS.md.");
    lines.push(json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Synthetic host context"}]}}));
    for msg in ["Please explain AGENTS.md.", "Include the tests."] {
        lines.push(json!({"type":"event_msg","payload":{"type":"item_completed","turn_id":"t","item":{"type":"UserMessage","content":[{"type":"text","text":msg}]}}}));
    }
    assert_eq!(
        parse(&lines),
        "Please explain AGENTS.md.\n\nInclude the tests."
    );
}

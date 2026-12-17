English | [简体中文](README.zh-CN.md)

# Shrimp Memory for Meko

**ContextCon · Track 1 · One Memory, Every Coding Agent**

Shrimp saves coding conversations from Codex, Claude Code, and Antigravity in Meko. It distills those exchanges into knowledge cards that link back to the original requests and replies. In a new session, a different agent can use Meko’s native MCP tools and the `shrimp-meko-recall` skill to check what the team decided, why, and what still needs testing.

[Open the read-only demo](https://myapi.zhengpengde.vip/meko/) · [Run the handoff](docs/hackathon-demo.md) · [Set up Stop hooks](#stop-hooks) · [Explore the Meko API mapping](docs/meko-mapping.md)

## Try the handoff

The Harbor Checkout team wanted prices to stay cached for **90 seconds**. The SDK interpreted `90` as **90 milliseconds**.

1. Open **Checkout price cache**, select **Run 2**, and expand **Source IDs**. The original reply shows where the adapter converts seconds to milliseconds and which checks ran locally.
2. Switch to **Payment webhook deduplication**. The team agreed on a deduplication key, but integration tests are still pending.

The demo serves a reviewed snapshot. It uses synthetic Codex events, real Meko conversations, a Vertex model, and native MCP lookups under a separate Claude Code reader ID. Visitors need no credentials. The [demo guide](docs/hackathon-demo.md) covers live setup and a handoff experiment that checks six fields.

To test locally without an account, run `cargo test --workspace` and `node scripts/check_ui.mjs`. For live capture, connect [`meko-bin`](#stop-hooks) to a private collector, then [recall a decision](#recall-with-native-meko-mcp) in another session. The [deployment guide](docs/deployment.md) explains how to keep private traffic separate from the public demo.

## How it works

The Rust workspace defines two packages with `members = ["bin", "server"]`. Meko conversations hold the original turns (runs), processing plans, and checkpoints. Meko memories hold the complete cards and topic index. Local state consists of queued turns, delivery receipts, and locks. Shrimp has no local database and exposes no MCP server of its own.

```mermaid
flowchart TB
  A["Codex / Claude Code / Antigravity · Stop"] --> B["meko-bin + local outbox"]
  B -->|HTTPS + private Bearer token| C["POST /api/v1/prompt-runs"]
  C --> D["storage/meko · Streamable HTTP client"]
  D --> M["Meko native MCP"]
  U["Agent + shrimp-meko-recall"] -->|direct lookup| M
  M --> R["Conversations · runs and worker journal"]
  M --> K["Memories · cards and topic index"]
  R --> W["Distiller · select sources and revise cards"]
  W --> D
  K --> T["Topic worker · classify and consolidate"]
  T --> D
  K -->|reviewed export| V["Read-only showcase · /meko/ui"]
```

The distiller selects source runs, then decides whether to create a card (`create`), add evidence (`merge`), replace the full body (`update_memory`), or skip the selection (`skip`). The topic worker groups the cards and consolidates the index. The optional `showcase` process reads a manually exported snapshot.

## Start the collector

You need Rust 1.97.0 (pinned in the repository), a Meko user API key, and a writable datapack. Distillation also requires an OpenAI-compatible model. Allow extra time for the first build. The 30-second startup estimate assumes the binaries and credentials are ready.

In Bash, build the workspace and enter the credentials at the prompts. Keep them out of the repository.

```bash
cargo build --release --workspace
read -rsp 'Meko API key: ' MEKO_API_KEY
export MEKO_API_KEY
read -rp 'Meko datapack ID: ' MEKO_DATAPACK_ID
export MEKO_DATAPACK_ID
export MEKO_MCP_URL=https://mcp.mekodata.ai/mcp
export LLM_BACKEND=disabled
./target/release/shrimp-memory-meko-server serve
```

Open `http://127.0.0.1:8090/ui`. With `LLM_BACKEND=disabled`, the collector saves the original text and leaves new runs pending. It generates no placeholder cards. To process those runs, stop the server, configure the model in the same shell, and restart it.

```bash
export LLM_BACKEND=openai
read -rp 'Full chat-completions URL: ' LLM_URL
export LLM_URL
read -rp 'Model name: ' LLM_MODEL
export LLM_MODEL
read -rsp 'LLM API key: ' LLM_API_KEY
export LLM_API_KEY
./target/release/shrimp-memory-meko-server serve
```

Set `LLM_URL` to the full OpenAI-compatible `/chat/completions` URL. All model requests, including retries, share the process limits `LLM_RPM` (default 30) and `LLM_CONCURRENCY` (default 2).

| `LLM_BACKEND` | Request behavior |
| --- | --- |
| `openai` | Uses Bearer authentication when a key is configured. |
| `vertex` | Uses the OpenAI-compatible Vertex endpoint with `x-goog-api-key`. Gemini `generateContent` and automatic OAuth token refresh are unsupported. |
| `aiping` | Uses Bearer authentication and sends `enable_thinking=false`. |

## Stop hooks

Enable capture only in workspaces where you can send visible requests and replies to Meko and the configured model. Keep secrets out of the conversation.

### Install and configure meko-bin

Run `scripts/install-meko-bin.sh` to build and atomically install `~/.local/bin/meko-bin`. Set `MEKO_BIN_DIR` to choose another directory. If the installed binary differs from the new build, the installer backs it up before replacing it. Existing hooks and MCP settings stay intact.

Set up a [private collector](docs/deployment.md) first. Outside the repository, create `~/.config/shrimp-memory-meko/config.env` with mode `600` and set its parent directory to `700`. Use one unquoted `KEY=value` per line. Replace the placeholders, including the angle brackets, and use absolute paths. Keep the file off screen during recordings.

```text
SHRIMP_SERVER_URL=<HTTPS collector base including the mount prefix>
INGEST_TOKEN=<private collector bearer value>
SHRIMP_PROJECT=auto
SHRIMP_SPOOL=<absolute private outbox directory>
MEKO_DATAPACK_ID=<private datapack ID for recall>
```

- **Destination.** The client appends `/api/v1/prompt-runs` to the base URL. An explicit `--config` pins the URL, token, project, and outbox even when other hooks set environment variables. The client needs no Meko API key.
- **Project.** With `SHRIMP_PROJECT=auto`, the client combines the nearest Git root’s directory name with a hash of its canonical path. Outside Git it uses the working directory. Agents in the same worktree share a project name. Set the same fixed name on each device for cross-device use.
- **Datapack.** Run `meko-bin context` to check the project name and recall datapack ID. They must match the server’s mapping. Only the server chooses the destination datapack for a submitted turn.
- **Isolated demos.** Use `--no-config` in a separate environment with a dedicated `SHRIMP_SPOOL`. Never share an outbox between collectors. Background delivery requires a private config file.

### Register each hook once

Back up your settings. **Append** the relevant entry and keep existing commands. Replace `/path/to` with the appropriate absolute paths on your machine.

**[Codex](https://learn.chatgpt.com/docs/hooks)** — In `~/.codex/hooks.json`, append this group to the `hooks.Stop` array.

```json
{
  "hooks": [
    {
      "type": "command",
      "command": "/path/to/meko-bin --config /path/to/config.env --background codex-stop",
      "timeout": 10
    }
  ]
}
```

**[Claude Code](https://code.claude.com/docs/en/hooks)** — In `~/.claude/settings.json`, append this group to the `hooks.Stop` array.

```json
{
  "hooks": [
    {
      "type": "command",
      "command": "/path/to/meko-bin --config /path/to/config.env --background claude-code-stop",
      "timeout": 10
    }
  ]
}
```

**[Antigravity](https://antigravity.google/docs/hooks/)** — In `~/.gemini/config/hooks.json`, add the `shrimp-meko-capture` key to the existing object.

```json
{
  "shrimp-meko-capture": {
    "Stop": [
      {
        "type": "command",
        "command": "/path/to/meko-bin --config /path/to/config.env --background antigravity-stop",
        "timeout": 10
      }
    ]
  }
}
```

The linked hook references cover the configuration files and Stop payloads. Your client may ask you to trust the project and reload hooks. Transcript formats can change between versions. If one changes, save a sanitized sample and add a regression test.

### What gets captured

| Client | Handling of Stop events |
| --- | --- |
| Codex | Prefers completed `UserMessage` entries and filters environment blocks and injected repository instructions. Supports `turn_id` selection, JSONL transcripts, follow-up requests, and notify-style payloads. If Stop omits the transcript path, the client can locate the session file and read it without modifying it. |
| Claude Code | Reads Stop JSON, text blocks, and transcripts. Ignores tool results, thinking blocks, and recursive Stop events. |
| Antigravity | Accepts flat and nested payloads and prefers the full transcript. Skips `fullyIdle=false` events while background work continues, except on error or cancellation. |

Capture keeps the request, visible reply, timing, and capture metadata. It excludes hidden reasoning and rejects invalid or oversized evidence without inventing or silently truncating content.

### Delivery and retries

With `--background`, the hook saves the turn to the private outbox before starting a detached `flush` process with disconnected standard streams. The hook can finish without waiting for the network, even if delivery fails. No client daemon is needed.

- **Success.** HTTP 200 means Meko assigned a message ID to the original turn. Distillation and indexing follow asynchronously. After checking the acknowledgement, the client removes the queued text and keeps a `.done` receipt with the HTTP status and source IDs.
- **Failure.** The queued text stays in a file with permissions set to `600`. The next hook retries delivery, or you can run `meko-bin flush`.

## Recall with native Meko MCP

### Connect the agent

Point the agent’s MCP client at `https://mcp.mekodata.ai/mcp`. Use the [official Meko authentication flow](https://docs.mekodata.ai/use-meko/connect/) supported by the client. For manual API key setup, send `Authorization: Bearer <API key>` and `User-Agent: meko-mcp-installer/1.0`. Keep credentials in protected local settings or environment references. Do not register the collector’s HTTP endpoint as an MCP server.

Copy the `shrimp-meko-recall` folder containing [SKILL.md](skills/shrimp-meko-recall/SKILL.md) into your client’s skills directory. Keep credentials separate.

| Client | Project skills directory | Global skills directory |
| --- | --- | --- |
| Codex | `.agents/skills/` | `~/.agents/skills/` |
| Claude Code | `.claude/skills/` | — |
| Antigravity | `.agents/skills/` | `~/.gemini/config/skills/` |

Add `meko` alongside existing MCP servers. Restrict access to header helpers and files containing credentials to your user account.

- **Codex** — Under `[mcp_servers.meko]`, set `url` and configure `http_headers_helper` to return request headers as JSON.
- **Antigravity** — Under `mcpServers.meko`, set `serverUrl` and `headers`.

Validate the TOML or JSON, check that the hook is enabled and trusted, and restart the client. Confirm that the skill appears in the client’s skill manager.

### Check a decision against the original turn

Allow time for indexing, then open a new session in the same project and ask the agent to verify the decision.

> Use shrimp-meko-recall to find our last design decision. Check the original request and reply, cite the run ID, and tell me which tests are still outstanding.

The skill uses `context_search`, `memory_search`, `memory_get_all`, and `memory_get_by_id` to find and read complete `[SHRIMP_CARD v1]` cards. It uses `[SHRIMP_TOPIC_INDEX v1]` to navigate topics, calls `conversation_get` with the original writer’s ID, and checks later turns for corrections. The workers ignore unmarked facts extracted automatically by Meko.

Each source reference records `conversation_id + message_id + writer_agent_id + run_id`. The default writer is `shrimp-collector`. The original run also records the actual `source_client`.

**Agents signed in to the same Meko account can retrieve working cards without publishing them.** Working lists use `mine=true` because maintainers may otherwise see other members’ records. By default, a reviewer runs `publish` separately. Reserve `MEKO_AUTO_PROMOTE_PROJECTS` for explicitly named synthetic projects. Promotion in Meko does not refresh the public snapshot.

## Verify a live Meko connection

Configure credentials for a dedicated demo datapack and stop the running collector. **The probe leaves synthetic records in that datapack.**

```bash
cargo run --release -p shrimp-memory-meko-server -- probe-meko
```

If the binary is already built, run `./target/release/shrimp-memory-meko-server probe-meko` directly.

The probe checks `tools/list`, deduplication by session and message seed, memory writes and reads, both search tools, and cross-agent permissions. It creates a memory, updates it, and verifies the result. It waits for the new conversation to become readable, though search indexing may take longer.

### Recorded results

On 2026-12-16, Meko MCP v3.2.4 returned **49 tools**. A Vertex model distilled **3 synthetic Codex turns** into **2 cards** organized under **2 topics**. Reviewers promoted **2 copies**. Fresh worker processes reported `processed=0` and `classified=0` on rerun.

The handoff replay used separate Claude Code and Antigravity reader IDs to verify recall through native MCP. A real Codex CLI Stop event also exercised private capture, cross-client recall, and isolation from the public demo. See the [experiment and its limits](docs/hackathon-demo.md) and [Meko API observations](docs/meko-mapping.md).

## Publish a read-only demo

Keep `serve` private and set `INGEST_TOKEN`. Run `showcase` as a separate public process. **Use synthetic projects only.** A snapshot includes the full text of every linked turn even though the exporter removes capture metadata and hashes session IDs.

1. In the private UI, review each card and its original requests and replies. Note the card ID and revision. Stop the private worker before running maintenance commands.
2. Set `CARD_ID` and `REV` for each approved card and run `publish` once per revision. This promotes an independent copy in Meko. The working card remains editable.

```bash
server=./target/release/shrimp-memory-meko-server
"$server" publish harbor-checkout "$CARD_ID" "$REV"
```

After publishing every reviewed card, export to a new file. The exporter checks the topic index signature, promoted copies, search hits, and all four source identifiers.

```bash
"$server" export-demo harbor-checkout claude_code:harbor-checkout /tmp/harbor.snapshot.json
```

Review the exported file, then start a separate process without credentials.

```bash
env -i "$server" showcase /tmp/harbor.snapshot.json --listen 127.0.0.1:8091
```

The UI assets are embedded. The server supports `/`, `/ui`, and subpaths behind a reverse proxy that strips the mount prefix. It has no ingestion or management routes and makes no Meko or model calls when visitors browse. To refresh the site, review and export a new snapshot, then restart the public process with that read-only file. See the [deployment steps](docs/deployment.md).

## Operations and limits

| Setting | Default | Purpose |
| --- | --- | --- |
| `SHRIMP_LISTEN` | `127.0.0.1:8090` | Private collector address |
| `MEKO_TIMEOUT_SECONDS` | `30` | Meko request timeout in seconds |
| `WORKER_INTERVAL_SECONDS` | `60` | Time between full scans in seconds |
| `DISTILL_WINDOW` | `12` | Maximum runs per window |
| `DISTILL_OVERLAP` | `3` | Runs shared by adjacent windows |
| `SHRIMP_WORKER_LOCK` | `/tmp/shrimp-memory-meko-worker.lock` | Single-host writer lock |

- **Network access.** Binding to a non-loopback address requires `INGEST_TOKEN`. Use an HTTPS reverse proxy for external access. Send credentials over plain HTTP only on loopback. `/health` checks process liveness. Use `probe-meko` to check Meko compatibility.
- **Scheduling.** Successful ingestion wakes the workers immediately. Ingestion never waits for the model. The two workers run serially per project. Within each window, runs remain pending until the distiller selects or explicitly skips them.
- **One writer.** Run a single writer process. The lock cannot coordinate replicas across hosts. Meko provides neither cross-card transactions nor compare-and-swap (CAS), so distributed exactly-once processing is not guaranteed.
- **Recovery.** The worker records a plan in the state conversation before writing cards. It commits a checkpoint only after reading back all writes. After a restart, it replays the saved plan without asking the model to decide again. Processed fingerprints determine which runs are pending. The watermark is informational, so late arrivals remain eligible.
- **Uncertain writes.** `memory_add` has no idempotency key. The worker checks for duplicates and records the attempt before writing. After a timeout it scans every page for the same card and batch. If found, processing resumes. An ambiguous result pauses the batch, even if the process stopped just before sending the write. Follow the [manual recovery procedure](docs/meko-mapping.md). The service never discards the attempt or retries the add blindly.
- **Pagination and size.** Complete scans require a recent Meko version that returns `total` and `total_pages`. The worker cannot confirm completeness without both. Concurrent changes can defer a scan. The combined request and reply size is limited to 1 MB (1,000,000 bytes). Card bodies are limited to 9,000 Unicode characters. Large projects need additional partitioning and capacity planning.

Stop the running worker before using `distill-once`, `topics`, or `topics --all` for maintenance. The read-only UI lets you navigate from a topic to a complete card and then to the original run. It requires no frontend build and offers no memory editing controls.

## Local checks

The [acceptance workflow](.github/workflows/ci.yml) runs these checks without live Meko credentials.

```bash
cargo fmt --all -- --check
cargo test --workspace --locked
cargo check --workspace --release --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
python3 scripts/check_repository.py
node scripts/check_ui.mjs
```

CI also installs the release hook in a temporary directory and checks the CLI. To reproduce that step without touching your installed hooks, run the following in Bash.

```bash
(
  set -e
  work=$(mktemp -d)
  export MEKO_BIN_DIR="$work/shrimp-hooks"
  scripts/install-meko-bin.sh
  "$MEKO_BIN_DIR/meko-bin" --version
  "$MEKO_BIN_DIR/meko-bin" --no-config --project sample context
)
```

[Demo and measured comparison](docs/hackathon-demo.md) · [Porting notes](docs/porting.md) · [Acceptance record](docs/acceptance.md)

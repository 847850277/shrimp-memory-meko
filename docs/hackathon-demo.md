# One Memory, Every Coding Agent

[Open Harbor Checkout](https://myapi.zhengpengde.vip/meko/). The public console contains a reviewed snapshot of synthetic coding turns processed with real Meko and a Vertex model. You can inspect both topics, both published cards and three source runs without credentials.

## A two-minute handoff

1. Open **Checkout price cache**. The team chose 90 seconds. Select **Run 2** to see why passing 90 to the SDK caused near-instant expiration. Expand **Source IDs**. The underlying writer is the collector and the source client is Codex.
2. Open **Memory IDs**. The working card, promoted copy and topic index have separate Meko IDs. The working card can still change. The shared copy records what a reviewer chose to publish.
3. In a fresh Claude Code session with the same dedicated datapack and [recall skill](../skills/shrimp-meko-recall/SKILL.md), ask the question below. Use project-local setup only. Keep credentials off screen. If demonstrating the CLI replay instead, identify the reader as a simulated client.
4. Select **Payment webhook deduplication**. Compare the stable event ID with the per-attempt delivery ID. The original turn explicitly leaves integration testing open.

> Use shrimp-meko-recall on harbor-checkout. How should a new adapter cache prices across stores? Find the expiry boundary and the failure we already fixed. Cite the exact source turns and distinguish local checks from production verification.

## Live Stop and native recall

1. Use a fresh, synthetic workspace with the [private collector](deployment.md) and [installed meko-bin hook](../README.md#stop-hooks). Make sure the CLI and the next reader are in the same working tree. Confirm the project locally with `meko-bin context`. Keep the datapack identifier off camera.
2. In Codex choose a unique, harmless label. Ask it to record a decision for an example queue with a visibility timeout of 73 seconds, four attempts and a dead-letter queue on the fifth. Let the response finish normally. Stop enqueues the turn and returns before HTTPS delivery. A local receipt records HTTP 200 after Meko accepts the raw message.
3. Give the background workers time to create the card and topic. In another session or client ask “Use shrimp-meko-recall to recover the queue decision for my label, verify the original turn and cite the run ID.” Supply only the label as a retrieval hint. Show the answer and matching source IDs. Keep other project data and MCP headers hidden.
4. Compare the public Harbor Checkout tree before and after capture. It has two topics and three reviewed source turns. Anonymous requests to the private project return 404. Ingestion without credentials returns 401. This stage uses a separate private workspace. No automatic publication to the website occurs.

## Reproduce with a dedicated account workspace

Requirements include Rust 1.97.0, Python 3.10+, a fresh dedicated Meko datapack and access to an OpenAI-compatible model. Use an owner or maintainer for explicit publication. Keep the same account across readers. Do not run the collector and maintenance commands concurrently.

```bash
cargo build --release --workspace --locked
server=./target/release/shrimp-memory-meko-server
read -rsp 'Meko key ' MEKO_API_KEY
read -rp 'Dedicated datapack ID ' MEKO_DATAPACK_ID
export MEKO_API_KEY MEKO_DATAPACK_ID
export INGEST_TOKEN="$(python3 -c 'import secrets;print(secrets.token_hex(32))')"
export DISTILL_WINDOW=2 DISTILL_OVERLAP=0
export LLM_BACKEND=disabled
"$server" probe-meko
"$server" serve &
collector=$!
sleep 1
python3 scripts/seed_demo.py
kill -INT "$collector"
wait "$collector"
```

The script posts three synthetic Stop events via `meko-bin --no-config`. It only accepts a loopback collector and bypasses installed client settings. It isolates the outbox in a temporary directory. Allow for asynchronous conversation visibility. Observe the private UI at `http://127.0.0.1:8090/ui` while the collector runs. Use its own token locally only.

```bash
export LLM_BACKEND=openai
read -rp 'HTTPS chat completions URL ' LLM_URL
read -rp 'Model name ' LLM_MODEL
read -rsp 'Model key ' LLM_API_KEY
export LLM_URL LLM_MODEL LLM_API_KEY
"$server" distill-once
"$server" topics
"$server" distill-once
"$server" topics
```

For Vertex's OpenAI-compatible endpoint set `LLM_BACKEND=vertex` instead. Review each card and every referenced turn in the private UI or Meko. Unselected evidence can remain pending and model decisions can differ. For the recorded run, a second process reported zero newly processed runs and zero newly classified cards.

The following steps publish a reviewed, immutable copy into the shared collection. Run the first command block for **each** approved card and retain the price card ID for recall. Do not publish confidential records.

```bash
read -rp 'Reviewed card_id ' CARD_ID
read -rp 'Reviewed revision ' REV
"$server" publish harbor-checkout "$CARD_ID" "$REV"
```

```bash
umask 077
work=$(mktemp -d)
read -rp 'Price card_id ' PRICE_ID
"$server" recall harbor-checkout claude_code:harbor-checkout "$PRICE_ID" \
  'Harbor checkout price cache TTL store isolation SDK milliseconds and missing prices' > "$work/recall.json"
python3 scripts/compare_handoff.py "$work/recall.json"
"$server" export-demo harbor-checkout claude_code:harbor-checkout "$work/demo.snapshot.json"
env -i "$server" showcase "$work/demo.snapshot.json" --listen 127.0.0.1:8091
```

Open `http://127.0.0.1:8091/ui`. The demo server runs without provider credentials. For a public deployment follow the [isolation guide](deployment.md). If the model produced a different set of cards, inspect those cards and rerun the relevant query. Do not substitute guessed source IDs. A search miss can indicate indexing lag.

## Measured comparison

On 2026-12-16 the same Vertex model (`deepseek-ai/deepseek-v4.1-flash-maas`, temperature 0.1) handled six fresh policy requests in three pairs. Within a pair only the evidence field changed, from null to the verified price card body. The common prompt required null for unknowns. The six exact checks were the key format, SDK TTL, missing price, upstream error, zero price and the stale boundary. The ground truth was fixed from the synthetic Codex turns.

| Pair | First condition | No memory | Verified card |
|---|---|---:|---:|
| 1 | No memory | 0/6 | 6/6 |
| 2 | Verified card | 0/6 | 6/6 |
| 3 | No memory | 0/6 | 6/6 |

This measures recovery of a project-specific contract that was absent from the baseline. It is a single-task check, not a measure of overall coding performance, cost or speed. The CLI used separate reader identities on real MCP. The comparison uses a model API, with no claim of three desktop clients running, code merging or an actual checkout rollout.

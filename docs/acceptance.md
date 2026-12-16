# Acceptance record · 2026-12-16

| Gate | Evidence |
|---|---|
| G1 · MCP contract | Real Meko MCP v3.2.4, protocol 2025-03-26, 49 [input schemas](meko-tools-v3.2.4.json). Live `probe-meko` passed. A separate reader verified search hits, complete cards and source IDs. See [mapping](meko-mapping.md). |
| G2 · Architecture | The Rust workspace contains only bin and server. No SQLite or MySQL dependency, database schema, or production MCP server. Agents use native Meko MCP with the recall skill. Only tests host a mock MCP endpoint. |
| G3 · Mock E2E | Eleven Hook tests on Unix, three server unit tests and sixteen server integration tests. Fixtures use the cloud input schemas and emulate both SSE and JSON responses. See the scenario map below. |
| G4 · Rust | 30 tests passed on Linux. Release check, strict Clippy, formatting, release build and the embedded UI test passed. |
| G5 · Privacy | Scan source and release archive separately, including hidden files. Verify Git history and the read-only reference tree independently. Do not commit credentials, runtime snapshots or scan logs. |
| G6 · Delivery | Verify repository visibility and compare the remote main hash with the commit being submitted. Repository publication is a separate owner decision. |

## Scenario map

| Scenario | Tests in `bin/tests` and `server/tests` |
|---|---|
| Stop parsing and delivery | Codex scoped turns and context filtering, Claude text blocks, Antigravity idle/nesting, detached HTTPS delivery and receipts, isolated seed replay |
| Identity and duplicate input | All three clients use one writer, repeated HTTP and MCP seed submissions resolve to the same message |
| Distillation | Overlap, late evidence, create/merge/update/skip, failed commit and saved-plan restart |
| Uncertain memory writes | Lost response reconciliation and a separate persisted attempt that prohibits a blind retry |
| Automatic facts | Unmarked text remains unchanged during revision, classification and publication |
| Topic catalog | Complete coverage, unchanged signatures, stale index rejection and publication of an independent copy |
| Read-only UI | Token rejection and cross-scope denial before upstream calls, explicit promotion allowlist, six browser mount paths, published subset only and zero upstream calls from the public router |

## Live checks

Three synthetic Codex turns yielded two cards, two topics and one index in an isolated datapack. Both reviewed copies were promoted. A repeat publication returned the same ID. New worker processes reported `processed=0` and `classified=0`. The verified snapshot served all three linked runs over HTTPS, and rejected anonymous POST, PUT, PATCH and DELETE. Desktop and mobile browser checks opened both topics and every source. The [handoff experiment](hackathon-demo.md) describes precisely which parts used real providers and which were simulations.

## Installed client check

The private flow used synthetic decisions and separate namespaces. A real isolated Codex CLI produced a Stop event after receiving a fixed response from a local fixture. Its only hook was a copy of the installed `meko-bin` command. This exercised client dispatch without sending fixture data to unrelated integrations. The stored request and answer matched exactly after filtering injected environment context.

The installed Codex and Antigravity Stop commands also accepted realistic JSON payloads. The HTTPS collector returned 200 and woke the Vertex and Topic workers. In a controlled promotion test a classified card had one shared copy. An ordinary private project had none. A new Codex app-server session used the installed native MCP integration. A separate MCP reader used the Antigravity configuration. Both verified search, enumeration, exact lookup and the source text for each test marker. The Antigravity check replayed the event and read its configuration without driving the IDE. Claude Code is covered by parser tests and a separate reader ID in the Harbor handoff.

The public snapshot matched every reviewed source after these writes. A private token could not ingest into the demo project. Direct requests for the private trees or their run IDs returned 404. See [deployment](deployment.md) for the verification procedure.

## Recheck

```bash
cargo test --workspace
cargo check --workspace --release
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
cargo build --release --workspace --locked
python3 scripts/check_repository.py
node scripts/check_ui.mjs
gh repo view 847850277/shrimp-memory-meko --json nameWithOwner,isPrivate,url
git rev-parse HEAD
git ls-remote origin
```

The private credentials and generated submission artifacts are kept outside the source tree.

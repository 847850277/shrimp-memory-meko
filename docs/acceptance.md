# Acceptance record · 2026-12-16

| Gate | Evidence |
|---|---|
| G1 · MCP contract | Real Meko MCP v3.2.4, protocol 2025-03-26, 49 [input schemas](meko-tools-v3.2.4.json). Live `probe-meko` passed. A separate reader verified search hits, complete cards and source IDs. See [mapping](meko-mapping.md). |
| G2 · Architecture | The Rust workspace contains only bin and server. No SQLite or MySQL dependency, database schema, or production MCP server. Agents use native Meko MCP with the recall skill. Only tests host a mock MCP endpoint. |
| G3 · Mock E2E | Eight Hook tests, three server unit tests and fifteen server integration tests. Fixtures use the cloud input schemas and emulate both SSE and JSON responses. See the scenario map below. |
| G4 · Rust | 26 tests passed. Release check, strict Clippy, formatting, release build and the embedded UI test passed. |
| G5 · Privacy | Scan source and release archive separately, including hidden files. Verify Git history and the read-only reference tree independently. Do not commit credentials, runtime snapshots or scan logs. |
| G6 · Delivery | Verify repository visibility and compare the remote main hash with the commit being submitted. Repository publication is a separate owner decision. |

## Scenario map

| Scenario | Tests in `bin/tests` and `server/tests` |
|---|---|
| Stop parsing and delivery | Codex scoped turns, Claude text blocks, Antigravity idle/nesting, retry and durable outbox |
| Identity and duplicate input | All three clients use one writer, repeated HTTP and MCP seed submissions resolve to the same message |
| Distillation | Overlap, late evidence, create/merge/update/skip, failed commit and saved-plan restart |
| Uncertain memory writes | Lost response reconciliation and a separate persisted attempt that prohibits a blind retry |
| Automatic facts | Unmarked text remains unchanged during revision, classification and publication |
| Topic catalog | Complete coverage, unchanged signatures, stale index rejection and publication of an independent copy |
| Read-only UI | Token rejection on the private collector, six browser mount paths, published subset only and zero upstream calls from the public router |

## Live checks

Three synthetic Codex turns yielded two cards, two topics and one index in an isolated datapack. Both reviewed copies were promoted. A repeat publication returned the same ID. New worker processes reported `processed=0` and `classified=0`. The verified snapshot served all three linked runs over HTTPS, and rejected anonymous POST, PUT, PATCH and DELETE. Desktop and mobile browser checks opened both topics and every source. The [handoff experiment](hackathon-demo.md) describes precisely which parts used real providers and which were simulations.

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

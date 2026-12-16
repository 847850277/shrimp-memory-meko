# Shrimp Memory for Meko

[Open the read-only demo](https://myapi.zhengpengde.vip/meko/) · [Run the handoff](docs/hackathon-demo.md) · [Meko API mapping](docs/meko-mapping.md)

**ContextCon · Track 1 · One Memory, Every Coding Agent**

A checkout cache expires after 90 milliseconds. The team meant 90 seconds. Open the first card, select **Run 2**, then expand **Source IDs** to see where the conversion was fixed. Switch to **Payment webhook deduplication** to see a decision still awaiting tests.

The demo uses synthetic Codex events, real Meko conversations, a Vertex model and native MCP lookups under a separate Claude Code reader ID. It serves a verified snapshot. Visitors do not need credentials. To test locally without an account, run `cargo test --workspace` and `node scripts/check_ui.mjs`. The [demo guide](docs/hackathon-demo.md) includes live setup and a six-field handoff experiment.

**Live capture** · Install [meko-bin](#hook-接入) and append a Stop command. A private collector accepts authenticated turns, writes to Meko, then runs the Vertex and Topic workers. In the next session use `shrimp-meko-recall` with native Meko MCP to check the decision against the original text. [How public and private traffic are separated](docs/deployment.md).

**One Memory, Every Coding Agent** · 把 Codex、Claude Code、Antigravity 的编码回合自动保存到 Meko，提炼为完整知识卡，再让任意编码 Agent 通过 **Meko 原生 MCP + 召回 Skill** 找到记忆并核实原始证据。适用于 ContextCon 赛道 1 的跨 Agent 交接演示。

全新独立的 Rust 两包工作区：`members = ["bin", "server"]`。原始 Run、完整卡片、话题目录、加工计划和 checkpoint 全部持久化到 Meko；本地只保留 Hook 的待发送文件、确认标记与进程锁。没有本地数据库，没有对外自建 MCP Server。可选的 `showcase` 模式只读取手动导出的展示快照。

```mermaid
flowchart LR
  A[Codex / Claude Code / Antigravity Stop] --> B[meko-bin + local outbox]
  B -->|HTTPS + private Bearer| C[server /api/v1/prompt-runs]
  C --> D[storage/meko: Streamable HTTP client]
  D --> M[Meko native MCP]
  M --> R[Conversations: original Runs + worker journal]
  M --> K[Memories: complete cards + topic index]
  R --> W[Distiller: select sources → create / merge / update / skip]
  W --> D
  K --> T[Topic Worker: classify + consolidate]
  T --> D
  U[Agent + shrimp-meko-recall skill] -->|direct native MCP| M
  K -->|reviewed demo export| V[Read-only snapshot /meko/ui]
```

## 启动

环境：Rust 1.97.0（仓库内固定）、Meko 用户 API Key、一个可写 datapack。完整提炼还需要 OpenAI 兼容 LLM。首次编译时间取决于机器；以下 30 秒启动步骤以已编译二进制和已准备好的凭据为前提。

```bash
cargo build --release --workspace
# 输入真实值到终端环境；不要保存到仓库。
read -rsp 'Meko API key: ' MEKO_API_KEY
export MEKO_API_KEY
read -rp 'Meko datapack ID: ' MEKO_DATAPACK_ID
export MEKO_DATAPACK_ID
export MEKO_MCP_URL=https://mcp.mekodata.ai/mcp
export LLM_BACKEND=disabled
./target/release/shrimp-memory-meko-server serve
```

打开 `http://127.0.0.1:8090/ui`。`disabled` 模式可采集并保留原文，**不生成假提炼结果、不消费未处理 Run**。启用提炼后重启服务，历史原文将被处理：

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

`LLM_URL` 是完整 OpenAI 兼容 `/chat/completions` 地址。`vertex` 复用原仓的 Vertex **OpenAI 兼容接口 + x-goog-api-key** 方式；不是 Gemini `generateContent` 或 OAuth token 自动刷新器。`aiping` 使用 Bearer 并发送 `enable_thinking=false`。所有模型调用共享进程级 `LLM_RPM`（默认 30）与 `LLM_CONCURRENCY`（默认 2），包含重试。

## Hook 接入

执行 `scripts/install-meko-bin.sh` 编译并原子安装 `~/.local/bin/meko-bin`。可用 `MEKO_BIN_DIR` 指定目标目录。安装脚本只处理该二进制，变更前备份旧版本。已有的其他 Hook 和 MCP 可以继续使用。

首次接入先准备独立的私有采集器，见[部署说明](docs/deployment.md)。在仓库外创建权限为 600 的 `~/.config/shrimp-memory-meko/config.env`，父目录设为 700。文件是逐行的 `KEY=value`，用实际值替换尖括号，不添加引号。路径写成绝对路径。不要在录屏中打开此文件。

```text
SHRIMP_SERVER_URL=<HTTPS collector base including the mount prefix>
INGEST_TOKEN=<private collector bearer value>
SHRIMP_PROJECT=auto
SHRIMP_SPOOL=<absolute private outbox directory>
MEKO_DATAPACK_ID=<private datapack ID for recall>
```

客户端拼接 `/api/v1/prompt-runs`。显式指定 `--config` 时，地址、令牌、项目和队列由此文件锁定，避免其他 Hook 的环境变量改变上报目的地。客户端不使用 Meko API Key。临时演示用 `--no-config` 配合单独的 `SHRIMP_SPOOL` 和独立环境。不要复用其他采集器的队列。

自动项目名取最近的 Git 根目录名和规范路径摘要，无 Git 时使用工作目录。不同 Agent 在同一工作树内使用同一项目名。跨设备可为同一项目指定相同的固定名称。运行 `meko-bin context` 查看项目名和召回用的 datapack ID。必须与服务端映射一致。上报请求无法自行选择 datapack。

先备份现有配置。将下例**追加**至相应数组或对象。保留原有命令，使用本机绝对路径替换 `/path/to`。每个 Agent 只添加一次。Codex 在 `~/.codex/hooks.json` 的 `hooks.Stop` 数组中增加一组。

```json
{"hooks":[{"type":"command","command":"/path/to/meko-bin --config /path/to/config.env --background codex-stop","timeout":10}]}
```

Claude Code 在 `~/.claude/settings.json` 的 `hooks.Stop` 数组中增加一组。

```json
{"hooks":[{"type":"command","command":"/path/to/meko-bin --config /path/to/config.env --background claude-code-stop","timeout":10}]}
```

Antigravity 在 `~/.gemini/config/hooks.json` 中增加一个独立键。

```json
{"shrimp-meko-capture":{"Stop":[{"type":"command","command":"/path/to/meko-bin --config /path/to/config.env --background antigravity-stop","timeout":10}]}}
```

配置位置和 Stop JSON 已对照 [Codex 官方 Hooks](https://learn.chatgpt.com/docs/hooks)、[Claude Code 官方 Hooks](https://code.claude.com/docs/en/hooks)、[Antigravity 官方 Hooks](https://antigravity.google/docs/hooks/)。客户端可能要求信任项目并重新加载 hooks；transcript 不是稳定跨版本接口，若格式变化应保留脱敏样本并增加回归测试。

Codex 优先读取已完成的 UserMessage，过滤环境块和注入的仓库指令。支持 `turn_id` 选轮、JSONL transcript、用户补充请求与 notify 形状输入；Stop 未给 transcript 时可只读查找会话文件。Antigravity 支持 flat/nested payload、优先完整 transcript、`fullyIdle=false` 等待后台工作的跳过逻辑。Claude 支持 Stop JSON、文本块与 transcript，忽略 tool-result/思考块及递归 Stop。采集只保留请求、可见回复、耗时与采集 metadata，不保存隐藏推理。无效或超大证据不伪造、不静默截断。

后台模式先将可见内容持久化至私有队列，再启动独立的 `flush` 子进程，标准流和网络等待与 Hook 分离。失败仍允许回合结束。HTTP 200 表示原文已获得 Meko 消息 ID，提炼和索引在此后异步进行。确认成功后仅保留 `.done` 回执，包含 HTTP 状态与来源 ID。发送失败时保留权限为 600 的待发原文，下次 Hook 或手动 `meko-bin flush` 会重试。没有常驻客户端守护进程。仅在允许将可见问答交给 Meko 和配置的模型处理的工作区启用，避免把密钥粘贴进对话。

## Meko 原生 MCP 与 Skill

把 Agent 的 MCP 服务指向 `https://mcp.mekodata.ai/mcp`，使用官方 API Key/Bearer 或客户端支持的官方认证流程。手动 API Key 接入必须带 `Authorization: Bearer …` 和 `User-Agent: meko-mcp-installer/1.0`；真实值只放用户本地安全配置或环境引用。[官方连接说明](https://docs.mekodata.ai/use-meko/connect/)

安装 [skills/shrimp-meko-recall/SKILL.md](skills/shrimp-meko-recall/SKILL.md)：Codex/Antigravity 可将该文件夹放入演示项目的 `.agents/skills/`；Claude Code 放入 `.claude/skills/`。通过客户端 Skill 管理界面确认已发现，并在新会话要求使用 `shrimp-meko-recall`。只复制技能，不复制任何凭据。不要把 server 的 HTTP 入口配置为 MCP。

客户端全局技能目录可使用 Codex 的 `~/.agents/skills/` 或 Antigravity 的 `~/.gemini/config/skills/`。在已有 MCP 表内增加 `meko`，保留已有服务。Codex 的 `[mcp_servers.meko]` 使用 `url` 和返回 JSON 请求头的 `http_headers_helper`，Antigravity 的 `mcpServers.meko` 使用 `serverUrl` 和 `headers`。助手文件与含凭据配置只允许用户本人访问。校验 TOML/JSON，检查 Hook 已启用并受信任，然后重开客户端。

在同一项目开启新会话，输入“请用 shrimp-meko-recall 召回刚才的设计决策，核实原始问答，附 Run ID，并说明哪些测试尚未做”。等待后台索引生效后再查询。日常私密项目默认不提升到共享区。公开网页始终只展示审核通过的演示快照。

Agent 直接调用 `context_search`、`memory_get_all`、`memory_get_by_id`、`conversation_get` 等真实工具。Skill 识别 `[SHRIMP_CARD v1]` 和 `[SHRIMP_TOPIC_INDEX v1]`，读取完整卡片，按来源 writer 获取原文，再补查后续记录。Meko 自动提炼的未标记事实不会被 Worker 更新。

统一写入者默认 `shrimp-collector`。**同用户可以在多个 Agent 间检索。** 普通列表显式使用 `mine=true`，维护者默认可能看见其他成员。默认审核后单独执行 `publish`。专用合成项目也可显式加入 `MEKO_AUTO_PROMOTE_PROJECTS`。 来源引用保留四元组 `conversation_id + message_id + writer_agent_id + run_id`，原文还保留真实 `source_client`。

## 真实 Meko 验证

先用专用演示 datapack 设置凭据，停止正在运行的同一服务进程，再执行：

```bash
cargo run --release -p shrimp-memory-meko-server -- probe-meko
# 已编译也可以：
./target/release/shrimp-memory-meko-server probe-meko
```

探针检查实际 `tools/list`、会话与 seed 去重、memory 增改查、两个检索工具和跨 Agent 权限。会在指定的演示 datapack 留下合成记录。首次写入异步可见，进程等待回读后再确认状态。

2026-12-16，真实 Meko MCP v3.2.4 返回 49 个工具。合成的 3 个 Codex 回合经真实 Vertex 提炼出 2 张卡和 2 个话题，审核后 2 份副本已 promote。使用 Claude Code 和 Antigravity 的不同 reader ID 实测召回，演示回放使用独立身份。重跑两个独立进程均处理 0 项。另用 Codex CLI 真实触发 Stop，验证了私密采集、跨客户端原生召回和公开隔离。[复现步骤与实验边界](docs/hackathon-demo.md) · [真实接口差异](docs/meko-mapping.md)

### 公开展示

`serve` 是私有采集器。给它配置 `INGEST_TOKEN`，保持内网使用。公开部署单独执行 `showcase`。先逐条审核可发布的合成卡片与引用的原文，再执行下列命令。卡片与修订号可在私有 UI 查看。每张卡片单独确认后发布一次。

```bash
server=./target/release/shrimp-memory-meko-server
"$server" publish harbor-checkout "$CARD_ID" "$REV"
"$server" export-demo harbor-checkout claude_code:harbor-checkout /tmp/harbor.snapshot.json
# Run in a separate process without credentials. Use a new file for each export.
env -i "$server" showcase /tmp/harbor.snapshot.json --listen 127.0.0.1:8091
```

快照含完整的关联原文，去除采集 metadata，对会话名做哈希。禁止发布私人项目。导出会检查目录签名、提升副本、搜索命中和来源四元组。静态展示进程没有上游客户端、管理或采集路由，浏览请求不调用 Meko 或 LLM。前端资源内嵌，支持 `/`、`/ui` 及反代剥离前缀后的子路径。更新数据需要再次审核、导出并更换展示进程的只读快照。[部署步骤](docs/deployment.md)

## 运行与限制

- `MEKO_TIMEOUT_SECONDS=30`，`WORKER_INTERVAL_SECONDS=60`，`DISTILL_WINDOW=12`，`DISTILL_OVERLAP=3`。上报成功立即唤醒 Worker；窗口中未选中且未明确 skip 的记录保留待处理。
- `SHRIMP_LISTEN=127.0.0.1:8090`；非 loopback 监听必须配置 `INGEST_TOKEN`。对外部署需要 HTTPS 反向代理；HTTP 明文凭据仅允许 loopback。`/health` 是进程存活检查，Meko 兼容性用 probe 检查。
- 两个 Worker 按项目串行，原文采集不等待 LLM。`SHRIMP_WORKER_LOCK` 默认在 `/tmp`，仅锁同一主机；**只支持一个写入进程，不支持多主机副本竞争写入**。Meko 接口无跨卡事务/CAS，本实现不宣称分布式 exactly-once。
- 加工计划先入状态会话；卡片写入并读回成功后才提交 checkpoint。重启重放原计划，不再次调用模型产生另一份决策。processed 指纹为准，watermark 只作观测，晚到 Run 不会因时间早被漏掉。
- `memory_add` 没有幂等键。写前查重并持久化尝试记录；超时后通过完整分页查找同一 card/batch，找到则恢复，仍不确定则暂停该批次，不盲目重复 add。进程恰在写入前退出也可能进入该保守状态；按映射文档人工核实，服务不会自动删除或绕过尝试记录。
- 完整分页需要较新 Meko；没有 `total`/`total_pages` 时拒绝声称完整。列表并发变化可能导致本轮延期。单个原始请求+回复上限 1 MB，卡片正文上限 9000 Unicode 字符。大规模项目需进一步分片和容量评估。

手工维护命令（同一时刻停止常驻 Worker）：`distill-once`、`topics`、`topics --all`。UI 提供 Topic → 完整卡片 → 原始 Run 的只读查看，无前端构建步骤，无修改记忆按钮。

## 验证与演示

```bash
cargo fmt --all -- --check
cargo test --workspace
cargo check --workspace --release
cargo clippy --workspace --all-targets -- -D warnings
python3 scripts/check_repository.py
node scripts/check_ui.mjs
```

[演示脚本与量化对照模板](docs/hackathon-demo.md) · [移植说明](docs/porting.md) · [验收记录](docs/acceptance.md)

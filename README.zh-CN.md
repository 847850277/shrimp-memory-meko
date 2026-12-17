[English](README.md) | 简体中文

# Shrimp Memory for Meko

**ContextCon · 赛道 1 · One Memory, Every Coding Agent**

Shrimp 将 Codex、Claude Code 和 Antigravity 中的编程对话逐轮存入 Meko，再提炼成知识卡片。每张卡片都能追溯到原始请求和回复。在新会话中，另一个编程智能体可以通过 Meko 原生 MCP 工具和 `shrimp-meko-recall` 技能核实团队的决策及其依据，并了解哪些测试还没做。

[打开只读演示](https://myapi.zhengpengde.vip/meko/) · [复现交接流程](docs/hackathon-demo.md) · [接入 Stop 钩子](#接入-stop-钩子) · [查看 Meko 接口映射](docs/meko-mapping.md)

## 体验跨智能体交接

Harbor Checkout 团队希望价格缓存保留 **90 秒**，SDK 却把 `90` 当成了 **90 毫秒**。

1. 打开 **Checkout price cache**，选择 **Run 2**，展开 **Source IDs**。原始回复记录了适配器在哪一步把秒换算为毫秒，以及本地做过哪些检查。
2. 切换到 **Payment webhook deduplication**。团队已经确定了去重键，集成测试仍待完成。

公开演示使用经过审核的快照，访客无需凭据。生成快照时，采集器将合成的 Codex 事件写入真实的 Meko 会话，由 Vertex 模型提炼成卡片，再用独立的 Claude Code 读取者 ID 通过原生 MCP 查询。[演示指南](docs/hackathon-demo.md)介绍了如何搭建实时环境，并通过交接实验核对六个字段。

无需账号即可在本地运行 `cargo test --workspace` 和 `node scripts/check_ui.mjs`。要实时采集，请将 [`meko-bin`](#接入-stop-钩子) 接到私有采集器，再在另一个会话中[召回决策](#通过-meko-原生-mcp-召回记忆)。[部署指南](docs/deployment.md)介绍了如何隔离私有流量与公开演示。

## 工作原理

Rust 工作区通过 `members = ["bin", "server"]` 定义了两个包。Meko 将原始对话回合（Run）、处理计划和检查点存入会话，将完整卡片和话题索引存为记忆。本地只保留待发送的回合、发送回执和锁文件。Shrimp 不使用本地数据库，也不自行提供 MCP 服务。

```mermaid
flowchart TB
  A["Codex / Claude Code / Antigravity · Stop"] --> B["meko-bin + 本地发送队列"]
  B -->|HTTPS + 私有 Bearer 令牌| C["POST /api/v1/prompt-runs"]
  C --> D["storage/meko · Streamable HTTP 客户端"]
  D --> M["Meko 原生 MCP"]
  U["智能体 + shrimp-meko-recall"] -->|直接查询| M
  M --> R["会话 · 原始回合与处理日志"]
  M --> K["记忆 · 完整卡片与话题索引"]
  R --> W["提炼任务 · 选择来源并修订卡片"]
  W --> D
  K --> T["话题任务 · 归类与整合"]
  T --> D
  K -->|审核后导出| V["只读展示 · /meko/ui"]
```

提炼任务先选出作为依据的原始回合，再决定是新建卡片（`create`）、补充证据（`merge`）、替换完整正文（`update_memory`），还是跳过所选内容（`skip`）。话题任务负责给卡片归类并整合索引。可选的 `showcase` 进程只读取手动导出的快照。

## 启动采集器

准备好仓库指定的 Rust 1.97.0、Meko 用户 API 密钥和一个可写的 datapack。提炼卡片还需要兼容 OpenAI 接口的模型。二进制文件和凭据就绪后，预计 30 秒即可启动。首次编译需要额外时间。

在 Bash 中编译工作区，按提示输入凭据。请勿将凭据保存到仓库。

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

打开 `http://127.0.0.1:8090/ui`。设置 `LLM_BACKEND=disabled` 后，采集器会保存原文，让新回合保持待处理状态，不生成占位卡片。要处理这些回合，请先停止服务，在同一终端中配置模型，然后重启服务。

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

将 `LLM_URL` 设为兼容 OpenAI 接口的完整 `/chat/completions` 地址。进程内所有模型请求（包括重试）共用 `LLM_RPM`（默认 30）和 `LLM_CONCURRENCY`（默认 2）两项限制。

| `LLM_BACKEND` | 请求方式 |
| --- | --- |
| `openai` | 配置密钥后使用 Bearer 认证。 |
| `vertex` | 通过 `x-goog-api-key` 调用 Vertex 的 OpenAI 兼容接口。不支持 Gemini `generateContent` 或自动刷新 OAuth 令牌。 |
| `aiping` | 使用 Bearer 认证并发送 `enable_thinking=false`。 |

## 接入 Stop 钩子

仅在允许将可见请求和回复发送给 Meko 及所配置模型的工作区启用采集。请勿在对话中粘贴密钥。

### 安装并配置 meko-bin

运行 `scripts/install-meko-bin.sh` 编译二进制文件，并以原子方式安装到 `~/.local/bin/meko-bin`。可通过 `MEKO_BIN_DIR` 指定其他目录。如果已有版本与新版本不同，脚本会先备份再替换。其他钩子和 MCP 配置保持不变。

先按[部署指南](docs/deployment.md)搭建私有采集器。在仓库外创建 `~/.config/shrimp-memory-meko/config.env`，文件权限设为 `600`，父目录权限设为 `700`。每行写一个 `KEY=value`，不加引号。请将占位符连同尖括号一起替换，路径使用绝对路径。录屏时请勿打开此文件。

```text
SHRIMP_SERVER_URL=<HTTPS collector base including the mount prefix>
INGEST_TOKEN=<private collector bearer value>
SHRIMP_PROJECT=auto
SHRIMP_SPOOL=<absolute private outbox directory>
MEKO_DATAPACK_ID=<private datapack ID for recall>
```

- **上报地址。** 客户端在基础地址后拼接 `/api/v1/prompt-runs`。显式指定 `--config` 后，地址、令牌、项目和发送队列均以该文件为准，不受其他钩子所设环境变量的影响。客户端无需 Meko API 密钥。
- **项目。** 设置 `SHRIMP_PROJECT=auto` 后，客户端取最近的 Git 根目录名，加上该目录规范路径的哈希摘要，生成项目名。没有 Git 仓库时使用当前工作目录。同一工作树内的智能体共用项目名。跨设备使用时，可在各设备上指定相同的固定名称。
- **Datapack。** 运行 `meko-bin context` 核对项目名和召回用的 datapack ID，确保两者与服务端映射一致。只有服务端能决定将上报的回合写入哪个 datapack。
- **隔离演示。** 在独立环境中使用 `--no-config` 和专用的 `SHRIMP_SPOOL`。不同采集器之间不要共用队列。后台发送需要私有配置文件。

### 为每个客户端添加一次钩子

先备份配置，再将对应条目**追加**到现有配置中，保留原有命令。请将 `/path/to` 替换为本机相应的绝对路径。

**[Codex](https://learn.chatgpt.com/docs/hooks)** — 在 `~/.codex/hooks.json` 的 `hooks.Stop` 数组中追加以下一组命令。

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

**[Claude Code](https://code.claude.com/docs/en/hooks)** — 在 `~/.claude/settings.json` 的 `hooks.Stop` 数组中追加以下一组命令。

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

**[Antigravity](https://antigravity.google/docs/hooks/)** — 在 `~/.gemini/config/hooks.json` 的现有对象中添加 `shrimp-meko-capture` 键。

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

上方链接指向各客户端的官方钩子文档，可用于核对配置文件和 Stop 事件格式。客户端可能要求你信任项目并重新加载钩子。会话记录格式可能随版本变化。若有变动，请保留脱敏样本并添加回归测试。

### 采集内容

| 客户端 | Stop 事件处理方式 |
| --- | --- |
| Codex | 优先读取已完成的 `UserMessage`，过滤环境信息块和注入的仓库指令。支持按 `turn_id` 选取回合、读取 JSONL 会话记录、保留用户的补充请求，也能处理 notify 格式的输入。若 Stop 未提供会话记录路径，客户端可查找会话文件并以只读方式读取。 |
| Claude Code | 读取 Stop JSON、文本块和会话记录，忽略工具返回结果、思考块和递归触发的 Stop 事件。 |
| Antigravity | 支持扁平和嵌套两种输入格式，优先读取完整会话记录。后台任务尚未结束时跳过 `fullyIdle=false` 的事件，出错或取消时除外。 |

采集内容包括请求、可见回复、耗时和采集元数据。客户端不保存隐藏推理，遇到无效或超大的证据会拒绝采集，不会编造内容或静默截断。

### 发送与重试

使用 `--background` 时，钩子先将本轮对话写入私有队列，再启动独立的 `flush` 子进程，并断开子进程的标准输入、输出和错误流。钩子无需等待网络响应，发送失败也不影响回合结束。客户端无需常驻进程。

- **发送成功。** HTTP 200 表示 Meko 已为原始回合分配消息 ID。提炼和索引随后异步进行。客户端核对确认信息后删除队列中的原文，只保留记录 HTTP 状态与来源 ID 的 `.done` 回执。
- **发送失败。** 待发送的原文保存在权限为 `600` 的文件中。下次触发钩子时会重试，也可以手动运行 `meko-bin flush`。

## 通过 Meko 原生 MCP 召回记忆

### 连接智能体

将智能体的 MCP 客户端指向 `https://mcp.mekodata.ai/mcp`，使用客户端支持的 [Meko 官方认证流程](https://docs.mekodata.ai/use-meko/connect/)。手动配置 API 密钥时，请发送 `Authorization: Bearer <API key>` 和 `User-Agent: meko-mcp-installer/1.0`。凭据应保存在受保护的本地配置中，或通过环境变量引用。请勿将采集器的 HTTP 接口注册为 MCP 服务。

将 `shrimp-meko-recall` 文件夹（含 [SKILL.md](skills/shrimp-meko-recall/SKILL.md)）复制到客户端的技能目录下。凭据单独保管。

| 客户端 | 项目级技能目录 | 全局技能目录 |
| --- | --- | --- |
| Codex | `.agents/skills/` | `~/.agents/skills/` |
| Claude Code | `.claude/skills/` | — |
| Antigravity | `.agents/skills/` | `~/.gemini/config/skills/` |

在现有 MCP 服务列表中新增 `meko`，保留其他服务。生成请求头的辅助程序和含凭据的配置文件应仅限当前用户访问。

- **Codex** 在 `[mcp_servers.meko]` 下设置 `url` 和 `http_headers_helper`，后者以 JSON 格式返回请求头。
- **Antigravity** 在 `mcpServers.meko` 下设置 `serverUrl` 和 `headers`。

校验 TOML 或 JSON，检查钩子是否已启用并受信任，然后重启客户端。在技能管理界面确认客户端已识别该技能。

### 对照原始回合核实决策

等待索引生效后，在同一项目中开启新会话，请智能体核实决策。

> 请用 shrimp-meko-recall 召回上一次的设计决策，核对原始请求和回复，附上 Run ID，并说明哪些测试还没做。

技能通过 `context_search`、`memory_search`、`memory_get_all` 和 `memory_get_by_id` 查找并读取完整的 `[SHRIMP_CARD v1]` 卡片。它借助 `[SHRIMP_TOPIC_INDEX v1]` 浏览话题，以原写入者的 ID 调用 `conversation_get` 读取原文，再检查后续回合中是否有更正。后台任务不会修改 Meko 自动提炼的无标记事实。

每条来源引用都记录 `conversation_id + message_id + writer_agent_id + run_id`。默认写入者为 `shrimp-collector`。原始回合还保留实际的 `source_client`。

**使用同一 Meko 账号的智能体无需发布就能跨客户端检索工作卡片。** 列出工作卡片时显式设置 `mine=true`，因为维护者默认可能看到其他成员的记录。默认由审核者单独执行 `publish`。仅将明确指定的合成项目加入 `MEKO_AUTO_PROMOTE_PROJECTS`。在 Meko 中提升副本不会更新公开快照。

## 验证真实的 Meko 连接

配置专用演示 datapack 的凭据，停止正在运行的采集器。**探针会在该 datapack 中留下合成记录。**

```bash
cargo run --release -p shrimp-memory-meko-server -- probe-meko
```

若已编译好二进制文件，可直接运行 `./target/release/shrimp-memory-meko-server probe-meko`。

探针检查 `tools/list`、基于会话标识和消息 seed 的去重机制、记忆读写、两个检索工具和跨智能体权限。它会创建一条记忆，更新后再读回核对。探针会等到新会话可读，但搜索索引可能还需要一段时间才能更新。

### 实测记录

2026-12-16，Meko MCP v3.2.4 返回了 **49 个工具**。Vertex 模型将 **3 个合成的 Codex 回合**提炼为 **2 张卡片**，归入 **2 个话题**。审核者将 **2 份副本**提升到共享区。用新进程重新运行两个后台任务，分别得到 `processed=0` 和 `classified=0`。

交接演示回放分别使用 Claude Code 和 Antigravity 的独立读取者 ID，通过原生 MCP 验证召回结果。另用真实的 Codex CLI 触发 Stop，验证了私有采集、跨客户端召回和公开演示的隔离。详见[实验步骤与适用范围](docs/hackathon-demo.md)和 [Meko 接口实测记录](docs/meko-mapping.md)。

## 发布只读演示

将 `serve` 部署在私有网络中并设置 `INGEST_TOKEN`。公开展示使用独立的 `showcase` 进程。**只允许发布合成项目。** 导出时会移除采集元数据并对会话 ID 做哈希处理，快照仍包含所有关联回合的完整原文。

1. 在私有界面中逐一审核卡片及其引用的原始请求和回复，记下卡片 ID 和修订号。运行维护命令前先停止私有后台任务。
2. 为每张审核通过的卡片设置 `CARD_ID` 和 `REV`，每个获批版本执行一次 `publish`。该命令将独立副本提升到 Meko 共享区，工作卡片仍可编辑。

```bash
server=./target/release/shrimp-memory-meko-server
"$server" publish harbor-checkout "$CARD_ID" "$REV"
```

所有获批卡片发布完毕后，将快照导出到新文件。导出时会核对话题索引签名、已提升的副本、搜索命中结果和来源引用中的四个标识符。

```bash
"$server" export-demo harbor-checkout claude_code:harbor-checkout /tmp/harbor.snapshot.json
```

审核导出文件后，在不带凭据的独立进程中启动展示服务。

```bash
env -i "$server" showcase /tmp/harbor.snapshot.json --listen 127.0.0.1:8091
```

界面资源已内嵌。展示服务支持 `/`、`/ui` 和由反向代理剥离挂载前缀的子路径。服务没有采集或管理路由，访客浏览时不会调用 Meko 或模型。要刷新站点，请重新审核并导出快照，再使用新的只读文件重启展示进程。详见[部署步骤](docs/deployment.md)。

## 运行与限制

| 设置 | 默认值 | 用途 |
| --- | --- | --- |
| `SHRIMP_LISTEN` | `127.0.0.1:8090` | 私有采集器监听地址 |
| `MEKO_TIMEOUT_SECONDS` | `30` | Meko 请求超时时间（秒） |
| `WORKER_INTERVAL_SECONDS` | `60` | 全量扫描间隔（秒） |
| `DISTILL_WINDOW` | `12` | 每个窗口最多容纳的回合数 |
| `DISTILL_OVERLAP` | `3` | 相邻窗口重叠的回合数 |
| `SHRIMP_WORKER_LOCK` | `/tmp/shrimp-memory-meko-worker.lock` | 单机写入锁 |

- **网络访问。** 监听非回环地址时必须设置 `INGEST_TOKEN`。对外提供访问时请使用 HTTPS 反向代理。仅允许在回环地址上通过明文 HTTP 发送凭据。`/health` 用于检查进程是否存活，Meko 兼容性请用 `probe-meko` 检查。
- **任务调度。** 上报成功后立即唤醒后台任务，采集过程无需等待模型返回。同一项目的两个后台任务串行运行。窗口内既未选中、也未被明确跳过的回合仍保留为待处理状态。
- **单进程写入。** 只运行一个写入进程。锁无法协调跨主机的多个副本。Meko 不提供跨卡片事务或比较并交换（CAS）操作，因此无法保证分布式环境下每条记录恰好处理一次。
- **中断恢复。** 后台任务先将处理计划写入状态会话，写完所有卡片并成功读回后才提交检查点。重启时重放已保存的计划，无需让模型重新决策。系统根据已处理回合的指纹判断哪些回合仍待处理。时间水位仅用于观测，因此晚到的回合仍能进入处理流程。
- **写入结果不确定。** `memory_add` 没有幂等键。后台任务写入前先查重并记录本次尝试。超时后遍历全部分页，查找同一卡片和批次。找到匹配记录后继续处理，仍无法确认则暂停该批次。即使进程恰好在发出写入请求前退出，也可能触发暂停。请按[人工恢复步骤](docs/meko-mapping.md)核实。服务不会丢弃尝试记录或盲目重复添加。
- **分页与容量。** 完整扫描需要较新版本的 Meko 返回 `total` 和 `total_pages`。缺少任一字段都无法确认列表完整，并发变更可能导致本轮扫描延期。每个回合的请求和回复合计不超过 1 MB（1,000,000 字节），卡片正文最多 9,000 个 Unicode 字符。大型项目还需要进一步分片并评估容量。

手动执行 `distill-once`、`topics` 或 `topics --all` 维护命令前，先停止常驻后台任务。只读界面支持从话题进入完整卡片，再查看原始回合。无需构建前端，界面也不提供修改记忆的操作。

## 本地检查

[验收工作流](.github/workflows/ci.yml)会执行以下检查，无需真实的 Meko 凭据。

```bash
cargo fmt --all -- --check
cargo test --workspace --locked
cargo check --workspace --release --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
python3 scripts/check_repository.py
node scripts/check_ui.mjs
```

CI 还会在临时目录安装发布版钩子并检查命令行工具。可在 Bash 中运行以下命令复现此步骤，不影响已安装的钩子。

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

[演示与量化对照](docs/hackathon-demo.md) · [移植说明](docs/porting.md) · [验收记录](docs/acceptance.md)

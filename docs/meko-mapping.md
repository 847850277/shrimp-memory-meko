# Meko 接口核对与数据映射

2026-12-16 在专用合成数据环境实测。Meko MCP v3.2.4 协商协议 `2025-03-26`，通过 SSE 返回 49 项工具。仓库保存[全部 49 个 inputSchema](meko-tools-v3.2.4.json)，只保留服务器名、版本、工具名和原始输入 Schema。测试直接读取这份清单。探针在写入前核对 11 个实际使用的工具及参数。

## 官方依据

- [MCP Server 工具参考](https://docs.mekodata.ai/reference/mcp-server/)：真实名称、输入、权限、分页、配额与退役参数。
- [Memory 概念](https://docs.mekodata.ai/concepts/memory/)：直接 add 原样保存且不去重，conversation 自动提炼异步执行。
- [连接与认证](https://docs.mekodata.ai/use-meko/connect/)：固定云端 URL、Bearer API Key 与 User-Agent。
- [官方 meko-skills](https://github.com/yugabyte/meko-skills)：交叉核对 [工具签名](https://github.com/yugabyte/meko-skills/blob/main/skills/meko-mcp-tools/references/tools-overview.md)、[调用示例](https://github.com/yugabyte/meko-skills/blob/main/skills/meko-mcp-tools/references/tools-cookbook.md)、[seed](https://github.com/yugabyte/meko-skills/blob/main/skills/meko-mcp-tools/references/tools-conversation-dedup.md)、[agent 归属](https://github.com/yugabyte/meko-skills/blob/main/skills/meko-mcp-tools/references/tools-agent-id-conventions.md)。
- [MCP Streamable HTTP 规范](https://modelcontextprotocol.io/specification/2025-03-26/basic/transports)：initialize、notifications/initialized、JSON/SSE 与会话 header。

## 已核对的调用表

表中列出**本项目实际发送的参数**；可选参数未使用则不发送。不添加 `scope`，不把 memory 枚举错误写成 `memory_list`。

| 工具 | 参数 | 约束与用途 |
|---|---|---|
| `conversation_create` | `agent_id, session_id, datapack_id, title, metadata` | session_id 重连已有容器；项目/客户端/会话/写入者生成稳定 session ID |
| `conversation_add_message` | `conversation_id, input, output, agent_id, metadata, seed, datapack_id` | seed=run_id；状态日志使用项目+writer+事件的稳定 seed；不传隐藏推理 |
| `conversation_get` | `conversation_id, agent_id, include_messages, limit, offset, datapack_id` | 必须使用原会话 writer；原文和状态均完整分页 |
| `conversation_list` | `datapack_id, agent_id, conversation_id, limit, offset` | agent_id 是追踪归属而非读取过滤；按 writer 和标题发现，逐条核对原文中的 project |
| `memory_add` | `text, conversation_id, agent_id, metadata, datapack_id` | 不支持 seed；应用负责保守查重，禁止通用重试器直接重试 |
| `memory_update` | `memory_id, text, conversation_id, agent_id, datapack_id` | 替换完整正文，必须是 writer；不假设能够单独更新 metadata |
| `memory_get_all` | `conversation_id, agent_id, datapack_id, page, page_size, mine 或 promoted` | page 从 1 开始，page_size=100；遍历 total_pages 并核对 total，重复稳定扫描 |
| `memory_get_by_id` | `memory_id, conversation_id, agent_id, datapack_id` | 精确读回写入正文；Meko ID 不等同程序 card_id |
| `context_search` | `query, conversation_id, agent_id, datapack_id, limit` | 探针与 Skill 开放式召回；检查分源状态 |
| `memory_search` | `query, conversation_id, agent_id, limit, datapack_id` | context 搜索失败或遗漏时针对性确认；不是无结果就断言不存在 |
| `memory_promote` | `conversation_id, memory_ids, agent_id, datapack_id` | 由维护者显式执行或仅允许指定合成项目自动发布。提升后工作区内的待发布副本会被移走，原工作卡继续保留 |

认证使用 `Authorization: Bearer <runtime value>`；Key 不放 URL。保留官方要求的 `User-Agent: meko-mcp-installer/1.0` 产品标识，附加本项目版本。`Accept` 同时包含 JSON 和 SSE。初始化协商协议版本，回传 `Mcp-Session-Id` 与协商后的 `MCP-Protocol-Version`。session 404 可重新 initialize；网络/5xx/429 有限退避，鉴权/参数/配额错误不当作空列表。JSON-RPC error、MCP isError、业务 error/detail 分层识别，错误日志不输出上游正文和凭据。

## 数据结构

| 本项目对象 | Meko 中的实体 | 稳定身份 |
|---|---|---|
| 项目 | 指定 datapack 内的 namespace/project metadata | 默认 datapack 加 `MEKO_PROJECT_DATAPACKS` 映射；多个项目可同 datapack，仍严格校验 project |
| Agent 会话 | conversation | hash(project, source_client, session_id, writer_agent_id) |
| 原始 Run | 一条 conversation turn | seed=run_id；input 为 `[SHRIMP_RUN v1]` 加完整 Run JSON；output 为原始可见回复 |
| 完整知识卡 | memory | 固定前缀 + 单个结构化 JSON 正文，card_id 稳定，Meko memory_id 由返回获得 |
| 加工计划、checkpoint、add 尝试 | `shrimp-worker-state:<project>` conversation | `[SHRIMP_STATE v1]` 事件；仅 commit 事件推进 processed |
| 话题目录 | 专用 memory | `[SHRIMP_TOPIC_INDEX v1]`，包含 project/writer/card_id/topics/signature |

知识卡文本示例（这里的值均为合成示意）：

```text
[SHRIMP_CARD v1]
{"card_id":"stable-card-id","project":"demo","topic_key":"memory-platform","topic_title":"记忆平台","rev":1,"extract_batch_id":"stable-batch-id","updated_at":"2026-01-01T00:00:00Z","writer_agent_id":"shrimp-collector","sources":[{"conversation_id":"actual-conversation-id","message_id":"actual-message-id","writer_agent_id":"shrimp-collector","run_id":"stable-run-id"}],"title":"具体机制","body":"完整可独立使用的正文","applied_batches":["stable-batch-id"]}
```

头部字段与正文是**同一份 text 中的 JSON 字段**，所以 memory_update 能原子替换单张卡的全部内容。模型只决定内容与已有目标，程序绑定真实来源并生成身份、版本与批次。Topic 归类更新 topic 字段，不增加内容 rev、不改正文与证据。自动事实未带严格前缀，Worker 不会把它们作为候选卡或更新目标；不同 writer 的卡也不修改。

## 顺序、恢复与一致性

1. 从所有项目会话完整取原文；按 captured_at 与 run_id 排序。未处理集合由 run_id→内容指纹决定，不依赖仅时间水位。滑窗重叠，未选中/未显式 skip 的来源保留。
2. Stage 1 选真实 run IDs，Stage 2 在同项目已标记完整卡中 create/merge/update_memory/skip。服务器验证来源集合、目标和完整正文预算；无效输出不写 checkpoint。
3. 持久化确定性 BatchPlan（包括完整待写卡片和 processed），然后顺序写卡。merge 仅累积来源，update_memory 替换完整正文，create 生成稳定新 card_id。
4. 非幂等 add 先完整扫描 card_id，再写持久化 AddAttempt。一次 add 后必须读回或查重确认。超时、连接中断、返回形状未知、进程重启等不确定结果只重读，不盲目第二次 add。匹配严格前缀/项目/writer/card_id；正文中的 extract_batch_id 与保存计划共同核对批次。
5. 全部卡片写成功才追加 Commit，记录 processed 和观测水位。任何中间失败保留计划，重启从 Meko 恢复并重放同一内容；checkpoint seed 确定性，重复提交也幂等。
6. Topic Worker 与 Distiller 共用项目锁；原文 HTTP 采集独立进行。目录变化也持久化卡片更新计划，成功后写汇总卡；中断时下轮补齐。只支持单进程写入，跨主机必须由部署者保证单实例。

**不能凭公开接口证明分布式 exactly-once。** Meko 未提供 memory_add 幂等键/唯一约束/CAS，且分页及索引可能最终一致。因此“第一次 add 实际未发生”和“已经发生但暂时不可见”无法可靠区分。实现选择暂停不确定批次，保护不重复建卡。包括在 AddAttempt 写完、add 发出前崩溃的保守暂停情况。

恢复该暂停：先确保只有一个 Worker；通过原生 MCP/管理界面完整查找 card_id、extract_batch_id 与写入者，并等待可见性恢复。找到匹配记录后直接重启即可恢复。若人工确认从未写入，可从状态 Plan 取回**完整的程序生成 text**，在官方 Meko 工具中明确授权后补写一条，Worker 随后读回并提交。不要删除全部 checkpoint、重新生成 card_id 或盲目重复 add。本仓不提供绕过保护的自动重置开关。

## 云端实测与 Mock 合约

- 创建专用 datapack 时 REST `POST /api/v1/datapacks` 使用 `name` 和 `description`，不填尚未注册的 REST agent。后续读写都显式指定该专用 ID。MCP 的 `agent_id` 与 REST 建包归属分开。
- `conversation_create`、`conversation_add_message` 和 `memory_add` 的 `metadata` 参数都接受序列化 JSON **字符串**。创建返回 `id`。同 session 重连得到相同 32 位十六进制 ID。同 seed 两次返回相同 `message_id`，读回只有一条。
- `conversation_list` 返回 `conversations` 与 `has_more`，条目含 `id, agent_id, title`，没有项目 metadata。`conversation_get` 的会话 metadata 可能是展示字符串。程序识别采集器的 `project / source_client` 标题与 writer，验证每个 `[SHRIMP_RUN v1]` 的 project、原文与 output。不解析 Python 表达式。
- `conversation_add_message` 返回 `status=accepted` 后，新消息可能暂时不可见。Worker 等待 journal 的同 ID、同内容事件可读，再进行下一步。源会话的 `messages` 含 `message_id, input, output`。错误 writer 实测返回 `agent_id_mismatch`。
- `memory_add` 返回 `results[].id`，`memory_get_by_id` 和 `memory_search` 使用 `memory`。普通列表使用 `memories[].data`，共享列表使用 `promoted_memories`，两者都有 `total, total_pages`。普通卡片处理使用 `mine=true`，避免管理员默认范围包含其他成员。UI 不转发 Meko 返回的作者或账号字段。
- `context_search` 返回 `results.memory`、`results.knowledge_base`、`results.conversation`。本次未强制要求可选的 `source_status`。连通性探针只确认工具调用，`recall` 还要求两个检索工具都实际命中目标、分页可见、精确读取一致、每条原始证据可核对。导出另要求 reader 读到对应提升副本。
- 本次云端样本小于一页。超过 100 项的分页、连接中断、丢失 add 回包、checkpoint 失败和错误模型输出由 Mock 做故障注入。真实服务曾间歇返回 HTTP 403，客户端显式报错，不把拒绝访问当作空列表。

## 发布与一致性

`publish PROJECT CARD_ID REV` 在单写锁内读取当前工作卡，拒绝未知 ID、其他项目、未归类或版本不符的卡。审核后复制完整 `[SHRIMP_CARD v1]`，增加由内容派生的 `publication_id`。副本使用独立 add 尝试记录，不进入 Distiller 的候选集合。`memory_promote` 是单向操作，只传这份副本的 Meko ID。重复发布先检查共享列表，回包不确定时按内容回查。工作卡以后可继续修订，旧共享版本代表历史。默认需显式审核并发布新版本。

`MEKO_AUTO_PROMOTE_PROJECTS` 只匹配完整项目名，默认为空数组。仅对受控的合成项目开启。Topic Worker 成功后对比共享区已有内容，按同一逻辑提升独立副本。Meko 内的提升不会更新公网快照。日常工作卡可在同一私有账号下跨 Agent 召回，无需提升。

`export-demo` 要求 Topic Index 的签名覆盖当前所有卡片，每张都有匹配的提升副本，且读取者能从两个搜索入口发现它。按卡片引用收集对应的原始回合。独立的 `showcase` 只读这份快照。网页显示导出时间，数据不会随访客请求刷新。

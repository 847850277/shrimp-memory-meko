# Meko 接口核对与数据映射

核对日期：2026-12-11。以下是公开官方文档核实与本地 Mock 验证记录，**不是已在真实租户执行的报告**。运行 `probe-meko` 才能验证用户部署。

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
| `conversation_list` | `datapack_id, agent_id, limit, offset` | agent_id 是追踪归属而非读取过滤；按 metadata 发现本项目会话 |
| `memory_add` | `text, conversation_id, agent_id, metadata, datapack_id` | 不支持 seed；应用负责保守查重，禁止通用重试器直接重试 |
| `memory_update` | `memory_id, text, conversation_id, agent_id, datapack_id` | 替换完整正文，必须是 writer；不假设能够单独更新 metadata |
| `memory_get_all` | `conversation_id, agent_id, datapack_id, page, page_size` | page 从 1 开始，page_size=100；遍历 total_pages 并核对 total，重复稳定扫描 |
| `memory_get_by_id` | `memory_id, conversation_id, agent_id, datapack_id` | 精确读回写入正文；Meko ID 不等同程序 card_id |
| `context_search` | `query, conversation_id, agent_id, datapack_id, limit` | 探针与 Skill 开放式召回；检查分源状态 |
| `memory_search`（Skill） | `query, conversation_id, agent_id, limit, datapack_id` | context 搜索失败或遗漏时针对性确认；不是无结果就断言不存在 |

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

## 返回形状与待实测项

官方文档提供输入和部分返回示例，并未完整承诺所有部署的输出 JSON schema。客户端支持 MCP `structuredContent` 或单个 JSON text content；支持顶层对象及 `data` 包装。以下是**显式兼容假设**，不伪称已在云端确认：

- create 返回 `id` / `conversation_id`；add_message 返回 `message_id` / `trace_id` / `id`。
- conversation_list 返回 `conversations` / `results` 数组或直接数组；条目含 project metadata 和 writer。conversation_get 的 `messages` 可能位于 conversation 包装下；消息 input/output 应原样字符串返回。
- memory_get_all 返回 `results` / `memories` 与 `total, total_pages`；条目使用 `id`/`memory_id` 和 `memory`/`text`。memory_add 的结果列表、单条 lookup 包装均在探针中验证。未知形状报错，不能假装空数据。
- 用户身份/权限、分页稳定性、session_id/seed 去重、read-after-write 延迟、context_search 分源状态，以及跨 agent_id 可读性，都必须使用目标部署确认。
- 官方技能说明 tracing conversation_id 应为 32-hex；本项目独立读追踪 ID 使用该格式，来源 ID 使用真实返回。实际 conversation 返回 ID 的格式与各方法接受范围需探针确认。
- 新旧部署可能不支持分页；此实现要求较新接口，拒绝静默退回“仅最新 20 条”。

真实验证清单：

- [ ] `probe-meko` tools/list 参数检查通过（无需 LLM）。
- [ ] Bearer/User-Agent、session headers、JSON/SSE 与会话重连通过。
- [ ] 同 session 两次 create 返回相同 ID；同 seed 两次 add 只留一条，原文读取和列表 metadata 正常。
- [ ] add/update/get_by_id/get_all 保留完整结构化正文，包含分页与 readback。
- [ ] 其他 reader 可读 memory；非 owner 读取 conversation 得到 agent_id_mismatch，保存的 writer 可读。
- [ ] context_search 成功并检查各源状态；等待异步索引后再验证搜索命中。
- [ ] 启用真实 LLM 后，用三个客户端脱敏回合验证 cards/来源/目录，重启无重复。

本地 Mock 已测试上述可模拟行为，以及丢失 add 回包、checkpoint 失败、未知来源、分页、项目隔离和异步唤醒。Mock 不是官方服务实现，不能取代以上待实测项。

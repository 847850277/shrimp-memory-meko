# 移植与仓库边界

只读参考 `shrimp-memory-rs` 提交 `7a2333129dccb45a0b7fb3fa1ec90fe81f1c6ae0`，保留 `bin` / `server` 两包工作区。没有复制原仓 Git 历史、运行配置、数据库、日志或私有样本。

| 原仓职责 | 本项目落点与变化 |
|---|---|
| Stop handlers、transcript、turn_timing | `bin/src/capture.rs`：移植 Codex 选轮、Antigravity flat/nested 与 idle 语义，新增 Claude Code 文本块处理；明确只保存可见请求/回复 |
| state、pair hash、确定性 Run ID | `bin/src/lib.rs`、`delivery.rs`：稳定身份与仅成功后确认；加强原子文件队列、并发先落盘与失败重试 |
| 自建 MCP 上报 | 替换为 HTTP POST；bin 没有 Meko 客户端或 Key 配置 |
| LLM request client/gate | `server/src/service/llm.rs`：保留三后端认证与 AI Ping thinking 开关、进程共享 RPM/并发及退避；省去原始正文日志 |
| extraction/select_for_match + dedup | `service/mod.rs` 与 `prompts/`：滑窗完整原文选源，create/merge/update_memory/skip；程序绑定来源和身份 |
| topic_refine + topic_consolidate | `service/topics.rs`：两阶段话题归类与全目录收敛，完整覆盖校验，保留正文修订 |
| 原数据库/mapper/schema | 不移入新仓；Meko conversation journal 与 memory text 取代持久化 |
| 原 Web 控制台 | 新的零构建只读 HTML，直接读取 Meko 并下钻 Run，无管理写接口 |
| 原 MCP tools/handlers/router | 不移入新仓；Agent 直接使用 Meko 原生 MCP，Skill 提供召回规范 |

这是按原有核心行为适配新存储架构的实现，不是原仓全部工具、数据库治理和 UI 操作的兼容复制。Meko 原生自动提炼保留独立地位；Shrimp 的完整知识卡采用程序标识隔离。

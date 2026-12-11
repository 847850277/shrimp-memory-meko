# 验收记录

日期：2026-12-11。执行目录为新仓 `shrimp-memory-meko`，工具链 Rust 1.97.0。

| Gate | 结果与证据 |
|---|---|
| 1 官方文档 | 已联网核对 Meko reference、memory、connect 与官方 meko-skills；真实工具名/参数和未实测返回形状见 `meko-mapping.md` |
| 2 架构 | 两包工作区；bin 仅 HTTP 上报；服务运行时只有出站 `storage/meko` 客户端；无数据库依赖、旧 mapper/schema、自建生产 MCP 入口；召回 Skill 校验通过 |
| 3 Mock 全链路 | 21 项 Rust 测试全部通过，覆盖三客户端解析、HTTP/seed 去重、统一 writer、三种卡片决策及 skip、丢失 add 回包、checkpoint 失败与重启、自动事实隔离、话题收敛、跨项目/分页、模型三后端、限流、异步唤醒与 UI/API |
| 4 编译检查 | `cargo test --workspace` 21 passed / 0 failed / 0 ignored；`cargo check --workspace --release` 成功；`cargo clippy --workspace --all-targets -- -D warnings` 成功；`cargo fmt --all -- --check` 成功；`cargo build --release --workspace` 成功 |
| 5 隐私和原仓 | Gitleaks v8.30.1 全源代码扫描无泄漏；附加检查无凭据文件、个人邮箱、非本机 IP、未核准域名或无关工作区项目名；原仓工作区干净，169 个已跟踪文件 SHA-256 与开始时一致 |
| 6 发布 | 私有仓 `847850277/shrimp-memory-meko`；提交身份固定为 `zhengpeng <12622645+847850277@users.noreply.github.com>`；main 推送后按下列命令独立核对私有属性与远端 HEAD |

附加检查：`node scripts/check_ui.mjs` 验证实际内嵌脚本的项目树、卡片、原文下钻、令牌、错误处理和不执行历史 HTML。Skill 使用官方 skill-creator 校验器验证。release 二进制执行了真实进程启动、`/health`、`/ui` 与 SIGINT 优雅退出测试。

Rust 测试分布：bin 集成 8 项、server 单元 3 项、server Mock HTTP 集成 10 项。测试夹具均为合成数据；Mock MCP 严格检查文档中的参数名、Bearer、User-Agent、MCP session/protocol headers，并交替返回 text/structuredContent；SSE 测试在响应之后保持连接打开以确认客户端增量解析。

## 复核

```bash
cargo test --workspace --locked
cargo check --workspace --release --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo fmt --all -- --check
python3 scripts/check_repository.py
node scripts/check_ui.mjs
gh repo view 847850277/shrimp-memory-meko --json nameWithOwner,isPrivate,url
git rev-parse HEAD
git ls-remote origin refs/heads/main
```

`check_repository.py` 扫描整个源代码树（含被 Git 忽略的凭据文件），只排除 `.git` 和编译输出 `target`；依赖锁文件也受检查。Gitleaks 二进制、扫描日志、临时测试数据和原仓哈希快照留在仓库外，不提交。

**真实服务边界**：本次没有提供 `MEKO_API_KEY` + `MEKO_DATAPACK_ID`，没有执行真实 Meko 租户探针或真实 LLM 付费请求。Mock 门禁通过不代表云端已实测。用户设置凭据后执行 `cargo run --release -p shrimp-memory-meko-server -- probe-meko`，再完成映射文档的实测清单。非幂等写入不确定时保守暂停、旧部署分页限制和单写进程边界均已记录。

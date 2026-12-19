# Toy SOTA Agent 演进记录（2026 年 12 月，22 轮独立提交）

本分支 `feat/sota-agent-20-rounds`（基线 `main @ 2fd2076`）参考 2026 年底主流 coding agent 的公开演进方向——**Pi 1.8–1.10**、**Claude Code 2.1.34x–2.1.35x**、**OpenAI Codex CLI 0.174–0.175**、**OpenCode 2.6.4**——共完成 21 轮代码迭代与 1 轮文档汇总与全工作区终检，每轮均独立验证并单独提交。

## 参考来源与对标方向

- **Pi 1.8–1.10**：`pi.appendUsage()` 非消息用量账本、MCP `2026-07-28` 无状态协议演进与非阻塞命名空间状态、多档位思考强度（含 `xhigh`）。
- **OpenCode 2.6.4**：首字后解码吞吐（TTFT）、置顶会话与稳定排序、未读/失败状态指示、200 条有界提示词历史、`session.fork` 生命周期钩子。
- **Claude Code 2.1.34x–2.1.35x**：`UserPromptSubmit` 等生命周期钩子、更稳健的压缩交接与路径边界校验、连续失败循环熔断、`xhigh` 思考预算。
- **OpenAI Codex CLI 0.174–0.175**：`/status` 可复制会话状态与用量报告、更准确的缓存与错误适配、上游协议细节健壮性。

## 逐轮提交清单

| 轮次 | 提交 | 模块 | 内容摘要 |
| ---: | :--- | :--- | :--- |
| 1 | `00affb8` | `runtime::usage` | 新增 `ExternalUsageRecord` 与 `UsageTracker::record_external` 外部用量账本及饱和加法 |
| 2 | `ab08107` | `runtime::usage` | 新增 `cache_hit_ratio`、`UsageBreakdown` 与 `formatted_status_lines` |
| 3 | `e2acc87` | `runtime::usage` | 扩展 `pricing_for_model` 至 2026 年底旗舰模型定价（保留旧版兼容与未知模型 `None`） |
| 4 | `b553ab0` | `runtime::compact` | 新增 UTF-8 安全的头尾字节截断 `truncate_oversized_tool_results_with_bytes` 与省略字数/字节提示 |
| 5 | `54fa816` | `runtime::compact` | 压缩摘要新增 `## Unresolved Errors` 未解决错误交接并保留最近 5 次验证记录 |
| 6 | `9279a42` | `runtime::file_ops` | `read_file_in_bounded` 增加输出总字节上限（512 KiB）与超长单行截断（16 KiB，保护压缩文件场景） |
| 7 | `cae5c3c` | `runtime::file_ops` | 新增 `resolve_within_root` 边界校验，拦截 `..` 穿越、外部绝对路径与符号链接逃逸 |
| 8 | `2a53eae` | `runtime::config`, `hooks` | 扩展 `HookEvent`：`UserPromptSubmit`、`SessionStart`、`SessionFork`、`Stop`（向后兼容旧配置） |
| 9 | `5a1bd04` | `runtime::hooks` | 为每个 hook 子进程强制超时终止（默认 10s，可配置），基于独立管道读取线程避免孤儿 fd 挂死并限制诊断长度 |
| 10 | `fd86542` | `runtime::checkpoint` | 新增 `CheckpointSummary`、`checkpoint_summary` 与按 ID 选择性回滚 `undo_checkpoint_by_id` |
| 11 | `700603d` | `runtime::conversation` | 在现有重复调用防护上新增连续 3 次相同失败即触发的熔断器（`[Failure Circuit Breaker]`） |
| 12 | `233d09e` | `runtime::usage` | 新增 `StreamMetrics` 与 `StreamMetricsRecorder`，严格从首块之后计算解码 `tok/s` 与 TTFT |
| 13 | `0975214` | `api::types` | 新增 `ThinkingEffort`（`Off`/`Low`/`Medium`/`High`/`XHigh`）序列化、别名解析与默认预算 |
| 14 | `cf53c3e` | `api::client` | `Retry-After` 支持解析 RFC 7231 HTTP-date（`IMF-fixdate`、`RFC 850`、`asctime`），零新增依赖 |
| 15 | `0d5fc88` | `api::classify` | 新增共享 `error_remediation_hint` 中文可操作排查建议（溢窗/网关超时/线程过期/401/TLS/429/代理） |
| 16 | `0cd02df` | `api::openai` | 修复 `prompt_tokens_details.cached_tokens` 未映射且重复计费问题；流内 `{"error":...}` 改为显式报错 |
| 17 | `df3303d` | `runtime::mcp_stdio` | 新增 `McpServerState`、`pending_server_names`、`MCP_STATELESS_PROTOCOL_VERSION = "2026-07-28"` 与无状态初始化拒绝检测 |
| 18 | `7d9ef60` | `runtime::session*`, `toy-gui` | `SessionMeta`/`SessionSummary` 增加向后兼容 `pinned`/`tags`、`set_session_pinned` 与置顶优先确定性排序 |
| 19 | `9a8a130` | `toy-gui::prompt_history` | 新增最多 200 条去重提示词历史环，输入框支持 `↑`/`↓` 回溯并保留未发送草稿 |
| 20 | `5b42623` | `runtime::session`, `toy-gui` | 新增 `SessionStats` 与 `format_status_report`；GUI 接入 `/status` 斜杠命令及命令面板复制报告 |
| 21 | `8affc30` | `toy-gui` | 新增矢量 `Icon::Pin`、侧栏「置顶」分组、后台会话未读/失败圆点、右键置顶/取消置顶与复制会话 ID |
| 22 | 本提交 | `docs` | 汇总 `docs/SOTA_EVOLUTION_2026.md` 并完成全工作区 `fmt`、`clippy -D warnings` 与 `cargo test --workspace --locked` 终检 |

## 验证方式

- 第 1–21 轮：每轮单独执行 `cargo fmt --all`、`cargo clippy --all-targets --locked -- -D warnings` 及对应模块/crate 测试。
- 第 11 轮（里程碑）与第 22 轮（最终）：执行全工作区 `cargo fmt --manifest-path rust/Cargo.toml --all`、`cargo clippy --manifest-path rust/Cargo.toml --workspace --all-targets --locked -- -D warnings`、`cargo test --manifest-path rust/Cargo.toml --workspace --locked`。
- 推送至远程分支后通过 GitHub Actions CI 验证 Linux 与 Windows 双平台构建与测试。

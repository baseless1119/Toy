# Pi 对照与后续优化评估（2026-11-12）

## 核验范围

本次核验安装的 MIT 开源 **Pi 1.5.1**，不是宣称已经审计远端 main 最新版本。参考官方仓库 <https://github.com/earendil-works/pi>，本机发布包 `@earendil-works/pi-coding-agent` 的 README、`docs/{sessions,session-format,rpc,rpc-commands,json,how-pi-works}.md`，及可读发布源码 `dist/core/session-manager.js`、`dist/modes/json-event.js`、`@earendil-works/pi-agent-core/dist/agent-loop.js`。

官方源码对应 `packages/coding-agent/src/{core/session-manager,modes/json-event}.ts` 及 `packages/agent/src/agent-loop.ts`。本次不引入 Pi 依赖、不移植 TypeScript Agent Loop、不改变 Toy 的资源信任和权限边界。

## 对照结论

| 主题 | Pi 1.5.1 | Toy 当前状态与判断 |
| --- | --- | --- |
| 共享 Runtime | 各模式共用 agent/session；SDK 和子进程 RPC 两种集成 | Rust Runtime 已共用，不再另造宿主 loop |
| Session Tree | 单文件 JSONL，parent/leaf、compaction/context edit、fork/clone，原始条目保留 | 完整树、typed revision/compaction、archive 已接入 CLI/GUI/Feishu；存储格式不同，不应为逐字段兼容重写 |
| 会话持久化 | `_persist` 首次 `openSync(...,"wx")`，后续 `appendFileSync`；`_rewriteFile` 重写 | 未在该 SessionManager 路径发现整个会话生命周期的跨进程 writer 锁或 revision CAS；不能声称 Pi 已有完整多 writer 保护。Toy 的整树替换和 tree/export 双文件风险不同，仍需自身设计 |
| 崩溃恢复 | 追加日志降低整历史重写频率，但不能据此推导 fsync、断电或并发合并保证 | 双文件事务、Windows backup 窗口、持久化频率和断电边界是独立可靠性工程，不把“用 JSONL”当万能修复 |
| RPC 管理 | get_state/messages/entries/tree/stats、new/switch/fork/clone、模型/命令查询等 | 已有显式固定项目既存 managed ID 路由及 get_state/get_capabilities。状态区分实时宿主 busy/队列/取消与 canonical Runtime 边界检查点、最近 turn 保存尝试，不冒称完整历史或 Pi 全量 state/settings。历史游标和独立管理命令仍缺，跨项目/任意路径写操作先设计权限 |
| 事件流 | message_update 为 delta-only，message_end 为完整权威消息；工具、compaction/retry 和 settled 可观察 | 共享 Runtime 文本回调已打通 CLI/GUI，JSONL --stream-events 显式暴露 delta-only 文本及 Toy run_turn 边界，默认输出不变；没有完整 message/block 同步，不从预览拼造 canonical history |
| Steering / follow-up | steering 在 assistant turn 工具执行完、下一模型调用前取出；follow-up 等当前工作结束；支持消费模式 | Runtime 新增显式 `run_turn_in_batch_with_steering`：完整 assistant/tool iteration 和自动验证后取一条，写入 canonical user 消息后继续模型；无工具时也可继续。JSONL 显式 --inner-steering 已接入，Runtime 返回后 recorded、保存后冻结 owner/注入输入终态，注入者只返回 incorporation receipt；默认仍是完整 run_turn 后的优先队列。GUI 已接入每 canonical 会话独立队列、64 queue+transferred、保存后冻结整组收据、停止 interrupt／仅取消当前保队列及批准仲裁；交互 CLI 已接单 stdin、显式批准 ID、运行中输入、每 owner 保存／整组冻结、fresh token 和 EOF drain／显式退出 interrupt；辅助 slash Runtime 共用批准 broker，旧 slash 忙时拒绝。生命周期/消费模式不冒称等价于 Pi |
| 取消与 settled | abort 与 clear_queue 分开；agent_end 不等于 agent_settled | Toy cancel 保队列、interrupt 清队列已明确，语义不必硬改成 Pi 的 response 时点 |
| Deadline | RPC 文档要求客户端处理自身 deadlines；所查 prompt 命令没有统一 wire run deadline 字段 | wire deadline 是 Toy 可选增强，不是已核验的 Pi 必备对齐项；先明确排队计时/单 turn 或 batch 范围 |
| Skills / Extension | skill 启动索引含 name/description，正文按需；进程内 TS 扩展可注册工具/命令和变换上下文 | CLI/GUI 已使用有界 name/description/origin/path 索引，正文经显式 `read_file` 工具结果进入 canonical；进程环境只授权 canonical 精确匹配的注册根，来源／冲突／拒绝诊断不并历史。非完整 YAML/registry，无自动用户目录发现、动态 reload 或每项目 trust UI；旧 renderer 与 `Skill` 工具独立保留。Rust handler 显式绑定已有；外部执行、动态 schema/mutable hooks 不能仅为“对齐”越过安全方案 |

Toy 证据入口：`runtime/src/{conversation,session_store,session_tree,resources,protocol}.rs`、`toy-cli/src/{main.rs,protocol_turn.rs,jsonl.rs,jsonl/steering.rs}`、`toy-gui/src/{client,worker}.rs` 及 `feishu-bridge/src/{agent,bridge,session_owner,session_map}.rs`（均在 `rust/crates/`）。尤其应分别核对 provider 读取 SSE 的时刻、Runtime 发出事件的时刻、最终树提交的时刻，不能仅凭方法名 `stream` 或 `lazy` 推导宿主行为。

Pi 的“最小可扩展”目标不要求每个产品都内置 sub-agent、plan mode 或所有界面。Toy 的 GUI、Feishu、权限策略和 Windows Job Object 是自身宿主/可靠性需求，不应以 Pi 是否提供作为唯一取舍。

## 调整后的优先级

1. **共享实时文本流与可选 JSONL 进度（已完成首片）**：兼容 ApiClient 流式回调入口、Runtime 统一文本事件及 CLI/GUI provider 已接入；完整返回消息和树为权威。JSONL 显式开启扩展，旧协议默认不变；完整 message/block 事件尚未完成。
2. **只读 RPC 状态/能力发现（已完成首片）**：get_state/get_capabilities 在活动 provider 中可响应，状态由同锁宿主记录与执行线程安全边界发布的轻量 Runtime 检查点组成，明确 checkpoint_only 及最近 turn 保存尝试；不是实时历史/完整 Pi state。查询不调用 provider、不入队、不从磁盘或显示投影重建；历史/增量游标和独立会话管理 API 仍待后续设计。
3. **内循环 steering 的宿主接入（JSONL、GUI 与交互 CLI 已完成）**：显式 --inner-steering、独立输入短锁、64 queue+transferred 额度、recorded/receipt 和保存后冻结整组 outcome 已实现，默认 wire/调度/查询形状不变。完整工具交换、当前 owner、取消/interrupt、失败及 EOF 回归已覆盖；[宿主契约](STEERING_HOST_CONTRACT.md) 中 GUI 会话队列、每 owner canonical 保存／整组冻结及停止／退出／批准仲裁已实施，交互 CLI 单 stdin／批准仲裁、运行中输入及辅助 slash Runtime 的 broker 也已实施，不在宿主各造一个 loop。终端 notice 不是稳定 wire／持久输入账本，最后保存失败的正常退出仍可能丢失未落盘内存，不宣称 Pi 会话或 TUI 等价。
4. **Skills 渐进披露和来源诊断（首片已实施）**：CLI/GUI 初始仅注入已授权 metadata 索引，正文由现有工具显式读取，默认不授权；project/user 优先级、同名拒绝不回退、目录／文件链接边界、预算和非 canonical 诊断已明确。见 [SKILLS.md](SKILLS.md)；不把环境授权、legacy `load_trusted` 或本次有界报告当成完整宿主 trust UI、统一 registry 或 sandbox。
5. **多 writer 保护（暂不前置）**：用户确认目前不需要多宿主共写同一会话；若将来需要，提升为立即前置任务。需要同时考虑 OS 锁的持有周期、陈旧快照 lost update、路径别名、删除与迁移，单次保存短锁或临时文件唯一命名不够。未实现前继续禁止多进程共享写入。
6. **可靠持久化与其他宿主**：Feishu canonical 磁盘生命周期首片已完成，唯一 worker 串行处理路由／turn／`/new`，完整树恢复，保存失败保留内存，回复失败不重跑；仍无用户取消、全量事件消费或持久输入账本，见 [FEISHU.md](FEISHU.md)。双文件恢复/断电、较细粒度 checkpoint、history/cursor 与 wire deadline 按真实调用需求单独设计。
7. **资源优先级/信任诊断、依赖维护、远端核验**持续开展；外部扩展能力需独立安全设计。本地测试通过不代表 GitHub CI/Dependabot 已确认。

## 增量对照：Pi 1.5.2 → 1.10.0（2026-12-17）

核验 `earendil-works/pi` 近期发布（v1.5.2 ～ v1.10.0）中对 Toy 具有直接工程价值的改进点：

| 主题 | Pi 近期更新 | Toy 现状与本次落地 |
| --- | --- | --- |
| 信号终止退出码 | `pi.exec` 被信号杀死时返回 `128 + signal`（如 SIGKILL=137、SIGTERM=143），而非丢失或返回 0（#12088） | **已落地**：`runtime/src/bash.rs` 新增 `exit_code_from_status`，Unix 下信号终止规范化为 `128 + signal` 并写入 `return_code_interpretation` |
| MCP Stdio 关闭防挂死 | 子进程残留管道持有者时关闭限时约 2.5s 放弃，避免退出/重载卡死（#12749） | **已落地**：`runtime/src/mcp_stdio.rs` 为 `McpStdioProcess::shutdown` 增加先关 stdin + `2.5s` 超时上限，且 `McpServerManager::shutdown` 不再因单个服务失败中断其余服务清理 |
| Provider 重试与溢出分类 | 补齐 Socket 错误码（`ECONNRESET`/`EPIPE`/`ETIMEDOUT`）、`upstream SSE stream failed`、`MALFORMED_RESPONSE`、Bedrock `Too many tokens, please wait` 限流误判、请求体超限 `decoded body exceeds`（#12128/#12574/#12605/#12622/#12625） | **已落地**：`toy-gui/src/client.rs` 补全瞬态重试特征、区分 Bedrock 限流与上下文溢出、补充请求体超限溢出判定及回归单测 |
| 指令文件软链接/大小写去重 | `AGENTS.md` 经软链接或 Windows 大小写路径重复加载两次（#13004/#13027） | **已落地**：`runtime/src/prompt.rs` 在 `discover_instruction_files` 中按 canonical 路径（Windows 忽略大小写）前置去重 |
| System Prompt 模型名 | 在系统提示中注明当前模型并在切换模型时保持同步（v1.9.1/v1.10.0） | **已核验**：Toy 的 GUI / CLI / Feishu 均已通过 `with_model_name` 注入当前模型 |
| 待后续规划 | 延迟/异步 MCP 命名空间（`registerPendingNamespace`）、长对话虚拟化行缓存进一步提速、MCP 无状态协议 `2026-07-28`、原目录丢失会话的「继续 / Fork / 取消」恢复流 | 列为下一阶段可选演进项，按真实使用场景逐步推进 |


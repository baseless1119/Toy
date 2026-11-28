# Toy Runtime Architecture

## 目标

Toy 的核心是与界面无关的 Agent Runtime。CLI、GUI、Feishu 和未来的 RPC/Web 宿主都应消费同一套 runtime 事件和状态，而不是复制请求、工具和会话逻辑。

## 分层

```text
Frontend / Adapter
  ├── toy-cli       terminal rendering, REPL, JSONL/RPC framing
  ├── toy-gui       project/session UI, markdown rendering
  └── feishu-bridge message/webhook adapter
          │
          ▼
Agent Runtime
  ├── ConversationRuntime   turn scheduling and lifecycle
  ├── Session / SessionStore history and persistence
  ├── ApiClient              provider-independent model stream
  ├── ToolRegistry/Executor  tool schema, permission, execution
  ├── PermissionPolicy       authorization and prompting
  ├── HookRunner             lifecycle middleware
  ├── CompactionService      context projection and summaries
  └── ResourceLoader         instructions, skills, MCP, extensions
          │
          ▼
Provider / OS boundary
  ├── Anthropic/OpenAI compatible API
  ├── shell/filesystem/network
  └── MCP servers
```

## 当前稳定接口

- `runtime::ConversationRuntime`：负责一轮用户输入、模型请求、工具调用、验证、压缩和结束事件。
- `runtime::AgentEvent`：前端无关的运行时事件。
- `runtime::ApiClient`：将 provider stream 隔离在 runtime 之外。`stream_with_text_events` 的同步文本回调提供增量展示，返回完整 events 仍是 canonical 响应；兼容默认实现调用 `stream_with_context` 并重放 buffered fragments。CLI/GUI SSE provider 显式覆盖实时回调，Runtime 统一转为 TextDelta，不在完成后重复发合并全文，不从失败/取消的预览重建历史。JSONL 以 `--stream-events` 显式开启 TextDelta 和现有 Runtime turn 边界；它不是完整 message/block 同步协议，详见 [JSONL.md](JSONL.md)。
- `runtime::ToolExecutor`：将工具实现隔离在 runtime 之外。
- `runtime::Session` / `SessionTree` / `SessionStore`：负责 active context 投影、完整分支历史和持久化；Runtime 原子验证后 resume/fork，共享 Agent Loop（见 [SESSIONS.md](SESSIONS.md)）。
- `runtime::PermissionPolicy`：在工具执行前决定 allow/deny/prompt。

## 内循环 steering（共享 Runtime、JSONL opt-in 与 GUI 队列）

`run_turn_in_batch_with_steering` 接收非阻塞 `FnMut() -> Option<String>`。Runtime 在完整 assistant/tool iteration 和自动验证后、下一模型调用前取一条 steering；即使没有 tool_use，也在结束前检查。第一次模型调用前不取，观察到取消或下一模型调用预算耗尽时不取。可搭配 `TurnQueue::drain_steering`，该方法保留 follow-up 和 interrupt 元数据，不替宿主结算请求。

回调返回 `Some` 即移交输入；Runtime 紧接着追加真实 canonical user 消息，再继续模型循环。若取消恰好发生在移交中，已消费输入仍入树；provider 随后失败也不回滚该输入。回调不是 assistant 完成或保存确认。不要从 delta、工具显示文本或回调自身伪造历史。

这是一个 Runtime turn：注入输入共享原 `RunContext`、取消 token/deadline、权限策略及 prompter、模型 iteration 预算。`AgentStart`/`TurnStart`/`AgentEnd` 不按每条注入输入重发，auto-compaction 仍在整个调用完成后执行；不自动发 `AgentSettled`。之后的独立 turn 若需继续，仍由宿主提供 fresh token。调用方不得在回调中阻塞等输入，也不得持宿主锁执行后续 provider/tools/save。

既有 `run_turn`、`run_turn_in_batch`、`run_turn_with_queue` 和单次 CLI／默认 JSONL 路径保持原语义；JSONL 显式 `--inner-steering` 才接此入口，能力边界改为 `between_assistant_tool_iterations`，否则仍为 `between_run_turns`。`toy-cli/src/protocol_turn.rs` 适配 Runtime 调用与保存，不复制 loop；`jsonl/steering.rs` 用独立输入短锁维护 FIFO 移交和 64 queue+transferred 额度，poll 不持输出锁或执行 I/O。Runtime 返回后发布 `SteeringRecorded`，仍尝试 canonical 保存，随后在宿主调度锁下冻结 owner 与已注入请求的整组 outcome，按 owner AgentEnd/response、FIFO incorporation receipts 收尾，最后才推进队列/settled。receipt 不复制 answer、不反写历史，失败不撤销已记录输入；默认 wire/查询形状不变，公共 `ProtocolEvent` 新成员影响外部穷尽 match。GUI 的 `worker/queue.rs::TurnControl` 已接入同一 Runtime steering 入口：每 canonical 项目／会话独立队列、64 queued+transferred、当前 owner 的 fresh token、每 owner 保存后冻结整组 UI 收据，再由同一 Runtime 继续下一 owner，最终一次 settled／SessionFinished。`batch_ui.rs` 仅维护有界非持久投影，不从收据或预览重建历史；批准 reply channel 串行仲裁。停止／退出 interrupt，另提供保队列的仅取消当前；交互 CLI 的 `repl/reader.rs` 独占 LineEditor／stdin，主线程保留唯一 LiveCli／Runtime；`repl/control.rs` 短锁处理 64 queued+transferred、单调输入／批准 ID 和 fresh-token owner，`repl/batch.rs` 适配同一 Runtime 入口及保存／整组冻结／settled。busy 普通文本为 follow-up，显式 `/steer` 注入；`/cancel` 保队列，`/stop`／退出 interrupt，EOF drain 但拒绝批准。普通回合和辅助 slash Runtime 均由同一 ID 回复 broker 仲裁，bare y/yes 不是批准；工具 stdin 仍 null、权限不扩大。配置／会话旧 slash 忙时拒绝，未保存状态先重试 checkpoint，`command finished` 不等于保存成功。终端 notice／输入历史不恢复 canonical，也不承诺稳定机器 wire、真实 TTY 回显或重启 exactly-once。不冒称 Pi RPC 兼容。详细容量、失败优先级和停止/退出边界见 [宿主 steering 契约](STEERING_HOST_CONTRACT.md)。

## 事件原则

事件分为两类：

1. **运行生命周期**：`AgentStart`、`TurnStart`、`TurnEnd`、`AgentSettled`、`AgentError`。
2. **可观察工作**：文本增量、工具开始/更新/结束、验证、压缩和上下文预算。

`AgentEnd`/`AgentSettled` 必须保持语义区分：一个低层 run 结束后，runtime 仍可能自动重试、压缩或处理队列消息；只有 settled 才表示本次自动工作已经停止。

## 持久化原则

- 原始历史不能因为 compaction 被删除。
- 模型上下文是从 session 历史投影出来的，不等于磁盘上的完整历史。
- session 写入必须经过临时文件，避免在进程崩溃时把已有会话截断。
- Runtime 已同步带 `id`/`parent_id` 的 Entry Tree；结构化消息和 compaction 增量可无损还原 active messages + archive，usage 包含该分支已压缩消息。
- 采用新 state API 时，独立 `.tree.json` 是恢复来源，旧线性 JSON 是兼容导出；保存先树后线性，损坏树不静默回退。旧展示树需与 companion 线性历史匹配后补全 payload。
- CLI/GUI 恢复、编辑、压缩和 Runtime 重建均保留完整树；托管列表支持 tree-only，外部路径有明确 sidecar。编辑/删除记录 typed revision，不从 UI 文本构造消息，也不是敏感数据擦除。
- Feishu 的 `session_owner.rs` 由唯一 FIFO worker 独占，普通输入和 `/new` 均排队；完整树恢复 Runtime，成功／错误返回树后等待线程清理，再树优先保存并回复。保存失败保留内存树供下一轮继续，切换前先重试；坏树／坏映射不静默另建，candidate 保存及映射写入成功后才安装。网络发送失败不重跑 Agent Loop；沿用的普通 JSON 路由写入不是事务或持久投递账本。见 [FEISHU.md](FEISHU.md)。
- GUI worker 保存 canonical 树后发送独立 `SessionFinished`；停止保留任务至收尾，退出等待所有项目任务并重试失败缓存，保存失败取消正常退出。任务/缓存按规范化项目路径 + session ID 隔离；流式显示不是会话事实来源。
- JSONL 的 `get_state`/`get_capabilities` 是宿主只读适配，不复制 Runtime loop。独立 reader 在同一宿主锁下观察 busy/当前请求/队列/取消/保存阶段；唯一执行线程发布 startup/turn_start/before_save/after_save 轻量检查点（ID 来自已选 managed handle，active entry 和消息/归档计数来自 canonical Runtime）。记录明确 checkpoint_only，活动循环中的新消息不是实时可读历史；不读磁盘或显示投影、不复制完整 payload、不借查询重试保存。typed HostUpdate 与 wire 消息隔离，保存前后观察失败仍尝试 canonical 保存；last_turn_save 不涵盖路由前保存旧会话，也不承诺事务/断电安全。详见 [JSONL.md](JSONL.md)。
- 单文件临时替换不是双文件事务或并发写锁。Windows rename 备份窗口、完整崩溃恢复和多 writer 协调仍待后续切片；JSONL 默认 `session_id` 不路由；显式 `--session-store` 才在根 batch 边界恢复固定项目中的既存托管会话，排队项绑定已选 Runtime，失败拒绝而不在旧会话执行输入。

## 宿主边界

宿主可以负责：

- 输入和输出渲染。
- 用户交互和权限确认 UI。
- 将 `AgentEvent` 转换为终端、GUI 或消息平台格式。
- 选择项目、模型、session 和配置。

宿主不应负责：

- 重新实现 Agent Loop。
- 直接拼装 provider-specific tool result。
- 直接修改 session 内部消息配对规则。
- 绕过 runtime 执行工具或验证。

## Skills 索引与信任边界

`ResourceLoader::skill_index` 为注册根生成有界 name／description／origin／canonical path 索引。CLI／GUI 使用 `skill_index_from_environment`，只接受可信进程环境 `TOY_TRUSTED_SKILL_ROOTS` 对绝对 canonical 根的精确授权；项目内容不能自授权，不隐式发现用户目录。按 project > user／路径稳定排序，先占名称再验证，拒绝优先项不回退同名低优先项；先检查目录链接边界再枚举，越界／不可读目录拒绝整个索引。

初始 prompt 不再注入 skill 正文；显式 `read_file` 的真实工具结果才按既有规则进入 canonical，无合成激活历史、另一个 Agent Loop 或新工具授权。信任仅控制索引资格，不是所有文件访问的 sandbox；metadata 与后续读取仍有 TOCTOU。诊断为 CLI stderr／GUI 最近报告的有界非 canonical 投影，GUI 只对匹配项目与会话显示，不从该投影恢复历史。格式、预算及 legacy renderer／`Skill` 工具的独立边界见 [SKILLS.md](SKILLS.md)。

## Extension 执行边界

可信 `ExtensionRegistry` 的声明通过宿主显式绑定为 `ExtensionRuntime`，验证完整后由 `ConversationRuntime::set_extensions` 原子安装。扩展实现共享 `ToolExecutor`、permission/pre/post hook、RunContext 和结构化工具事件，不另建 Agent Loop。观察型 hook 接收与宿主相同的 AgentEvent，失败写入有界结构化诊断，由宿主消费。

外部队列宿主使用 `run_turn_in_batch`，整批耗尽后调用 `notify_settled`；runtime 自有队列同样只在批次末尾通知 settled。manifest 的 entrypoint 不执行，不自动发布 provider schema，也不隐式加载项目扩展。API、信任、命名空间及 reload 约束见 [EXTENSIONS.md](EXTENSIONS.md)。

## 前台工具进程所有权

Context-aware bash 的进程生命周期由 runtime 管理，宿主不自行执行清理。Unix 保持 process group；Windows 用私有 `ToolProcess` 持有 Job Object，suspended 创建并分配后才恢复，分配失败即返回错误，不回退 PID 树枚举。取消时按 job 终止、关闭 job，再等待真实管道 reader 完成；即使 root 已退出仍保留后代所有权。正常结束也关闭 job，不保留 quiet background 后代。

该边界不是 sandbox；legacy background API、MCP server 和外部服务启动的非成员进程不在本切片范围。依赖提供安全 OS API，workspace `unsafe_code = forbid` 不变。证据和限制见 [PROCESS_DIAGNOSTICS.md](PROCESS_DIAGNOSTICS.md)。

## 演进顺序

1. 统一 runtime 和事件协议。
2. 引入 RunContext、取消、超时和结构化工具结果。
3. 将 Session 演进为 Entry Tree。
4. 建立 ResourceLoader、Skills 和 Extensions。
5. 提供严格 JSONL/RPC，多宿主复用 runtime。
6. 完善 sandbox、权限、诊断和可观测性。

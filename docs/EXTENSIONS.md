# Runtime Extensions：显式的进程内执行绑定

当前切片让可信 manifest 的 `tools` / `events` 接入真正的 `ConversationRuntime`，而不是仅发现文件。它是 Rust 宿主 API，不是自动加载插件的 CLI 命令。

## 信任与能力边界

- `ExtensionRegistry::discover_with_trust(root, trusted)` 扫描 `.toy/extensions/*.json`；未信任返回 `PermissionDenied`。旧 `discover(root)` 等价于调用方显式选择信任，不能用于未信任项目。
- manifest 的 `entrypoint` 仍然只是 metadata，**不会被读取为代码、spawn、import 或执行**。没有动态库、脚本或外部进程加载器。
- 宿主显式提供 `Send + 'static` 的 Rust 处理器，全部声明绑定完成后才可安装。未知扩展、未声明能力、重复绑定、缺失绑定、未知事件、工具名称冲突均为结构化 `ExtensionError`。
- 工具名为 `ext__<extension>__<tool>`；扩展名不能包含 `__`，声明使用非空 ASCII 字母/数字/下划线/连字符，最终工具名称最长 64 字节；重复声明拒绝发现。
- 安装非空 registry 后 `ext__` 是扩展专用命名空间，未知扩展工具不会回落到基础执行器。未安装扩展时，不改变现有基础执行器的路由。
- `ExtensionRuntime::new(registry, reserved_tools)` 的第二个参数必须列全宿主基础工具名，以拒绝覆盖；安装非空 registry 时任何基础工具占用 `ext__` 前缀都会拒绝构建，而不只是拒绝同名工具。宿主同时负责向 provider 发布适当的工具 schema。**本切片不自动发布 schema，也不改变任何宿主的模型工具列表。**
- 扩展工具仍经过现有 permission policy、pre-tool hook、RunContext、post-tool hook 和结构化 ToolCallEnd。未知工具权限默认要求 `danger-full-access`，不会因可信 manifest 自动授权；扩展工具保守视为可能修改状态，参与已有的可选 verification。
- 进程内处理器不是沙箱。取消、deadline 都是协作式的：处理器必须检查传入 RunContext，并负责自己启动的任务/进程；runtime 不能抢占一个阻塞的 Rust 回调，也不捕获 panic。不要绑定不可信代码。

## 最小 Rust 宿主示例

```rust,ignore
let registry = ExtensionRegistry::discover_with_trust(&project_root, project_trusted)?;
// 列全基础工具名称；动态 MCP 工具也应包含在内。
let mut extensions = ExtensionRuntime::new(registry, &["bash", "read_file", "write_file"])?;
extensions.bind_tool("audit", "echo", |input, context| {
    if context.is_cancelled() {
        return ToolResult::error("cancelled");
    }
    ToolResult::success(input)
})?;
extensions.bind_event("audit", "agent_end", |event, context| {
    // 写入宿主的观察系统；机器宿主不要向协议 stdout 打印。
    observe(event, context);
    Ok(())
})?;
runtime.set_extensions(extensions)?;
// 宿主自行将 ext__audit__echo 的 schema 发布给模型。
runtime.run_turn("hello", None)?;
```

对应 `.toy/extensions/audit.json`：

```json
{"name":"audit","tools":["echo"],"events":["agent_end"]}
```

`ExtensionRuntime` 自身实现 `ToolExecutor`，兼容字符串执行、context-aware 执行与结构化执行；`ConversationRuntime` 中的扩展和基础工具共享同一 Agent Loop。工具处理器可返回完整的 stdout/stderr、exit code、content blocks 和错误标记；runtime 记录耗时并区分主动取消与超时。

## 事件观察与批次边界

事件名：

- `agent_start`、`agent_end`、`agent_settled`、`agent_error`
- `turn_start`、`turn_end`、`text_delta`、`context_budget`
- `tool_start`、`tool_update`、`tool_end`
- `verification_start`、`verification_end`
- `compaction_start`、`compaction_end`

观察器收到与宿主 sink 相同的 `AgentEvent` 及本次 RunContext，不能改写事件、工具结果或对话。它可使用共享 token 请求取消，但不能批准权限。多个扩展按名称排序，同一事件在宿主 sink 之前同步分发。回调应快速返回。

hook 返回 `Err(String)` 不使 Agent turn 失败，也不打印日志；runtime 保留最近 **128 条**结构化 `ExtensionDiagnostic`（code=`hook_failed`，包含扩展名、事件名、run ID、消息）。宿主通过 `take_extension_diagnostics()` 消费并决定如何呈现；溢出淘汰最旧记录。替换扩展前应先取走需要保留的诊断。

- `run_turn_with_context_events` / `run_turn`：一次 start/end，成功或错误后 settled。
- `run_turn_with_queue`：各 turn 都有 start/end，整批完成后仅一次 settled；错误时保留 pending queue，不提前 settled。
- 外部调度器：使用 `run_turn_in_batch`，消费或丢弃全部 pending work 后再调用 `notify_settled`，不要把单 turn 结束当作空闲。错误仍补齐 `agent_end`。
- JSONL 宿主已切换为外部批次 API，在同一调度锁下完成观察器通知和 wire settled，避免 turn 交接时提前触发 hook。JSONL 目前仍不自动加载扩展。

兼容说明：单 turn 出错时原先可能在 `agent_error` 后直接返回，现在会补齐 `agent_end`，独立 turn API 随后通知 `agent_settled`。外部批次 API 则由宿主决定何时 settled；JSONL wire 仍由宿主生成唯一 start/end/response/settled，没有增加重复协议事件。旧 manifest 若使用含空白、非 ASCII 或 `__` 的扩展名，需要重命名；工具/事件重复声明现在会拒绝，而不是默默去重。

这些 hook 是现有 AgentEvent 的观察面，并非 Pi 全部生命周期的实现；session/context/model/UI 可变 hook、tool policy 中间件及加载/卸载回调仍未提供。

## Reload

在两个 run 之间重新执行发现、构建 `ExtensionRuntime`、绑定、`set_extensions`。安装先验证全部绑定，再替换旧集合；验证失败时旧工具/hook 保持有效。重新发现失败时宿主不要替换旧集合。成功替换不复制旧 handler；移除 manifest 后重新发现并安装会移除其工具和 hook，不改变 conversation history。运行中不能通过共享不可变引用 reload 同一个 runtime。

## 验证

`rust/crates/runtime/tests/extensions.rs` 使用临时项目、进程内模拟 provider 和真实 ConversationRuntime 验证工具执行、结构化结果、事件一致性、权限拒绝、协作取消/超时、队列边界、compaction、未知声明、完整绑定、诊断上限和原子 reload；不依赖远程模型、凭据或固定开发者路径。

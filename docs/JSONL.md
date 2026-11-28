# JSONL 宿主协议

启动：`toy [--model MODEL] [--permission-mode MODE] jsonl [--session-store] [--stream-events] [--inner-steering]`。
三个可选 flag 可任意顺序组合；未知、重复 flag 或额外参数报用法错误。
使用 CLI 的 provider/auth 配置。stdin 每行一个请求，stdout 每行一个 JSON 对象并立即 flush；诊断只写 stderr。空行忽略。

## 请求与队列

```json
{"type":"run","request_id":"req-1","run_id":"run-1","prompt":"hello"}
{"type":"follow_up","request_id":"follow-1","run_id":"run-1","prompt":"then add tests"}
{"type":"steering","request_id":"steer-1","run_id":"run-1","prompt":"prioritize Windows support"}
{"type":"cancel","request_id":"cancel-1","run_id":"run-1"}
{"type":"interrupt","request_id":"interrupt-1","run_id":"run-1"}
```

- `request_id` 关联单次请求；客户端应使用唯一值。`run_id` 标识从根 run 到队列耗尽的整个 **batch**，不是某个 queued turn 的新 ID。建议不同 batch 使用不同 run id，避免迟到控制请求误取消新一批工作。
- 每个进程持有一个 ConversationRuntime，一次只接受一个 batch。执行期间直接发送第二个 `run` 返回 `run_active`；需显式使用队列请求。
- 默认模式的 `run.session_id` 仍是可选 RunContext 元数据，不切换磁盘会话。显式启用 `--session-store` 后才按托管 ID 恢复，详见下节；两种模式均不支持并行 session。
- `steering` / `follow_up` 只接受匹配活动 batch 的请求，默认最多 **64 个待处理 turn**，超出返回 `queue_full`。已开始执行的 turn 不计入待处理数；`--inner-steering` 下额度还包含已移交但未最终结算的输入，见下节。
- 默认在当前 turn 结束后，先按 FIFO 消费 steering，再按 FIFO 消费 follow-up，能力报告 `between_run_turns`。显式 `--inner-steering` 才在完整 assistant/tool iteration 后注入；两种模式均不在单个模型/工具调用中途注入，也不隐式取消当前 turn。
- 每个 queued turn 使用同一个 ConversationRuntime 和会话历史；调度复用 runtime 的 typed `TurnQueue`，现有字符串 `RunQueue` API 保留。
- 队列请求被接受后立即发 `turn_queued` 事件，而不是先发一个成功 response：每个请求始终只有一个最终 response，表示执行结果或被丢弃的原因。

```json
{"type":"event","request_id":"steer-1","run_id":"run-1","version":1,"event":{"event":"turn_queued","kind":"steering"}}
```

独立 stdin reader 可在 provider 请求、SSE 读取、retry backoff 和 context-aware 工具执行期间处理控制请求；不另建 Agent Loop。

## 可选内循环 steering

`toy jsonl --inner-steering` 复用唯一 Runtime loop，默认关闭，与另外两个 flag 独立组合。不带它时原 wire、队列及查询形状不变。

- 完整 assistant/tool iteration 和自动验证后、下一模型请求前最多取一条 FIFO steering；text-only assistant 也可继续。首次模型前、观察到取消或没有下一模型预算时不取。follow-up 永远独立执行；没有被取走或迟到的 steering 留队，之后作为独立 turn 获得普通 execution response。
- 已取输入立即成为 canonical user 消息，共享当前 owner 的 RunContext/token/deadline、权限、iteration 预算，不重跑或回队列。owner 是**当前执行请求**，不一定是 batch root；所有文本、工具和 turn 生命周期仍只归 owner，不为注入请求伪造 start/end。
- `queued + transferred-but-not-finalized <= 64`，不含当前 owner；移交不释放额度，最终响应成功输出后才释放。查询不占额度；request_id 重复也不合并接受项，客户端仍应使用唯一 ID。

Runtime 调用返回（含错误）后、保存前，按消费 FIFO 发布：

```json
{"type":"event","request_id":"C","run_id":"batch-1","version":1,"event":{"event":"steering_recorded","owner_request_id":"B"}}
```

它只证明 canonical **内存**已记录输入，不证明 provider 已处理或保存成功，不依赖 `--stream-events`。随后尝试保存，宿主冻结整组 outcome，再输出 owner AgentEnd、owner execution response、FIFO injected responses。成功注入的 C 只有 incorporation receipt，不复制 B 的 answer：

```json
{"type":"response","request_id":"C","run_id":"batch-1","ok":true,"result":{"disposition":"incorporated","owner_request_id":"B"},"error":null}
```

`--session-store` 开启时 receipt 增加实际托管 `session_id`。若需要独立回答，使用 follow-up。失败仍为 `ok:false/result:null/error`，保存失败优先于取消/超时，再优先于 Runtime 错误；已经记录的输入不撤销，不能据此安全重试。cancel 保未消费队列；interrupt 只丢弃未消费项并回复 interrupted，已移交项随 owner 保存和结算。冻结后到达的取消不能追溯改变同组结果；未结算前不发 batch-root settled。

输入队列/移交账本用独立短锁，poll 不持 stdout/宿主输出锁、不等输入、不执行 I/O。provider/tools/save 不持这些锁。stdout 背压仍可能阻塞所有协议输出，必须持续消费。保存/观察/输出失败仍尝试 canonical 保存；健康传输的普通收尾才保证每接受项一个最终响应，不提供持久请求账本、重启幂等、exactly-once、多 writer 或断电保证。公共 Rust `ProtocolEvent` 新增 `SteeringRecorded`，外部穷尽 match 需适配。完整约定见 [STEERING_HOST_CONTRACT.md](STEERING_HOST_CONTRACT.md)。GUI 和交互 CLI 尚未接入。

## 只读状态与能力发现

无需额外 flag，空闲或活动 batch 中均可发送：

```json
{"type":"get_capabilities","request_id":"caps-1"}
{"type":"get_state","request_id":"state-1"}
```

每个查询只返回一个普通 `response`，不入队、不占用 64 pending 容量、不触发 Agent 生命周期或 provider、不保存/恢复/修复会话。`request_id` 必填且应唯一；查询的 `run_id` 可省略，响应回显 `""`，或提供字符串作查询关联并原样回显，**不是活动 batch 筛选器**。不接受 `run_id: null`。与其他请求一样，未知额外字段不参与处理，查询上的 `session_id` 也不会选择会话。CLI 启动仍初始化原有配置/auth 与默认会话，此接口不是免配置的离线 doctor。

`get_capabilities.result` 报告实际启动配置：`protocol_version: 1`，支持的 `commands` 和启用的 `events`，`max_pending_turns: 64`，`session_routing: "metadata" | "existing_managed_id"`、`project_scope: "fixed_startup_project"`、`stream_events` 和默认 `steering_boundary: "between_run_turns"`。`--inner-steering` 时边界改为 `between_assistant_tool_iterations`，events 增加 `steering_recorded`，并仅在此模式增加 `max_outstanding_inputs: 64`、`outstanding_scope: "queued_and_transferred_excluding_current_owner"`。以下字段当前均为 false：`parallel_batches`、`named_session_creation`、`arbitrary_session_paths`、`history_api`、`wire_run_deadline`、`interactive_permission_approval`、`concurrent_session_writers`。最后一项表示不支持多进程共写，不是已经提供排他锁。`state_scope` 为 `"host_and_runtime_checkpoints"`。

`get_state` 的空闲响应示例（ID/计数仅示意）：

```json
{"type":"response","request_id":"state-1","run_id":"","ok":true,"result":{"scope":"host_and_runtime_checkpoints","busy":false,"active":null,"session_checkpoint":{"freshness":"checkpoint_only","observed_at":"after_save","session_id":"actual-managed-id","active_entry_id":"entry-7","message_count":2,"archived_message_count":0},"last_turn_save":{"request_id":"req-1","run_id":"run-1","session_id":"actual-managed-id","ok":true}},"error":null}
```

- **宿主实时状态**：`busy` 表示 batch 仍被占用；活动时 `active` 包含 `root_request_id`、当前 `request_id`、batch `run_id`、`phase`、`pending_turns`、`cancellation_requested` 和 `interrupting`。`phase` 为 `preparing`（接收/选路或准备下一队列项）、`running`（已开始 turn，可能执行 provider/工具）、`saving`（正在进行本 turn 的保存尝试）、`finishing`（保存尝试已返回，宿主仍在发送最终响应/选择下一项）。没有活动 batch 时 `active: null`。队列数不包含当前 turn；cancel 后 fresh token 会令下一项的 cancellation_requested 恢复 false。
- 仅 `--inner-steering` 时，活动 `active` 额外包含 `transferred_inputs`（已移交未最终结算）和 `unresolved_inputs`（queue+transferred）；`pending_turns` 仍只计队列。transferred 不是实时 canonical 记录证明，输入移交与 Runtime 下一行追加之间有观察窗口；recorded 事件须等 Runtime 返回。
- **Runtime 检查点不是实时历史**：唯一执行线程从已选托管 handle 获取真实 `session_id`，从 canonical Runtime getter 收集 `active_entry_id`、`message_count`（当前上下文，含各 role）和 `archived_message_count`。采集时机 `observed_at` 为 `startup`、`turn_start`（路由成功后、追加本次 user 输入前）、`before_save`、`after_save`。`active_entry_id` 可为 null。运行期间只提供最近检查点，始终标记 `freshness: "checkpoint_only"`；模型/工具循环中的新消息或 compaction 不即时更新计数。不能用它、文本增量或计数重建完整历史。
- 准备路由或下一队列项期间，检查点可能仍属于上一 turn/会话；请核对 `observed_at` 与真实 `session_id`，不能把客户端传入的 metadata 或待解析 ID 当成已选 Runtime。执行前路由拒绝保留原检查点，不伪造新会话观察。默认 metadata 模式下，检查点仍返回实际托管会话 ID，而不是 `run.session_id` 的任意元数据。
- **保存尝试与运行成功分开**：`last_turn_save` 初始为 null，之后记录最近实际 turn 的 request/run/session ID 和保存返回值 `ok`。它不涵盖路由切换前保存旧 Runtime 的独立尝试，也不会被查询或路由拒绝覆盖。取消/provider 失败的 turn 仍可能成功保存；反之保存失败也可能已经提交权威树。`ok: true` 不保证双文件事务、fsync/断电安全或多个 writer 一致性，`ok: false` 也不表示磁盘完全未改动。修复路径后查询不会触发保存重试。
- 检查点/阶段在宿主调度锁下读取/发布，队列/移交账本通过独立短锁投影；查询按同一顺序读取两者，短锁不覆盖协议输出。provider、工具和磁盘保存不持有这些锁。检查点与宿主状态的组合是一致的宿主观察，不是与正在变更的 Runtime 内存做原子同步读取。不额外暴露 token、provider URL、模型 prompt、工具 payload 或项目绝对路径。
- 查询响应可以和活动 batch 的 event/response 交错，按查询自身 request_id 关联；`busy: false` 是一次观察，不保留执行槽，也不替代客户端消费 `agent_settled` 的协议要求。stdout 背压仍可能阻塞所有输出，客户端必须持续消费。

公共 Rust `ProtocolMessage` 新增两个成员，外部穷尽 match 需适配；已有 wire 请求的输出没有自动加入状态或能力记录。

## 显式磁盘会话路由

`toy jsonl --session-store` 固定使用启动时的项目目录，示例：

```json
{"type":"run","request_id":"resume-1","run_id":"batch-1","session_id":"existing-managed-id","prompt":"continue"}
```

- 启动仍创建一个默认新会话。省略/null `session_id` 继续当前会话；成功响应新增 `result.session_id`，返回实际托管 ID，后续进程可用它恢复。未启用该模式时响应形状不变。命名新建、列表、删除、任意路径/项目切换尚无 wire API。
- 显式 ID 必须通过 Runtime 托管 ID 校验且已存在；不接受路径分隔符、`..`、盘符/ADS、NUL、空 ID 或保留 `.tree` 后缀。未知 ID 返回 `session_not_found`，不会因拼写错误自动创建。只有权威树、没有线性导出的会话仍可恢复；坏树返回错误，不回退旧导出。
- 只在根 run 边界解析/切换。候选完整树先验证、构建，再保存当前 Runtime；全部成功才安装。当前会话保存失败会阻止切换，保留内存 canonical 状态。同会话不重载磁盘；识别权威来源的 Windows 大小写/符号链接别名，避免失败保存后用陈旧磁盘内容覆盖内存。此检查不是跨进程锁或符号链接 sandbox。
- queued turn 固定使用根 run 已选 Runtime，不再次解析来源 ID；外部修改来源文件/别名不能将正在排队的输入切换到另一会话。模型和权限仍是显式宿主配置，不从磁盘 marker 自动加载 provider 或提升权限。
- 路由拒绝发生在执行前，没有 `agent_start`/`agent_end`，只有失败 response 和一次根 `agent_settled`；若解析期间已接受排队请求，也逐个以相同原因最终拒绝。不会在上一个会话误执行 prompt，不污染其 Agent Loop 生命周期。控制与入队仍可在准备期间响应。
- 无跨进程 writer 保护；不要让多个 CLI/GUI 进程同时写同一个会话。先树后导出不是事务，详见 [SESSIONS.md](SESSIONS.md)。

## 生命周期与响应

每个实际执行的 turn（根 run 或队列项，不含执行前路由拒绝）恰好输出一次 `agent_start`、一次 `agent_end` 和一次最终 `response`，关联该 turn 的 request id 和 batch run id。工具事件实时发出。

**只有整批已接受队列耗尽后**，才输出一次 `agent_settled`，关联根 run 的 request id。未使用队列时，顺序保持为：

```text
agent_start → tool events → agent_end → response → agent_settled
```

默认模式使用队列的示例（控制响应和入队事件可交错；opt-in 注入请求只返回 recorded 及 receipt，见前节）：

```text
req-1:   agent_start
follow-1: turn_queued
steer-1:  turn_queued
req-1:   agent_end → response
steer-1:  agent_start → agent_end → response
follow-1: agent_start → agent_end → response
req-1:   agent_settled
```

因此 `agent_end` 和 run response **不表示宿主空闲**。最终 response 与 settled 之间仍可接受入队请求；队列选择、上下文更换与 settled 共用一把宿主锁，避免遗漏边界输入。收到 settled 后才能发下一批 `run`。

事件统一包含 `type: "event"`、`version: 1`、`request_id` 和 `run_id`：

```json
{"type":"event","request_id":"req-1","run_id":"run-1","version":1,"event":{"event":"agent_end","ok":false}}
```

Provider retry 不增加 turn 生命周期；compaction 在对应 turn 的 end 之前完成，不能触发整批提前 settled。默认模式仍不输出文本进度，显式 `--stream-events` 见下节；retry/compaction 事件尚未映射到 wire，内部操作仍由 runtime/provider 完成。

成功 turn 的 `result` 包含 `message`、`iterations`。provider 错误或当前 turn 取消后，CLI 仍继续消费已接受的队列。

## 可选实时文本进度

`toy jsonl --stream-events` 输出 Runtime 文本增量及 turn 边界；可与 `--session-store` 组合，单独开启不改变 session_id 的 metadata 语义或最终 result 形状。旧客户端不加 flag 时事件序列不变，新增事件仍在 `version: 1` envelope 内按显式扩展使用。

```json
{"type":"event","request_id":"req-1","run_id":"run-1","version":1,"event":{"event":"turn_start"}}
{"type":"event","request_id":"req-1","run_id":"run-1","version":1,"event":{"event":"text_delta","delta":"你好"}}
{"type":"event","request_id":"req-1","run_id":"run-1","version":1,"event":{"event":"turn_end"}}
```

- CLI/GUI 的真实 SSE provider 在收到文本时经共享 Runtime 回调立即发出，不等待完整 HTTP 响应；每个 fragment 只发一次，不在完成时再发合并全文。旧 ApiClient 实现通过默认适配器仍可运行，但默认适配器本身只有 buffered replay，不保证实时。
- `delta` 仅携带本次 assistant 文本片段，没有累计 partial snapshot；不额外发布 thinking 或完整工具输入/输出。JSON 编码转义内嵌换行，按 **LF** 分帧；U+2028/U+2029 是字符串内容，不是 JSONL 分隔符。
- `turn_start`/`turn_end` 遵循 Toy 现有 Runtime 定义：一个根/queued `run_turn`，可能含多次模型/工具 iteration，不是 Pi 的单次 assistant iteration。`turn_end` 只在 Runtime 成功返回时发出，发生在磁盘保存前，**不能代表成功保存或空闲**；错误/取消可能没有它，仍以宿主 `agent_end`、最终 response 和整批 `agent_settled` 收尾。保存失败即使有 `turn_end` 也返回失败。
- queued turn 的文本关联其自身 request_id 和同一 batch run_id；根路由拒绝和未执行的队列项没有 turn/text 事件，原有 cancel/interrupt 和每请求唯一 response 契约不变。
- 增量是**临时展示预览**，流式错误/取消可留下已显示但未写入 canonical 的文本；最终 response 的 `message` 是最后一条完整 assistant 文本。此扩展没有 message/block id 或完整 `message_end`，不能把一个 run 的所有 delta 拼成 canonical assistant 消息，更不能用它恢复 Session Tree；完整历史只读 API 留待后续设计。GUI 最终状态仍取自 canonical worker，可能覆盖预览。
- 客户端须持续读取 stdout，不能只等待 response 而不消费进度；阻塞的 stdout 会施加背压。控制 reader 独立不等于任意阻塞输出下的无限响应能力。

## Cancel 与 interrupt

- `cancel`：只取消控制请求被处理时的当前 turn，**保留队列**。后续 queued turn 获得新的 RunContext cancellation token，不继承已取消状态。
- `interrupt`：取消当前 turn，清空待处理队列；为每个被丢弃请求发送 `error.code: "interrupted"` 的最终 response。被丢弃项没有 start/end。到 settled 之前拒绝新入队，返回 `run_interrupting`。
- cancel 成功 response 的 `result` 为 `{"cancel_requested": true}`；interrupt 另有 `"queue_cleared": true`。这只表示已接受控制请求，不表示运行已收尾；仍须等待根 run 的 settled。
- 主动取消通常使当前 turn 返回 `ok: false`、`error.code: "cancelled"`。控制请求不会撤销已发出的最终 response；转入下一 queued turn 后的 cancel 作用于那个 turn。
- 匹配同一 batch 的重复 interrupt 是幂等清理；无匹配活动 run 返回 `cancel_not_active`。
- 若取消发生在一组模型工具调用之间，runtime 为尚未执行的 tool_use 补齐错误 tool_result 和取消诊断，不执行跳过的工具，避免下一轮上下文留下不成对的工具调用。

## 错误码

失败 response 包含结构化 `error.code` 和 `error.message`：

| code | 含义 |
| --- | --- |
| `cancel_not_active` | cancel/interrupt 没有匹配的活动 run |
| `run_not_active` | steering/follow_up 没有匹配的活动 batch |
| `run_active` | 前一批尚未 settled，不接受新的根 run |
| `run_interrupting` | batch 正在 interrupt 收尾，不再接受队列输入 |
| `queue_full` | 64 个待处理 turn 的容量已用尽；inner 模式包含 transferred 未结算输入 |
| `interrupted` | 已接受的 queued turn 被 interrupt 丢弃 |
| `input_error` | 已接受的 queued turn 因 stdin 错误或非法 JSON 被丢弃 |
| `unsupported_message` | 输入不能是宿主输出的 event/response |
| `cancelled` | 当前 turn 的 RunContext 收到主动取消 |
| `timed_out` | RunContext deadline 到期（当前 wire 请求尚不提供 run deadline 字段） |
| `agent_error` | provider 或 Agent Loop 失败 |
| `invalid_session_id` | 显式磁盘路由 ID 未通过共享托管命名校验 |
| `session_not_found` | 请求的托管会话不存在，不自动创建 |
| `session_restore_failed` | 权威树/上下文/Runtime 配置恢复失败 |
| `session_save_failed` | turn 保存失败，或切换前无法保存当前 canonical 状态 |

## 权限、超时与关闭

- JSONL 不进行交互式权限批准，不读取批准输入、不显示人类提示。需要升级权限且无批准通道时由 runtime policy 拒绝；不会自动放宽权限。
- bash 工具的 `timeout` 单位为毫秒；工具 timeout 和 RunContext deadline 都产生 `tool_end.timed_out: true`，不误报为主动取消。工具 timeout 本身不必终止 turn，模型仍可消费错误并继续回答。
- context-aware bash 的 stdin 使用 null，不继承协议 stdin；Unix 终止进程组。Windows 使用拥有的 Job Object：suspended 创建、分配后才恢复，保留无窗口标志；分配/恢复失败返回错误，不回退 `taskkill` 或缓存 PID。取消按 job 终止，root 已退出也不丢失后代所有权；关闭 job 后等待真实 pipe EOF，而非 abort Windows blocking reader。正常前台结束同样关闭 job，清理不持有输出管道的后台后代。
- Windows Job Object 不是 sandbox：不承诺清理通过外部服务/broker 启动的非成员进程或撤销已发生副作用；Unix 主动脱离进程组同样超出保证。legacy `execute_bash`（包含显式 background）及 MCP server 生命周期不在本切片范围。
- 旧 Windows deadline 曾复现约 300 秒 runtime drop；当前由 job 所有权与真实 reader 收尾修复，不使用 shutdown timeout 掩盖未完成 IO。`TOY_PROCESS_TRACE=1` 可开启内容无关的 stderr JSON 诊断，默认关闭、不改变 stdout 协议；失败证据、实现边界和回归验证见 [PROCESS_DIAGNOSTICS.md](PROCESS_DIAGNOSTICS.md)。
- stdin EOF：完成全部已接受队列，再正常退出；EOF 不隐式取消。若需取消整批后关闭，应先发送 interrupt。
- malformed JSON 或 stdin I/O 错误：取消活动 RunContext，丢弃队列并回复 `input_error`，诊断写 stderr，非零退出。不把损坏输入回显到 stdout，不继续执行未开始的 queued turn。

## 验证和剩余计划

`rust/crates/toy-cli/tests/jsonl.rs` 使用真实 CLI 子进程和本地 HTTP mock，不依赖远程 API、开发者固定路径或真实凭据。
覆盖 HTTP headers/SSE/retry 期间取消、取消后复用、错误 id、并发拒绝、真实 bash/子进程取消、工具超时区分、权限拒绝、provider 失败、malformed input、EOF 和空行；队列测试额外覆盖优先级/FIFO、共享上下文、整批 settled、取消后 fresh token、interrupt 丢弃响应、容量限制、retry 后继续，以及工具取消后的完整 tool_result 和无延迟副作用。

runtime 单测覆盖 typed queue 的 metadata/interrupt、队列 compaction 与 settled 顺序，以及多工具取消后的会话完整性。同步 `run_turn_with_queue` 在成功时只发一次整批 settled；错误时保留 pending queue 交给宿主决定恢复或丢弃，不冒充已空闲。JSONL 宿主负责为每个已接受请求完成响应和最终 settlement。

额外 5 项 session 路由黑盒测试覆盖完整 typed revision/未选分支/archive/150KB 工具输出、跨会话与省略 ID、tree-only、未知/非法/坏树拒绝、默认模式兼容、失败保存阻止切换、陈旧磁盘和 Windows 大小写/Unix 符号链接别名、队列取消及来源别名变化。宿主单测验证路由拒绝时所有已接受请求恰好一个最终响应且不伪造 turn 事件。

新增 4 项流式黑盒测试验证完整响应之前的逐行 flush（服务端等待客户端收到首 fragment 才继续）、Unicode/内嵌换行与 thinking 隔离、取消预览不写树/不传入后续请求、queued request 关联、独立开启及与 session-store 组合、默认模式原样序列。Runtime 另有 3 项回调时序/兼容/错误与取消树完整性测试，GUI 有 2 项真实 loopback SSE 成功/取消测试，不需要窗口或真实凭据。

新增 3 项只读查询黑盒测试覆盖四种 flag 组合的真实能力、空闲查询不写盘/不请求 provider、不选路、活动 provider 停顿期间响应、队列与取消后 fresh token、真实托管 ID、预览隔离、陈旧线性导出与完整树/archive、失败保存后内存检查点及路由拒绝保持状态。宿主阶段/容量单测及保存前后观察失败注入回归补充 saving/finishing 和 canonical 收尾验证；无需外网、真实凭据或窗口。

新增 7 项 inner-steering 黑盒测试覆盖三 flag 八组合、text-only/FIFO、完整真实多工具结果后注入、当前 follow-up owner 关联、cancel/interrupt 移交后收尾、provider/树已提交但导出失败、malformed abort 和 EOF drain。10 项调度单测及 1 项保存/输出观察失败测试覆盖 64 queue+transferred、128 查询、重复 ID 不覆盖账本、迟到/未 poll 独立执行、冻结后取消一致性、独立输入锁与锁中毒；Runtime 原 9 项 steering 测试继续覆盖预算与验证顺序。

下一步排序及 Pi 的已核验差异见 [PI_COMPARISON.md](PI_COMPARISON.md)。JSONL opt-in 已按 [宿主 steering 契约](STEERING_HOST_CONTRACT.md) 接入，GUI/交互 CLI 尚待实施。完整历史/增量游标 API、完整 message/block 事件、wire 会话管理/项目定位、跨进程 writer 保护、wire run deadline 和外部 Extension 生命周期仍独立跟踪。

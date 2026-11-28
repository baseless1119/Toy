# 内循环 steering：宿主契约

> 状态：**JSONL 显式 opt-in、GUI 队列与交互 CLI 单 stdin／批准仲裁均已实施**（2026-11-12）。Runtime 内核入口在 `5be7fdf` 落地；`toy jsonl --inner-steering` 已实现以下 wire/容量/保存契约，默认 JSONL 仍按完整 run_turn 调度。GUI 与 REPL 复用相同 Runtime 边界与取消／停止含义，分别使用 UI 收据和终端文本 notice，不是 JSONL wire 或 Pi RPC 兼容适配。
>
> 目标：由宿主调度输入、Runtime 执行唯一 Agent Loop，在不改变默认协议的前提下支持运行中 steering。不是 Pi RPC 逐字段兼容，也不新增权限、任意路径、外部扩展执行或 writer 保证。

## 1. 产品选择与实施前置

用户已确认以下三项；JSONL 的开关与收据、GUI 队列／停止行为均已实现：

| 选择 | 确认约定 | 兼容性边界 |
| --- | --- | --- |
| JSONL 开启方式 | 新增显式 `--inner-steering`，默认关闭 | 不带 flag 的事件、响应、队列和查询形状不变；与 session-store/stream-events 独立组合，重复/未知 flag 仍拒绝 |
| 已注入请求的成功结果 | 返回 incorporation receipt，不承诺它有独立 assistant answer | 每请求仍只有一个最终 response；不是收到请求就发成功 response，也不是把 owner 的完整回答复制给每条 steering |
| GUI 停止含义 | 新队列模式下“停止”使用 interrupt；另提供“仅取消当前” | 前者清未消费队列，后者保队列；不能让用户点击停止后又悄悄继续 follow-up |

CLI busy 输入的具体快捷键、GUI 按钮布局不是本契约的完成项。接入前先提供显式 steering/follow-up 操作，避免把普通输入、控制命令和权限批准混为一谈。

## 2. 核验依据与不变量

当前代码：

- `rust/crates/toy-cli/src/jsonl.rs` / `jsonl/steering.rs`：一个 active batch，独立 stdin reader，`TurnQueue<PendingTurn>` 及独立短锁移交账本，默认 64 pending、opt-in 64 queue+transferred，cancel 保队列，interrupt 清队列，advance 为下一独立 turn 创建 fresh context。
- `rust/crates/toy-cli/src/protocol_turn.rs`：Runtime 后发布 recorded 并保存 canonical 状态，保存错误优先于取消/执行错误；观察/输出失败不得跳过保存。
- `rust/crates/runtime/src/conversation.rs::run_turn_in_batch_with_steering`：完整 assistant/tool iteration 及自动验证后最多取一条；观察到取消或没有下一模型预算时不取；返回 Some 后立即追加真实 user 消息。
- `rust/crates/toy-gui/src/worker.rs` / `worker/queue.rs` / `app.rs` / `batch_ui.rs`：每 canonical 会话一个 worker/Runtime，短锁控制 queue+transferred；每 owner 保存及冻结后发布整组 `OwnerFinished`，最终一次 `AgentSettled`／完整 `SessionFinished`。停止不能提前丢 receiver。
- `rust/crates/toy-cli/src/repl.rs` / `repl/{reader,control,approval,batch}.rs`：LineEditor 在唯一输入线程，Runtime 在主线程；普通回合与辅助 slash Runtime 共用批准 ID／专用回复通道，没有第二 stdin reader。

必须保留：

1. Runtime/canonical tree 是唯一历史来源，不从 preview/UI/receipt 拼历史或工具 ID。
2. 每个已接受的输入请求在健康传输、普通执行收尾下恰好一个最终 response；queued/recorded 是事件，不是第二个 response。
3. 不为注入输入伪造 AgentStart/TurnStart/AgentEnd，不重复运行已移交 prompt。
4. 不在一组 tool_use/tool_result 中间注入，不执行被取消而跳过的工具。
5. 只有全部已接受输入结算且队列为空后才发一次 AgentSettled；TurnEnd/AgentEnd/receipt 都不等于 settled。

## 3. 身份与状态机

三个身份必须分开：

- **batch root request**：最初 run 的 request_id，最终 AgentSettled 使用它。
- **owner request**：当前真正执行 Runtime run_turn 的请求；可能是根 run，也可能是后来独立执行的 steering/follow-up。
- **injected request**：被此 owner 的 Runtime 回调取走的 steering。

例如 A 开始 batch，随后 follow-up B 独立执行，steering C 注入 B：C 的 owner 是 **B，不是 A**。各请求保留自己的 request_id，共享 batch run_id；查询 run_id 的 correlation-only 语义不变。客户端应使用不混淆的 request_id；宿主按接受项保存账本，不能用 request_id 覆盖/合并输入而漏结算。本方案不引入持久化去重账本或幂等重试保证。

```text
accepted/queued ──被选为独立 turn──> executing owner ──保存/冻结结果──> finalized
       │
       └──Runtime poll 移交──> transferred ──Runtime 返回──> recorded
                                                            │
                                                     保存/冻结结果
                                                            │
                                                        finalized
```

- `transferred` 是宿主内存中“已从队列移交”的事实，不冒充 Runtime 实时历史，也不代表 provider 已看到输入。
- 回调返回 Some 与 Runtime 下一行追加 canonical 输入之间有观察窗口；运行中查询只能报告 transferred，不能提前声称 recorded。
- 普通成功/错误返回后，按现有内核契约，每条已移交输入都已入 canonical 树。此时才能发布 recorded 事件；不以字符串匹配历史验证，不回滚或重新排队这些输入。
- panic、强杀、断电不在普通收尾保证内；未消费输入仍留队，不得因为结束一个 owner 而整批丢弃。

## 4. 消费、容量和迟到输入

- FIFO 每 iteration 一条；只取 steering，follow-up 永远等待独立 turn。
- 注入共享 owner 的 RunContext、取消 token/deadline、权限策略/prompter、iteration 预算；不能为每条注入输入自动清除取消或重置预算。
- **容量按 `queued + transferred-but-not-finalized <= 64` 计算**，不含当前 owner。移交不释放名额，最终结算才释放；被提升为下一 owner 的队列项不再占此名额。只看 queue.len 会让尚未回复的注入请求绕过容量限制。
- 没有下一模型预算、最后一次 poll 后才到达、saving/finishing 时才到达的 steering，仍留队，之后可作为独立 turn 执行并获得普通 execution response。不得丢掉，也不得承诺所有 steering 都一定注入当前 turn。
- 路由仍仅在 root 边界进行；所有 queued/injected 输入绑定已选 Runtime。坏树/未知 managed ID 拒绝仍拒绝整个 accepted batch，不假发生命周期。

## 5. JSONL wire 结果

以下仅用于 `--inner-steering` 模式；默认模式不变。

### 5.1 接受

继续使用现有 `turn_queued` 事件确认入队。不增加 accepted 成功 response。

### 5.2 记录确认

Runtime 调用正常返回（包含 Result::Err）后、最终响应前，按消费 FIFO 发一次：

```json
{"type":"event","request_id":"C","run_id":"batch-1","version":1,"event":{"event":"steering_recorded","owner_request_id":"B"}}
```

这表示输入已记录到该 owner 的 canonical **内存历史**，不是保存确认、provider 已处理或独立 assistant 消息结束。允许延迟到整个 owner 的 Runtime 调用返回；首片不承诺实时 recorded 事件。它不依赖 stream-events，因为它是请求归属信息，不是文本预览。

所有 TextDelta/工具/TurnStart/TurnEnd/AgentEnd 仍归 owner B，不复制给 C。不新增 message/block ID，也不允许客户端将该事件与 preview 拼成 canonical history。

新增公共 ProtocolEvent 成员会要求外部 Rust 穷尽 match 适配；wire 只在新模式开启时增加事件，协议版本仍为现有 v1 包络。该源码兼容性影响必须在实施说明中列出。

### 5.3 最终成功

owner 保留原 execution response（message、iterations，以及 session-store 开启时的真实 session_id）。已注入 C 返回：

```json
{"type":"response","request_id":"C","run_id":"batch-1","ok":true,"result":{"disposition":"incorporated","owner_request_id":"B"},"error":null}
```

session-store 开启时 receipt 同样附加真实 session_id，来源为已选 handle，不能用任意 RunContext metadata 冒充。未注入、后来独立执行的 C 使用原 execution response，不发 incorporation receipt。

receipt 成功仅表示“已记录输入，owner 执行未失败/取消，普通 canonical 保存返回成功”，不证明模型服从输入、工具全部成功或断电 durability。C 没有专属回答，最终回答从 owner 的执行结果取得；如果需要每条请求独立回答，应使用 follow-up。

### 5.4 最终失败

已注入 C 使用标准 `ok:false/result:null/error` 响应，不同时塞入成功 receipt：

- canonical 保存失败：`session_save_failed`。
- 否则 owner 的取消/超时：`cancelled` / `timed_out`。
- 否则 Runtime 失败：`agent_error`。

已注入请求不按单个 iteration 提前宣告成功；即使某条输入已产生中间回答，owner 后续失败也使其 receipt 失败，不能承诺独立完成。归属通过先前 steering_recorded 事件获知。失败不撤销已记录输入；树已提交而线性导出失败仍可能存在，不能把错误当作可安全重新提交 prompt 的证明。

未消费而被 interrupt 丢弃的请求仍使用 `interrupted`，不发 steering_recorded。输入解析失败保留现有 abort 行为：未消费项用 input_error，当前执行取消并尝试保存。

## 6. 收尾、控制竞争和保存

JSONL 当前普通收尾顺序：

1. Runtime 返回；发布当前 owner 的 recorded 事件（如输出失败，只记录错误，不提前跳过保存）。
2. 发布 before_save checkpoint，尝试 canonical 保存，再发布 after_save checkpoint；任何观察失败仍必须尝试保存。
3. 在宿主调度锁下冻结 owner 的最终 outcome：保存失败 > 当时取消/超时 > Runtime 失败 > 成功。
4. 同一冻结结果输出 owner 的 AgentEnd、owner response、所有 injected response（FIFO），随后退休其移交账本。
5. 继续调度剩余队列，或在完整 Runtime settlement 后发一次 batch-root AgentSettled。

步骤 3–4 必须对 controls/advance 是一个有界 completion 临界区，不能在 owner 已回成功后，因随后 cancel 而把同组 C 改判取消。冻结后的控制不能追溯修改已冻结结果；interrupt 仍可清除尚未执行的队列项。实现须避免在末端重复读取 cancellation 而拼出矛盾终态。

- poll 只通过独立 `Arc<Mutex<Inputs>>` 短锁进行队列/移交账本操作，不借用可能被 stdout/查询占用的宿主调度锁，不等输入，不做 I/O。短锁不覆盖协议输出、provider/tools/save。enqueue 在宿主调度锁下先入短锁队列再发 queued；即使 poll 已取走，recorded 仍须等宿主锁，故 queued 先于 recorded。锁中毒上报 `JSONL input lock poisoned` 并取消；仍尝试 canonical 保存，不把中毒当作暂时没输入。
- completion 锁不得覆盖 provider/tools/save。stdout 仍有既有背压限制：客户端须持续消费输出，慢/坏管道可以阻塞所有协议输出，不承诺控制实时性。
- cancel 在冻结前取消当前 owner 和它已移交的输入，保留未消费队列；后续独立 turn 必须 fresh token。
- interrupt 在冻结前同样取消当前 owner，并结算丢弃未消费队列；已移交输入不能伪装成未执行丢弃，须先保存再按 owner 失败结算。
- 输出损坏、连接丢失时，无法保证客户端收到所有最终响应；不得因此重跑输入或跳过 canonical 保存。EOF 仍 drain accepted work，畸形输入仍 abort。
- 本方案没有持久化请求账本、重启续跑、exactly-once execution、多 writer、双文件事务或 fsync/断电保证。

## 7. 查询与发现

仅新模式开启时扩展：

- capabilities：steering_boundary 为 `between_assistant_tool_iterations`，events 增加 steering_recorded；增加 max_outstanding_inputs=64 和 outstanding_scope=`queued_and_transferred_excluding_current_owner`，明确该额度不含当前 owner。
- state：pending_turns 仍是纯队列数；增加 transferred_inputs 和 unresolved_inputs（两者仅计宿主 metadata，后者是 queue + transferred，不含当前 owner）。

默认模式的 capabilities/state 形状不变。检查点继续是 checkpoint_only，last_turn_save 仍属于 owner 的实际保存尝试；不为每条 injected 请求伪造一次保存，不从 preview/磁盘补 history，不暴露 prompt/provider 配置。只读查询不消费队列、占名额或触发保存。

## 8. GUI 和交互 CLI 的复用边界

1. GUI 每个 canonical project/session 绑定独立输入队列；切换标签不重新路由后台输入。worker 保持 Runtime 所有权，UI 仅发输入/控制和显示投影。
2. 停止后保留 receiver，等待 canonical SessionFinished；队列清空不等于 worker 已结束。新独立 turn 只能基于完整 canonical 收尾继续，不能从卡片重建历史。
3. 取消、follow-up、退出时的 pending/save_error 必须进入同一生命周期。注入不解除运行中同会话编辑/删除/分支/模型修改限制。
4. CLI 只能有一个 terminal/stdin 所有者。权限批准经显式请求/回复仲裁，不能让第二个 read_line 抢走批准文本，也不能把批准输入当作 steering。本地命令工具 stdin 继续为 null；MCP 等独立协议管道不得接入用户 terminal/stdin，JSONL 仍没有交互批准通道。
5. 不另写模型/工具 loop；宿主只排队、交互与保存。不能为了异步输入从旧线性导出重建 Runtime、丢弃完整树或扩大权限。

### 8.1 GUI 已实施的 UI 投影与失败边界

- 运行中 Enter／发送沿用明确的 Steering／Follow-up 选择；注入没有独立生命周期或专属回答。未 poll／末次 poll 后／保存期间到达的 steering 留队，之后独立执行。所有输入使用批次创建时的配置和权限，不用设置变更重建 Runtime。
- `TurnControl` 只短锁保护接受、移交、取消／interrupt、冻结和 advance；provider、工具、保存和 UI channel 输出均不持锁。queued+transferred 共 64；发出冻结终态组后才退休移交账本。独立 owner 提升后安装 fresh token；provider、非 bash 工具和批准等待使用当前 owner，而非已取消根轮的 token。
- Runtime 返回后按 FIFO 发布 `InputRecorded`；保存后在控制锁下冻结保存失败 > 当时取消 > Runtime 失败，再用一个 `OwnerFinished` 发布 owner 与已注入输入的共同结果和 canonical 检查点。冻结后控制只影响未消费工作／之后的 owner，不拆开已冻结整组。
- UI 只从 canonical 检查点／SessionFinished 更新历史；清除已被 canonical 覆盖的 live preview。仅取消当前保队列；停止／退出 interrupt 未消费项。保留 receiver 至最终状态，保存失败仍进入原有内存缓存／退出重试；后续 owner 若保存成功，会提交同一 Runtime 的累计 canonical 状态，但不会改写此前已冻结失败收据。
- 批准请求按项目／会话的专用 reply channel 排队，一次只显示一个；composer 文本不批准工具。停止／收尾拒绝该会话待批准请求，退出拒绝全部；不扩大权限、不改工具 stdin，也不移除 cwd 工具锁。
- 收据编号是批次内单调 ID（根 owner 为 0），不是 durable request ID。UI 仅保留当前运行或最近完成批次最多 128 条收据，优先退休已结束显示项，预览最多 512 字符；没有持久请求账本。worker 断开／中毒导致缺少可信终态时标“未知，核对 canonical，勿盲目重试”，不从展示猜测是否执行。
- 锁中毒 fail-closed 并取消当前 token；观察／UI channel 断开仍尝试 canonical 保存，不重放已移交输入，不继续执行未消费项。panic、强杀、断电、重启幂等、多 writer、双文件事务或持久输出投递均未保证；测试不等于实际窗口视觉验收。

### 8.2 交互 CLI 已实施的输入与批准仲裁

- 唯一 LineEditor 输入线程只处理终端、短锁控制和 Root／旧 slash／退出通道；主线程独占 LiveCli／Runtime。idle 文本启动批次，busy 普通文本为 follow-up；`/steer <text>`／`/follow-up <text>` 显式选型。pending 批准时普通文本拒绝，不把 bare y/yes 当批准或 steering；显式排队仍受工作状态及容量限制。
- 输入 ID／批准 ID 分别在本 REPL 进程内单调，checked 溢出拒绝；没有持久请求账本。64 queued+transferred 不含当前 owner，poll 不释放名额，输出冻结组后 advance 才退休。未 poll steering 独立回退，follow-up 也可成为当前 owner；下一独立 owner 使用 fresh token。
- Runtime 返回后给出 `[recorded <id> owner=<id>; not saved]`；即使 provider、控制或输出出错仍尝试 canonical 保存，再在短锁内冻结保存失败 > 当前取消 > Runtime 失败。一行 `[finished owner=… incorporated=[…] status=…]` 发布整组结果，incorporated 项不是独立回答／生命周期；输入线程只记录丢弃 ID，Runtime owner 统一发布 `[discarded <id>; not executed]`，所有终态之后才一次 `[settled]`，不让 reader 输出竞争把丢弃收据排在 settled 后。它们是人类文本 notice，不是稳定 RPC wire、历史或持久投递保证。
- `[settled]` 的发布顺序是：canonical 保存尝试及冻结结果 → 全部终态收据 → Runtime settled → 释放旧 batch 控制权 → 输出／flush notice。观察到 notice 后提交的输入必须能成为新 root；主循环不得在返回后再次 `finish_work`，以免清掉通知期间已经接受的新 root。`[finished owner=…]` 仅为 owner 结算，不是新批次的 idle 屏障。控制／输出失败仍 fail-closed，不重放未确认输入。
- `/cancel` 和 busy 空草稿 Ctrl+C 仅取消当前、保队列；`/stop` 清未消费项并拒绝到收尾；`/exit`／`/quit` interrupt 后等待保存。EOF 只停止接受新输入，drain 已接受项，同时拒绝当前及未来批准；idle Ctrl+C 退出，带草稿 Ctrl+C 只清草稿。输入线程异常退出 fail-closed，stdout／控制失败不重放已移交项，不继续未消费项；未确认输入为 unknown，核对 canonical 勿盲重试。
- 批准只认 `/approve <id>`／`/deny <id>` 精确匹配专用回复通道，等待检查当前 context 取消／deadline；取消／收尾撤销，旧 ID 不能授权下一 owner。辅助 `/bughunter` 等临时 Runtime 也使用这个 broker，临时消息不并入主 canonical。原权限策略不变：例如 read-only 写工具仍直接拒绝，不为了显示批准弹窗扩大权限；工具 stdin 仍 null。
- 旧配置／会话 slash 仅 idle 处理，busy 拒绝而非排入 prompt；未保存 Runtime 先重试 checkpoint，失败拒绝切换。`[command finished]` 表示命令及保存尝试结束，不保证保存成功；管道批量 slash 必须逐条等完成，不能将 REPL 当同步脚本。单次 prompt 和 JSONL 的旧批准／机器模式路径不改变。
- 保存失败且 REPL 继续运行时保留同一 Runtime，可由下一 owner 累计保存，旧失败组不改写；最后退出保存仍失败则返回错误，不承诺进程退出后恢复内存。stdout／terminal 背压仍可阻塞输出／输入反馈，异步输出可能与提示／草稿回显交错；测试不代表真实 TTY 视觉验收。panic／强杀／断电、多 writer、双文件事务/fsync、重启幂等或 exactly-once 继续不保证。

## 9. 实施顺序与验收矩阵

**第 1 节产品选择已确认；JSONL、GUI 与交互 CLI 已完成：**

1. 已完成 JSONL opt-in 适配、独立输入短锁和宿主内存账本、冻结终态组及确定性协议/调度测试，默认路径不变。
2. 已完成真实 loopback SSE 黑盒，验证模型/工具循环间的请求内容、canonical 保存、事件/响应关联；iteration 预算与自动验证边界继续由既有 Runtime 测试覆盖。
3. GUI 输入队列与交互 CLI 单 stdin／权限仲裁均已接入每 owner 保存／整组冻结和停止／退出语义，有 scripted 与真实 loopback SSE 回归，不在宿主各造 Agent Loop。
4. Skills 渐进披露/信任诊断；若出现多宿主共写需求，writer/CAS 立即前置。

| 验收项 | 必须证明 |
| --- | --- |
| 默认与 flags | 旧 wire 精确序列保留；三 flag 共 8 组合；重复/未知 flag 拒绝；新事件不依赖文本流开关 |
| owner 关联 | steering 注入根 run 和 queued follow-up 两种情况，后者关联当前 owner 而非 batch root |
| 工具与 canonical | 多 tool_use 全部有真实/跳过结果才注入；原工具 ID/大 payload/完整树保留；不拼 preview |
| 一条与迟到 | FIFO 每 iteration 一条；follow-up 不注入；预算不足/最后 poll 后/保存中到达仍执行独立 turn |
| 容量 | 64 个 queue+transferred 全占满后拒绝第 65 个；移交不释放名额；查询不占名额 |
| 取消竞争 | poll 前、移交中、provider 中、保存中、冻结前后；无重复消费/响应；未消费项 fresh token |
| interrupt | queued 项唯一 interrupted；已移交项记录/保存后按 owner 结算；拒绝到 settled |
| 失败 | provider 错误、取消、超时、树已提交但导出失败；receipt 不冒充独立回答或事务成功 |
| 冻结与背压 | owner/所有 injected 终态一致；controls 不穿插改变冻结结果；损坏 writer/检查点观察失败/锁中毒仍尝试保存，不重跑 |
| 生命周期 | 注入不伪造 start/end；全部最终响应后才能 settled；GUI 等 SessionFinished 才释放任务 |

验证无需真实外网、凭据或 GUI 窗口；使用 scripted provider、bounded loopback HTTP 和受控 writer/保存失败 fixture。不改既有调度/超时或放宽断言，不新增 skip/ignore/lint allow。按既有 Linux/Windows workspace tests、strict all-targets Clippy、fmt 门禁执行，并保留失败证据。

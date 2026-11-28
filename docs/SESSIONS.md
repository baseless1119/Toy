# Session Tree 与 Agent Runtime

## 范围与事实来源

`ConversationRuntime` 同时持有完整 `SessionTree` 和当前分支的线性 `Session` 投影。Agent Loop 追加的 user、assistant、tool result、verification feedback，以及错误/取消前已记录的消息，都会同步写入树。切换分支不会删除其他分支。

CLI/GUI 已采用完整树恢复、配置重建、上下文修改及树优先保存；GUI 的停止/退出等待 worker 返回 canonical 状态，不再用流式展示内容拼造工具历史。JSONL 默认 `session_id` 仍只作 metadata；显式 `jsonl --session-store` 才在固定项目中按既存托管 ID 恢复，省略 ID 继续当前会话，未知 ID 拒绝、不隐式创建，详见 [JSONL.md](JSONL.md)。Feishu 已采用完整树恢复、唯一 worker 路由及树优先 checkpoint；详细配置和失败边界见 [FEISHU.md](FEISHU.md)。

## 宿主 API

- `session_tree()`：只读访问完整历史、active entry 和 branch metadata。
- `resume_session_tree(tree)`：先还原投影、校验工具配对，再原子替换内存状态；失败保留原 session/tree/usage。provider、tools、permissions、hooks、extensions 和 system prompt 不被磁盘状态替换。
- `fork_session_tree(entry_id)`：在同一会话树内选择分支点；之后的 turn 从该节点追加。未知节点、缺少无损 payload 或未完成的工具交换均拒绝切换。完整 tool-use/tool-result 交换结束后可以作为分支点。
- `apply_compaction(config)`：应用实际压缩，并追加带投影增量的 compaction entry。原来的 `compact(config)` 仍是非修改式预览。
- `replace_active_messages(messages)`：验证目标工具交换后修改当前消息投影，返回 typed `ContextRevision` entry ID；内容完全相同返回 `None` 且不改 usage。保留 archive、metadata、宿主配置和原始 entry；非法修改不改变 session/tree/usage。用于宿主编辑、删除、截断和重新生成，不应从修改后的线性 Session 重建树。
- `record_model_change(model)`：只记录宿主已选择的 model metadata，**不重配 provider**。`active_model()` 返回当前分支最后一个 model marker；宿主不得仅因读取磁盘 marker 就自动加载 provider、凭据或扩展。
- `append_system_event(text)`：显式添加真实 system message，进入当前模型上下文；不是仅供日志展示的事件。宿主仅应传入可信指令。
- `save_session_state(project_root, id)`：树优先保存，再生成兼容线性导出；成功后同步内存 metadata。
- `save_session_state_to_path(path)`：Runtime 的显式外部路径保存，使用相同的树优先顺序，失败不部分安装内存状态。

离线/GUI 编辑器也可直接使用 `SessionTree::{replace_active_messages, apply_compaction, update_metadata}`。前两者共享 Runtime 的工具交换验证及 typed delta；返回新投影供展示，不要求构造 provider，不从线性消息重建原树。持有 `ConversationRuntime` 时仍使用它的入口同步 usage tracker。

典型宿主流程（省略 provider/tool 构造）：

```rust
let (_, tree) = runtime::load_session_state(project_root, session_id)?;
agent.resume_session_tree(tree)?;
// RunContext 的 session/run ID、cwd 和队列归属仍由宿主显式设置。
agent.run_turn_with_context_events(input, prompter, &context, sink)?;
agent.save_session_state(project_root, session_id)?;

let branches = agent.session_tree().branches();
// 将 branches 展示给用户，由宿主得到 selected_entry_id。
agent.fork_session_tree(selected_entry_id)?;
```

`branches()` 按 entry ID 稳定排序，返回 leaf 和当前选中的内部节点；每项含 `entry_id`、直接 `parent_id`、`is_active`。它不是按更新时间排序的命名分支列表，也不包含 branch summary。宿主应显示选项并显式选择，不应自动选择数组第一项。

宿主若重建 Runtime，必须保留并重新安装完整树；只把 `session().clone()` 或 `into_session()` 传入新 Runtime 会有意丢弃未选分支和树内压缩前历史。安装恢复状态时不触发 AgentEvent；后续 turn 仍走同一个 Agent Loop、权限和扩展链。

## CLI/GUI 宿主行为

- CLI 交互式 `/resume`、`/session switch`、model/permission 切换、内部 prompt/JSON 输出 Runtime 重建均传递完整树；model marker 只记录显式宿主选择，不凭磁盘 marker 自动加载 provider。离线 `--resume <path> /compact`、`/clear --confirm` 以 clone candidate 修改并保存，成功后才安装。`/bughunter`、`/ultraplan` 等辅助命令仍使用临时 Runtime：本切片保留其完整输入树，不改变生成消息不并入主会话的既有语义。
- 错误/取消也保存 Runtime 已记录的状态；单次 JSON 模式先安装、保存 Runtime，再传播运行错误。JSONL 保存失败返回 `session_save_failed`，最终 response 和宿主 `agent_end.ok` 不报告成功，stdout 仍只有协议 JSON。磁盘路由需显式开启 `--session-store`；切换前保存当前 Runtime，失败不能借切换丢弃状态。
- GUI 的 `Session` 仅作投影；worker 接收完整树，真实运行结束后尝试保存并发送 `SessionFinished { tree, error, save_error }`。初始化失败也返回原 canonical 树及保存结果。`AgentError`/`AgentEnd` 不能提前释放任务；接收最终状态后才能移除。
- 停止只设置取消信号、拒绝对应权限等待，保留 receiver 和任务直至收尾。同会话仍禁止编辑、重命名、删除和再次发送；其他会话可以继续。项目根目录规范化后，与 session ID 共同作为任务/缓存身份；权限弹窗显示来源项目和会话。
- GUI 保存失败按 `(project_root, session_id)` 保留完整内存树，列表/重新选择优先显示它，包括从未成功落盘的会话。后续 worker 成功保存会清除同 key 的旧失败缓存，避免旧状态在退出时覆盖新状态。编辑、删除、重新生成、压缩和 rename 均保留原树历史，不谎报保存成功。
- 真正退出（区别于关闭至托盘）取消所有项目任务并继续轮询，等待全部 canonical 收尾后重试失败缓存；仍失败则取消正常退出并保留内存，修复路径后再次退出可重试。强杀、断电、worker panic 不在保存保证内。worker 断连时不从 UI 拼造历史，保留最后已知状态、明确报告缺失最终状态，并取消当次待退出请求。
- 新建子会话只复制完整 typed 前缀和对应 archive，父树保持不变；不复制父树所有未选分支，也不把半个工具调用剥成文本。编辑/删除不是安全擦除。UI 流式显示上限不改变 Runtime 已记录的 canonical 内容；工具执行器自身的输出上限和 artifact 策略没有在此处取消。

## 保存 I/O 故障取证（显式启用）

仅设置 **`TOY_SESSION_TRACE=1`** 时，canonical session store 的文件系统失败才向
stderr 写单行 JSON；未设置、`0`、`true` 或带空格的值均不启用。成功保存没有 trace。
不会向 JSONL stdout 添加事件，也不修改 `session_save_failed` 或 `SessionError::Io`
中的原生错误、`kind()`／`raw_os_error()`。

Linux 可在可信的临时测试项目中运行（凭据仍按原配置提供，不写进命令）：

```sh
TOY_SESSION_TRACE=1 toy --permission-mode read-only jsonl --session-store 2>session-io.log
```

Windows PowerShell 可用子 shell，避免改变当前 PowerShell 的环境：

```powershell
cmd /d /c 'set "TOY_SESSION_TRACE=1" && toy --permission-mode read-only jsonl --session-store 2>session-io.log'
```

取证记录 `type=session_io_failure`，含 `stage`、写入进程 `pid`、`destination`、
`temporary_file`、`io_kind`、`os_code` 和原生错误描述 `error`。阶段分别为：

| stage | 失败操作 |
| --- | --- |
| `create_parent` | 创建 destination 的父目录；temporary_file 为 null。 |
| `write_temp` | 写入临时文件；不代表已替换 checkpoint。 |
| `replace` | 原生 rename／目标是目录的原有拒绝检查。 |
| `cleanup_temp` | 替换失败后的原有临时文件清理；不能覆盖最先的 replace 错误。 |

路径各至多 512 个 Unicode 字符，错误描述至多 256 个；对应 `*_truncated` 标记说明
截断，非 UTF-8 路径使用有损显示。固定阶段的记录小于 16 KiB，控制字符通过 JSON 转义。
只观察这三个 store 写入入口；load、序列化校验和 legacy `Session::save_to_path` 不在此
I/O trace 范围。目标树文件与兼容导出的路径可区分，但这不是跨文件提交日志。

**隐私和边界：**此事件不读取／记录会话正文、工具参数、环境或凭据，但文件路径会透露
本机信息；stderr 文件还可能包含其他诊断，分享前必须检查脱敏。pid 是写入者，不是已识别
的持锁者。诊断写失败被忽略，原保存错误仍返回；记录大小有界不意味着 stderr 写入时间
有界，有背压时先重定向到本机日志文件。GUI／Feishu 需在启动时设置环境并实际捕获其 stderr，
不声称它们已有 trace 面板或租户取证集成。

没有新增重试、锁绕过、fsync、额外删除或双文件事务。trace／preview／收据不能恢复历史，
更不能证明 `89d2e98` 或后续缺少底层 I/O 的旧失败根因；真正调查还需操作系统文件／句柄跟踪。

## Feishu 宿主行为

- 固定 canonical 项目根；唯一 FIFO worker 独占 chat→session 映射及失败树缓存，`/new` 和普通输入均由该 worker 顺序执行，不在网络回调中切换路由。
- `load_session_state` 仅在树缺失时迁移旧线性历史；坏树／坏映射／既有 ID 缺失不隐式新建。构建 Runtime 后 `resume_session_tree`，完整保留分支、archive、typed compaction／revision；磁盘 model marker 不授权 provider。
- candidate 树及兼容导出先保存，再写映射并安装；`/new` 先成功重试旧失败 checkpoint。映射失败可能留下未绑定文件，但不安装 candidate 或报告新建成功。
- turn 返回完整树后还需 join 线程完成清理，成功／Runtime 错误均先保存再回复。保存失败优先报告并保留内存树，下次同 chat 从该树继续；其他 chat 不替换该缓存。没有持久输入账本、用户取消入口、退出 drain 或 panic／强杀保存保证。
- 飞书回复发送失败不重新运行 provider、不从发送文本或进度日志恢复历史。Runtime cancellation checkpoint 已测试，但不是宿主已支持活动取消的承诺。详见 [FEISHU.md](FEISHU.md)。

## 无损投影与 compaction

旧的 `SessionEntry.content` 是展示文本，不能可靠还原工具调用。新树除展示内容外，还保存现有 canonical message JSON 字符串，完整保留 role、content blocks、tool ID/name/input/result/error 和 usage。

- `restore_session()` 返回实际 provider 上下文和该分支的 archive。
- `project_active_branch()` 保留为旧的**展示历史投影**；它不保留结构化工具数据，并包含已被压缩替代的历史消息，不可拿它拼接 provider 请求。
- compaction 保存 removed count、summary message 和 archive record 的增量，而不是为每条消息复制完整 session 快照。恢复按分支顺序移动原消息到 archive、插入 summary，并保留最近消息。
- 多次 compaction 不删除原树 entry。切回压缩前节点，得到压缩前上下文；切回压缩后节点，得到 summary + 最近消息及相应 archive。
- usage 从当前分支的 archive + active messages 重建，避免 resume 后漏算已压缩消息的费用；这不是跨分支总账或进程级累计指标。
- 低层 `SessionTree::record_compaction` 仍只是兼容的标记入口，不会自行应用压缩；实际压缩应调用 Runtime API。

普通消息/compaction 树使用 `format_version = 1`；首次上下文修改升级为 `format_version = 2`，增加 `context_revisions`，后续追加或切分支不降级。新 reader 支持 0/1/2；旧 reader 不支持 version 2，拒绝恢复，不应回退线性导出。公开 `SessionEntryKind` 新增 `ContextRevision`，外部穷尽匹配需适配。未知版本拒绝执行恢复。默认旧展示树可以没有版本字段。JSON 字符串 payload 复用现有线性 codec，不另改工具/usage 的 wire 格式。树并非加密存储或内容脱敏日志，仍包含用户文本、工具参数和输出；也不是 append-only journal，历史增长与写入成本仍需后续优化。

## 编辑、删除与重新生成

上下文修改保存 `start`、`removed_message_count` 和 canonical `inserted_messages` 的 splice 增量；最大公共前缀和后缀不会重复保存。编辑一条居中的文本消息通常只存一条替换消息，删除只存位置/数量，不保存全 session 快照。相邻修改之间未变化的片段可能在同一个 splice 中重复保存；这不是最小多段 diff 或独立编辑日志。

修改 entry 以原 tip 为 parent，恢复时按顺序应用，因此原消息、工具参数和结果仍可审计；记住旧 tip ID 后可用 `fork_session_tree(old_tip)` 恢复修改前上下文。旧 tip 可能成为内部节点，`branches()` 不会把它自动当作命名分支列出。`project_active_branch()` 仍仅用于历史展示，会包含被修改取代的旧文本，不反映有效上下文。

宿主先基于 `session().messages` 构造修改目标，再调用 `replace_active_messages`；删除必须删除整个工具交换，或由既有 clean-prefix 规则截断，不允许留下未配对的工具结果。修改压缩摘要不会重写 archive；清空 active messages 也不会清除 archive。Usage 按修改后的 active + archive 重建；被移出当前上下文而只存在旧 entry 的费用不计入当前分支账，它不是全部实际付费总额。

**这里的“删除”只是移出模型上下文，不是从磁盘抹除敏感数据。** 原历史仍在树中；不可把 UI 删除或清空解释为安全擦除。若用户要求彻底清除内容，需要独立的数据清理/保留策略。本 API 不发送 AgentEvent，也不自动保存；宿主显式持久化成功后才能显示“已保存”。

## SessionStore 与兼容策略

每个 ID 保留两个独立文件：

```text
.toy/sessions/<id>.tree.json   # 使用新 state API 后的恢复来源
.toy/sessions/<id>.json        # 旧线性 session 格式的兼容导出
```

- `load_session_state(root, id)` 返回 `(Session, SessionTree)`，只读，不自动写入迁移或修复导出。`list_sessions(root)` 合并并去重树和线性文件，支持 tree-only 会话；坏条目略过，不回退其旧导出。
- 外部路径使用 `session_tree_path_for(path)`、`load_session_state_from_path(path)`、`save_session_state_to_path(path, &mut tree)`。JSON 路径 `dir/state.json` 对应 `dir/state.tree.json`；非 JSON 路径 `dir/state.backup` 对应 `dir/.toy-session-trees/state.backup.tree.json`，保留完整原文件名，避免 `state`/`state.backup` 相互覆盖。
- `.tree.json` 文件名保留为 sidecar，不可用作线性目标；managed ID 末尾的 `.tree` 也保留（均忽略 ASCII 大小写，避免 Windows 文件名冲突）。少见的旧 `.tree` ID 需显式迁移命名，不能把权威树误当兼容导出覆盖。
- 缺少树时从旧线性 session 无损迁移，包括已有 archive、metadata、usage 和工具 blocks。旧 archive 保存在迁移 baseline 中，不为其中每条消息补造可导航的 tree entry；从旧归档内部开分支仍需后续宿主/迁移设计。
- 旧展示树存在但没有 baseline 时，只在 active branch 的 role/展示内容与 companion 线性消息完整匹配后补全 payload。历史不匹配时明确报错，不静默覆盖旧树或猜测合并。
- 旧展示树的未选分支若没有可还原的 payload，仍保留供查看，但禁止作为无损 Runtime 上下文恢复；需要原始线性历史做显式 reconciliation。
- 新树存在时，它优先于过期、缺失或损坏的线性导出。树自身损坏不会触发静默回退；结构校验拒绝循环、悬空 parent、key/ID 不符、未知版本、错误 payload kind/id 等。Runtime 还会校验被选分支的工具交换。
- `load_or_migrate_session_tree` 是会写入迁移的入口，已有新树则直接读取，不做无意义重写。
- 旧 `load_session`/`save_session` 仍是低层线性 API，不参与树路由。采用树以后，不要通过旧 API 编辑导出并期待它覆盖树；宿主迁移必须一起处理编辑、删除、重建和保存入口。
- `fork_session(root, parent_id, message_count)` 从权威 active projection 创建新的 session ID，并记录 `parent_id`/`fork_index`；按既有 clean-prefix 规则回退不安全的工具边界。子会话仅复制所选线性前缀及已有 archive，不复制父树所有未选分支。与保留同一棵树所有历史的 `fork_session_tree` 不同。

## 保存顺序与失败边界

1. 验证并投影树，更新 metadata。
2. 临时文件写入并替换 `.tree.json`。
3. 临时文件写入并替换兼容 `.json`。

如果第 3 步失败，API 返回错误，但树可能已经提交。使用 `load_session_state` 可以恢复已提交状态，随后再次保存可修复导出。Runtime 的 save 方法在失败时不部分替换其内存 session/tree；宿主若要与已提交的磁盘 metadata 对齐，应显式重新加载。

如果树替换失败，不继续覆盖线性导出。临时文件包含进程 ID 和单调序列以避免名称碰撞，替换失败时尽力清理；目标是目录时明确拒绝，不将它移动为旧 session 备份。所有 managed tree/state 路径共享 session ID 校验，拒绝路径分隔符、`..`、盘符/ADS 冒号及 NUL；显式路径 API 保留宿主选定的外部文件位置，不限制在项目目录内，也不是路径 sandbox。

**这些保证不等于双文件事务、fsync/power-loss durability 或多进程写锁。** 同一 session ID 的写入仍须由宿主串行化。Unix rename 可以原子替换单个文件；Windows 仍使用旧文件改名备份、再安装新文件的序列，中间崩溃可能留下 `.json.previous`，自动恢复该窗口、并发冲突检测和完整回滚属于下一持久化切片。CLI/GUI/Feishu 和共享 `list_sessions` 已识别 tree-only 会话；仍直接使用旧线性 load/save 的外部调用者不具备树状态保证。

## 验证

`rust/crates/runtime/tests/session_tree_runtime.rs` 使用本地 scripted provider/tool 和独立临时目录，覆盖真实 turn 分支往返、工具块/usage/archive、失败/取消、重复及自动 compaction、model/system marker、旧格式迁移、缺失 payload、无效结构、过期导出和保存失败恢复。另覆盖上下文修改的单段 diff、编辑/删除/截断/清空/无操作、工具配对原子拒绝、压缩后修改与分支往返、revision 保存恢复、恶意 serde delta，以及后续 turn/compaction 不降级格式。无需远程 API、固定开发者路径或凭据；未增加 skip/ignore 或重试到绿。

宿主新增 `runtime/tests/host_session_state.rs` 6 项、`toy-cli/tests/sessions.rs` 8 项及 GUI app/worker 状态测试：覆盖外部路径、保留 sidecar 命名、tree-only 去重及坏树拒绝、CLI 离线 revision/compaction、配置和 JSON 重建、失败 turn 保存、JSONL 保存错误、GUI 真实 Runtime 的多工具取消/原始 ID/完整已记录输出、权限等待取消、编辑/重生成/压缩/archive/rename、跨项目同名会话、正常退出等待和失败保存重试。GUI 共 26 项单测；不创建窗口，CLI provider 使用 loopback HTTP fixture，不需要外部网络或真实凭据。

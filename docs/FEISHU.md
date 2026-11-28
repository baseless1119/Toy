# Feishu canonical 会话生命周期

Feishu 是共享 `ConversationRuntime` 的宿主，不另建 Agent Loop。当前是固定项目、单 worker、逐轮回复的桥接；没有接入 GUI／REPL 的 steering、批准仲裁或用户取消入口。会话 API 及通用存储格式见 [SESSIONS.md](SESSIONS.md)。

## 启动与配置

```sh
cargo build --manifest-path rust/Cargo.toml --locked -p feishu-bridge
cargo run --manifest-path rust/Cargo.toml --locked -p feishu-bridge
```

飞书应用凭据与发送者白名单保存在 `~/.toy/feishu.json`，例如（全部为占位值）：

```json
{
  "app_id": "your-app-id",
  "app_secret": "your-app-secret",
  "allow_open_ids": ["your-open-id"],
  "allow_danger_full_access": true,
  "project_root": "/absolute/path/to/project"
}
```

Windows 可使用 `D:/work/project`。空项目配置沿用启动目录；配置的相对目录按启动目录解析，随后 canonicalize 为本进程固定绝对根，并在开始处理消息前设置工具 cwd。项目必须存在。必须事先从可信的飞书身份信息取得发送者 open_id，填写非空白名单；空列表、空白 ID 或含首尾空格的 ID 均拒绝启动。接收层也按精确 ID 验证，未知发送者不能排队 turn 或 `/new`，不支持通配符／允许所有人的开关。不要依赖旧版“空名单启动后看日志收集 ID”的配置方法。

API／模型及工具档位复用 `~/.toy/gui.json`，配置说明见 [USAGE.md](USAGE.md)。工具执行仍采用既有 `DangerFullAccess` 策略，没有文件／命令 sandbox，也没有交互批准 UI。只有理解并接受白名单用户可触发本机文件读写／命令执行时，才设置 `allow_danger_full_access: true`；字段缺失或 false 拒绝启动。此字段仅为宿主启动确认，不是逐工具授权，也不改变工具表或 provider 适配器。

**旧配置迁移（2026-11-13）**：填写准确非空的 `allow_open_ids`，并显式增加上述布尔确认字段后重启；未迁移的旧配置会在创建 provider／worker／会话前退出，且不会自动改写旧配置。Feishu 仍为实验性、仅可信使用，不应向不可信发送者开放。Skills 的 metadata-first 环境授权当前只接入 CLI／GUI，没有在本片额外接入 Feishu。

## 路由和唯一 owner

`~/.toy/feishu_sessions.json` 仍采用简单 chat→managed session ID 映射：

```json
{"oc_example": "session-example"}
```

它不包含消息、工具 ID、模型授权或投递收据，也不是跨项目命名空间。更改项目根后，映射的 ID 必须在该根下存在；不存在则拒绝，不会自动改绑到新会话。映射损坏、不可读或无法确定路径会阻止启动，只有文件不存在才允许空表。

- 消息回调完成现有发送者／文本检查后，只将 `Turn` 或 `/new` 加入同一个 FIFO 通道；顺序指通道接受顺序，不承诺并发回调的网络到达顺序。
- 唯一 worker 独占映射和失败 checkpoint 缓存。`/new` 不再在接收回调中改路由；前一 turn 收尾完成后才执行新建，后续排队输入在执行时解析 chat 当前路由。
- 未绑定 chat 的首条输入和显式 `/new` 都先创建 candidate、保存完整树及兼容导出，再写映射；映射写入成功后才安装进程内路由。失败显式报错，不报告“已开启新会话”。
- 如果该 chat 有尚未保存的树，`/new` 必须先成功重试旧 checkpoint，才能创建并切换；失败保留旧路由与内存。其他 chat 仍可继续运行。
- 已绑定 ID 读取失败不会隐式新建。用户可以修复文件后继续，或在没有待保存内存时显式 `/new` 开始独立会话；这不是历史修复或删除旧历史。

## 完整树恢复和运行

1. 优先使用进程内待保存 canonical 树；否则调用 `load_session_state(project_root, id)`。
2. 有树时以 `.toy/sessions/<id>.tree.json` 为权威；兼容 `<id>.json` 缺失、过期或损坏都不改变树。坏树不会回退旧导出。只有树缺失时才迁移 legacy 线性历史；旧展示树按共享 API 的 companion 校验规则补全。
3. 用当前宿主配置构建 provider／tools／prompt，再 `resume_session_tree` 恢复完整树及 usage。保留 archive、typed compaction／revision、所有分支与旧 tip；磁盘 model marker 不重配模型或凭据。
4. 每轮使用 fresh `RunContext`，仍运行唯一共享 Agent Loop。预处理失败返回原树，不伪造已接受的 canonical user 消息。Runtime 错误／取消返回此前已记录的完整树；工具 ID 和输出来自实际 Runtime／工具结果，不从日志或回复拼装。
5. worker 收到 outcome 后还会 join turn 线程，等待清理完成，再保存／推进队列。线程异常断连会明确报错，不猜测缺失的最终状态。

这里不提供 `/cancel` 或 `/stop` 命令；这些文本没有新增的控制含义。测试中的取消用于验证 Runtime 返回树后的 checkpoint 路径，不代表 Feishu 已能在活动 provider／工具中即时取消。独立 turn 使用新 Runtime，但其全部历史只能来自完整树，而不是上一轮的线性投影。

## 保存先于回复

无论正常还是 Runtime 错误，都先调用 `save_session_state`：更新 metadata、保存树，再生成线性导出。即使 provider 失败，本轮已记录的真实 user／工具消息也应保留。

- 保存成功后才发送模型回答或运行错误。没有本轮助手文本时使用空回答提示，不回放上一轮历史回答。
- 保存失败优先报告保存错误，存在运行错误时一并附上；不以模型回答冒充已保存成功。完整树按 session ID 留在 worker 内存，下一条同 chat 输入从该树继续，累计保存成功后清除失败缓存。保存尝试可能已经更新时间／标题 metadata，即使文件写入失败。
- 树成功、导出失败仍返回保存错误，但树可在重启后恢复；本进程仍优先保留内存。树写入失败时可能只有内存拥有新消息，**重启前须修复路径，并通过后续输入或 `/new` 成功重试**。
- 飞书发送失败只记录日志，不重新调用 provider、不回滚 canonical 历史。已有分块可能只发送一部分；没有持久回复队列或自动补发保证。不要仅因没收到回复就盲目重发具有工具副作用的输入。

## 可靠性边界

当前不需要多宿主共写同一会话，因此 writer/CAS 不作为前置实现；同一会话仍必须由单 writer 串行处理，不能让 CLI／GUI 等同时修改它。

树／export／映射不是跨文件事务。candidate 失败可能留下未绑定的孤儿文件；映射沿用普通 JSON 文件写入，失败不安装内存 candidate，但不保证原映射字节在中途 I/O 错误、强杀或断电后完整。映射损坏须人工修复，启动不会静默重建。共享树保存的 Windows backup 窗口、fsync／断电恢复、TOCTOU、文件并发修改仍未解决。

接收通道、映射和失败树缓存没有新加持久账本或容量配额；不承诺内存有界投递、重启 exactly-once、消息去重、退出 drain、panic／强杀时保留未返回 Runtime 或未保存内存。实时事件消费、history／cursor API、deadline、自动重试和新的权限 UI 均需独立设计。

## 验证

发布前安全收尾另新增 8 个测试：4 个配置单测（旧配置缺确认、空白／混合非法名单、精确匹配、无效凭据及非布尔确认）、1 个 bounded SDK loopback（3 种拒绝配置均不能将普通输入／`/new` 入队）、3 个真实二进制启动测试（独立 HOME、10 秒上限、没有 API 凭据或会话文件）。Feishu 目前共 36 个单测及 3 个启动集成测试。收尾及未完成验收见 [RELEASE_READINESS.md](RELEASE_READINESS.md)。

此前 canonical 生命周期新增 19 个回归测试（当时共 31 个）：scripted provider、隔离临时项目、目录故障注入、bounded loopback HTTP／SSE 及飞书 SDK 本地端点。覆盖树独存／坏导出／坏树、legacy 迁移、分支／archive／revision、真实工具 ID 和读取、host model 不受磁盘 marker 授权、Runtime 错误／取消、预处理失败、保存错误优先级、chat 隔离、`/new` FIFO、映射失败和回复失败不重跑 provider。无需真实凭据、外网、飞书租户或窗口；未验证真实飞书部署与消息送达。

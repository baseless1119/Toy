# Toy 使用说明

Toy 是一个自用的跨平台 Agent 工具，包含桌面 GUI（`toy-gui`）与命令行（`toy`）。源码位于 `rust/`，支持 Windows 与 Ubuntu。

## 1. 编译

### Windows（PowerShell）

```powershell
cd <仓库路径>\rust
cargo build --release -p toy-cli -p toy-gui
```

产物：

| 平台 | 产物路径 |
| --- | --- |
| Windows | `rust\target\release\toy.exe`、`rust\target\release\toy-gui.exe` |
| Ubuntu/Linux | `rust/target/release/toy`、`rust/target/release/toy-gui` |

### Ubuntu

```bash
sudo apt update
sudo apt install -y build-essential pkg-config \
  libxkbcommon-dev libwayland-dev libx11-dev libxi-dev libxcursor-dev \
  libxrandr-dev libgl1-mesa-dev libegl1-mesa-dev

# Rust 工具链（国内可用 rsproxy）
curl -sSf https://rsproxy.cn/rustup-init.sh | sh -s -- -y
source "$HOME/.cargo/env"

cd <仓库路径>/rust
cargo build --release -p toy-cli -p toy-gui
```

Linux 下 GUI 需要中文字体，推荐安装：

```bash
sudo apt install -y fonts-noto-cjk
```

## Skills 索引与授权

CLI（含 REPL／JSONL）和 GUI 默认只为已显式授权的项目提供 Skills 名称／描述索引，不再全文注入 `.toy/skills/*.md`。在可信启动环境中设置 `TOY_TRUSTED_SKILL_ROOTS` 为项目绝对路径的**平台路径列表**（Linux `:`，Windows `;`）；只授权 canonical 完全匹配的注册根，不授权子项目，不自动发现用户目录，也不接受项目配置自授权。

正文由模型显式调用现有 `read_file`，通过实际工具结果进入 canonical；索引不会启用被禁用的工具或绕过批准。授权只控制索引，不是文件 sandbox。CLI 来源／信任诊断写 stderr；GUI 顶部可折叠面板显示最近一份、仅匹配项目／会话的有界报告，非历史、不持久化。格式、授权示例、限制及旧 `Skill` 工具区别见 [SKILLS.md](SKILLS.md)。

## Feishu 桥接

`feishu-bridge` 使用固定项目、唯一 FIFO worker 和 canonical Session Tree；普通输入与 `/new` 同队列，新建树及 chat 映射保存后才切换。坏树／坏映射不自动另建，成功／运行错误均先保存再回复；保存失败保留进程内树供后续输入或 `/new` 重试，发送失败不重跑 provider。启动必须提供非空、精确 open_id 白名单，并显式设置 `allow_danger_full_access: true` 确认本机完整工具权限；空名单不再放行所有人，缺确认的旧配置拒绝启动。配置迁移、权限提醒、恢复方式及未保证的退出／重启边界见 [FEISHU.md](FEISHU.md)。Feishu 暂列实验性宿主；版本收尾与未完成验收见 [RELEASE_READINESS.md](RELEASE_READINESS.md)。目前不需要多宿主共写，同一会话仍禁止 CLI／GUI／Feishu 等并发修改。

## 2. GUI（toy-gui）

直接运行 `toy-gui.exe`（Linux 下 `./toy-gui`）。

### 首次配置

1. 点击右上角「设置」。
2. 选择预设：
   - **智谱 GLM**：`https://open.bigmodel.cn/api/anthropic`，模型 `glm-4.6`，鉴权 `Bearer`
   - **Anthropic**：`https://api.anthropic.com`，鉴权 `x-api-key`
   - **自定义**：手动填写 Base URL 与模型
3. 填写 Token，保存后即可使用。

设置保存在 `~/.toy/gui.json`（Unix 下权限 0600）。也可通过环境变量提供默认值：`ANTHROPIC_BASE_URL`、`ANTHROPIC_AUTH_TOKEN`、`ANTHROPIC_API_KEY`、`ANTHROPIC_MODEL`。

### 项目管理

- 点击左侧设置按钮上方的文件夹图标「打开项目」：弹窗居中显示，可浏览并选择系统文件夹，也可填写绝对路径或选择已有项目。Windows 路径显示会去除内部扩展路径前缀，网络共享路径保留。无效路径会在弹窗中提示并保留输入。
- 左侧按「项目 → 会话」展示所有已添加的项目，不再仅保留最近 8 个；点击箭头展开或折叠，折叠状态会保存。项目旁的「+」新建对话，「×」弹出二次确认，确认后仅从列表移除，保留项目文件、会话存档及后台任务。搜索框可搜索项目路径和会话标题。
- 多个项目或会话可以同时生成；列表显示运行状态，切换不会停止后台任务。每个会话分别保留未发送的输入草稿（限本次进程），完成后会更新对应项目的会话列表。
- 会话按项目保存：`<项目>/.toy/sessions/<id>.tree.json` 是权威状态，`<id>.json` 是线性兼容导出；缺少导出时仍可列出和恢复。不要直接编辑兼容导出来修改会话。
- 会话列表显示标题、消息条数、更新时间；分支会话会缩进并标记「分支」。

### 对话与编辑

- 输入框：`Enter` 发送，`Shift+Enter` 换行。生成中仍可发送，显式选择 **Steering**（完整 assistant/tool 迭代边界尝试并入）或 **Follow-up**（始终独立执行）；每个项目／会话独立队列，排队及已移交未结算输入合计最多 64 个，不含当前执行者。
- 「仅取消当前」保留未消费队列，下一独立轮使用新取消 token；「停止」取消当前轮并清空未消费队列，拒绝新输入至批次收尾。两者都等待 Runtime 保存，不提前释放任务或同会话编辑限制；切换会话不改变后台输入归属。
- 输入收据区只显示当前运行或最近完成批次，最多保留 128 条（优先移除已结束收据）。`已记录` 仅证明 canonical 内存历史，不代表已保存；并入成功没有独立回答，回答属于当前执行者。保存／执行失败不撤销已记录输入，**不要据此盲目重试**；收据及预览不用于恢复历史。
- 每条回答下方可「复制」「从这里分支」「删除这条回答」。
  - **从这里分支**：以该消息为界创建新会话（保留上下文，原会话不动）。
  - **删除这条回答**：从当前模型上下文和界面移除，关联工具交换一并处理；原历史仍保留在树中，**不是磁盘敏感数据擦除**。编辑、清空和重新生成同样保留原始历史。
- 用户消息同样支持「从这里分支」，方便换一种问法。
- 工具调用默认折叠，展开可查看参数与输出。
- 状态栏显示最近一次 token 用量与错误信息。
- 保存失败会明确报错，完整内存状态按项目/会话保留，切换项目不会丢弃。真正退出会等待所有后台任务并重试保存；仍失败则取消正常退出，修复路径后再次退出可重试。强杀或断电不保证保存；关闭至托盘并不等于退出。

### 设置项

| 设置 | 说明 |
| --- | --- |
| Base URL | 接口根地址：Anthropic 请求 `{base}/v1/messages`，OpenAI 请求 `{base}/chat/completions`，Codex 网关请求 `{base}/v2/context` 与 `{base}/v2/turn` |
| Token | API Key 或 Bearer Token |
| 鉴权方式 | `Bearer` 或 `x-api-key` |
| 接口协议 | `Anthropic Messages`、`OpenAI Chat` 或 `Codex 网关`（OpenAI 模式会在本地转换请求、响应与流式事件；Codex 网关按会话 ID 调用 `/v2/context` 与 `/v2/turn`） |
| User-Agent | OpenAI／Codex 网关协议生效；中转站按 UA 白名单拦截时填写（如 `OpenCode/1.0.0`） |
| 模型 | 模型 ID，由服务商决定 |
| Max tokens | 单次回复上限，默认 8192 |
| 验证命令 | 修改文件后自动执行（如 `cargo check`），失败会反馈给模型并重试 |
| 显示思考过程 | 若模型返回 thinking，则流式展示 |
| 工具 | 核心 6 个 / 全部工具 |
| 主题 | 深色 / 浅色 |

### 限制

- 同一 canonical 项目／会话只有一个 Runtime worker；生成中可切换项目／会话，但不能编辑、删除或分支修改正在运行的同会话。排队输入沿用本批次的模型、权限和配置快照；设置变更只影响下一批次。
- 批准使用独立确认通道，composer 文本不是批准回复；多个后台会话的批准按队列串行呈现，停止／退出拒绝对应待批准请求。当前 owner 保存后才推进队列，全部处理完才结束批次。
- 「停止」触发协作取消；foreground bash 复用 Runtime 的取消／进程清理（Windows Job Object），但不是所有 legacy、background、MCP 或外部进程都能强制结束的保证。真正退出会 interrupt 全部未消费队列并等待最终 canonical 状态；panic、强杀和断电不在保证内。
- 删除消息按整条 assistant 回复处理，不支持删除单个文字片段。

## 3. CLI（toy）

```powershell
# 交互式 REPL
toy

# 一次性提问
toy prompt "解释一下这个仓库的结构"
toy --output-format json "列出 Cargo.toml 的依赖"

# 指定模型
toy --model glm-4.6 "重构这个函数"

# 查看系统提示
toy system-prompt --cwd . --date 2026-10-26
```

常用参数：

| 参数 | 说明 |
| --- | --- |
| `--model MODEL` | 指定模型 |
| `--output-format text\|json` | 非交互模式输出格式 |
| `--permission-mode MODE` | `read-only` / `workspace-write` / `danger-full-access`（默认） |
| `--dangerously-skip-permissions` | 跳过所有权限检查 |
| `--allowedTools TOOLS` | 只启用指定工具 |
| `--allTools` | 启用全部工具（默认核心 6 个） |
| `--token-file PATH` | 从文本文件加载 token / base URL |
| `--showThinking` | 显示思考过程，等价环境变量 `TOY_SHOW_THINKING=1` |

### 运行中输入与批准（REPL）

REPL 只有一个 LineEditor／stdin 所有者；模型、工具及保存继续在同一主线程 Runtime 执行。

| 输入／控制 | 含义 |
| --- | --- |
| idle 普通文本 | 启动一个批次 |
| busy 普通文本／`/follow-up <text>` | 排队为独立后续回合 |
| `/steer <text>` | 在完整 assistant/tool iteration 后最多注入一条；未消费则独立回退 |
| `/queue` | 查看当前 owner、pending、已移交 ID 和是否接受输入；不是历史 |
| `/cancel` | 只取消当前 owner，保留队列，下一 owner 使用 fresh token |
| `/stop` | 取消当前、丢弃未消费项，直到真实收尾前拒绝新输入 |
| `/approve <id>`／`/deny <id>` | 精确回复当前批准；旧 ID 拒绝，普通 `y`／`yes` 不是批准 |
| `/exit`／`/quit` | interrupt 未消费输入，等待当前回合保存后退出 |

- queued+transferred 最多 64 项，不含当前 owner；注入不提前释放名额。注入者共享当前 owner 的权限、取消及预算，不生成独立回答。`recorded … not saved` 仅表示已进入 canonical 内存；保存尝试后同一 `finished owner=… incorporated=[…] status=…` 结算整组，最后一次 `settled` 才表示本批次结束。文本 notice／输入历史不是 canonical 或稳定机器协议，机器调用请用 JSONL。
- 等待批准时普通文本拒绝并提示显式命令，不会误作 steering；仍可显式排队（辅助 slash 正在执行则不接受文本）。当前取消／超时／收尾撤销批准，迟到回复不能授权下一 owner；工具 stdin 仍为 null，原权限不放宽。`read-only` 写工具仍直接拒绝；可交互升级的情况包括 `workspace-write` 请求 bash。
- 空草稿 Ctrl+C：idle 退出，busy 仅取消当前；有草稿时只清草稿。EOF drain 全部已接受输入，但拒绝当前和未来批准，避免无人回复挂住；这和显式退出的 interrupt 不同。
- 模型／权限／会话切换等旧 slash 忙时拒绝，不变成 prompt；只有 idle 才执行。管道批量旧 slash 要逐条等待 `[command finished]`，不能连发当同步脚本；该 notice 仅表示执行及保存尝试结束，不保证保存成功。未保存 Runtime 必须先成功重试 checkpoint 才允许执行旧命令，防止切换丢失内存。
- 失败／取消可能已经记录输入，未确认项要核对 canonical，勿盲重试。保存失败但 REPL 继续运行时保留同一 Runtime；最终退出保存失败会报错，不保证退出后恢复内存。终端背压及异步回显交错、真实 TTY 视觉、强杀／断电、持久输入投递／重启 exactly-once、多 writer 和双文件事务均不在保证内。单次 prompt／JSONL 默认行为不随此 REPL 切片改变。完整边界见 [宿主契约](STEERING_HOST_CONTRACT.md)。

### 从 token 文件加载

```powershell
toy --token-file "C:\Users\<你>\.toy\toy.env" --model glm-4.6
```

也可以设置一次环境变量：

```bat
setx TOY_TOKEN_FILE "C:\Users\<你>\.toy\toy.env"
setx ANTHROPIC_MODEL "glm-4.6"
```

支持 `.env` 风格：

```ini
ANTHROPIC_AUTH_TOKEN=你的密钥
ANTHROPIC_BASE_URL=https://open.bigmodel.cn/api/anthropic
ANTHROPIC_MODEL=glm-4.6
```

接入 OpenAI 兼容服务（如 `https://free.hiyo.top/v1`）时，额外指定协议与 User-Agent：

```ini
ANTHROPIC_AUTH_TOKEN=sk-xxxx
ANTHROPIC_BASE_URL=https://free.hiyo.top/v1
ANTHROPIC_MODEL=glm-5.3-flash
TOY_API_PROTOCOL=openai
TOY_USER_AGENT=OpenCode/1.0.0
```

也支持智谱控制台复制的自由文本：

```
Anthropic 端点：https://open.bigmodel.cn/api/anthropic
APIKEY：xxxx.xxxxxxxx
```

实验性接入 Codex App Server 网关（`POST {base}/v2/context` 与 `POST {base}/v2/turn`）时，需要提供实现该 HTTP v2 接口的网关；不是 Codex App Server 原生 WebSocket／JSON-RPC 直连：

```ini
TOY_API_PROTOCOL=codex
ANTHROPIC_AUTH_TOKEN=网关密钥
ANTHROPIC_BASE_URL=https://localhost:8318
ANTHROPIC_MODEL=codex-app-server
# 网关使用私有 CA 时，指向其 PEM CA 文件；证书 SAN 须匹配 Base URL 主机名
TOY_CA_CERT=C:\path\to\codex-gateway-ca.crt
```

`toy --token-file <文件>` 可直接读取上述配置。`TOY_CA_CERT` 是额外信任的 PEM 证书集合，CLI／GUI／Feishu API 客户端都读取它；文件缺失、空集合、解析或客户端构建失败都会报错，不静默退回默认客户端。保留证书链及主机名验证；不要把 GUI 的「忽略证书校验」当作 CA 配置的替代方案。

**Codex 支持边界：**

- Runtime 的本地 Session Tree 仍是唯一历史来源。网关只接收最新输入；进程内保存连续性指纹，不从网关读取或重建历史／工具 ID。
- Codex 宿主接入限 CLI／GUI；Feishu 暂不支持该协议，会在创建 API client 前明确拒绝。CLI 可在同一进程中连续对话；GUI 在同一进程中重建 API client 也保留检查。必须从新建会话开始；进程重启后加载旧树、fork、编辑、压缩、模型／系统指令／工具配置变化等导致前缀或配置不匹配时，会要求新建会话，不冒充已同步远端上下文。
- 远端会话名按进程及连接身份隔离。每进程最多保留 128 个连接／本地会话映射，满容时按 LRU 淘汰最久未用的空闲条目（下次使用时重建远端会话并按 v2 协议重放上下文）。
- 有状态 POST 不自动重试。取消、超时、HTTP／JSON／网关错误、future 被丢弃或远端 threadId 改变后，该会话不能继续；需要新会话。客户端取消不保证远端操作回滚，已有工具副作用不会撤销。
- API 层 `gateway_turn` 是由调用者管理生命周期的低层接口，不具备宿主连续性检查。宿主使用带 RunContext 的 message API；空身份或并发 writer 被拒绝。
- 这是完整响应后的合成 stream，不是实时 token streaming；模型与 token 上限由网关控制，Toy 中的模型名仅用于本地标识。不支持强制 tool_choice、混合文本＋工具结果或一次多个工具结果。
- 进程内指纹仅用于误用／连续性检查，不是权限沙箱、密码学认证或持久 exactly-once 协议；网关自身的线程状态仍需可信且正确实现。

解析规则：含 `anthropic` 的 URL 作为 Base URL；最长且带 `.` 的字符串作为 Token；已存在的环境变量优先。

### 常用斜杠命令

| 命令 | 作用 |
| --- | --- |
| `/help` | 查看全部命令 |
| `/status` | 当前会话状态 |
| `/compact` | 压缩本地会话历史 |
| `/clear --confirm` | 新建空会话 |
| `/cost` | 查看 token 消耗 |
| `/model [model]` | 查看/切换模型 |
| `/permissions [mode]` | 查看/切换权限模式 |
| `/diff` | 查看工作区 git diff |
| `/memory` | 查看加载的 `TOY.md` 等记忆文件 |
| `/session list` | 列出本地会话 |
| `/session switch <id>` | 切换会话 |
| `/fork [message-index]` | 从第 N 条消息分支出新会话 |
| `/export [file]` | 导出当前对话 |
| `/resume <path>` | 载入已保存的会话 |

会话的权威树保存在当前目录的 `.toy/sessions/<id>.tree.json`，`<id>.json` 是兼容导出。`/resume` 可恢复 tree-only 会话；外部 `state.json` 使用邻接 `state.tree.json`，非 JSON 旧路径使用同目录 `.toy-session-trees/<完整原文件名>.tree.json`。损坏树会报错，不静默回退导出；`.tree.json` 不能作为线性目标，托管 ID 的 `.tree` 后缀保留。离线清空使用 `toy --resume state.json "/clear --confirm"`，它记录上下文 revision，不擦除原树历史。保存先树后导出，不是双文件事务；详见 [SESSIONS.md](SESSIONS.md)。

### JSONL 程序化接入

空闲或运行中均可发送只读查询，无需新 flag：

```json
{"type":"get_capabilities","request_id":"caps-1"}
{"type":"get_state","request_id":"state-1"}
```

每次只返回一个 response；省略 run_id 时回显空字符串，提供的 run_id 仅作查询关联。能力按实际 session-store/stream-events/inner-steering 开关返回；状态区分实时 busy/队列/取消/保存阶段和 Runtime 边界检查点（checkpoint_only），不是实时完整历史。查询不调用 provider、不选路、不写盘或重试保存；CLI 启动仍使用原有配置/auth。last_turn_save 仅是最近实际 turn 的保存尝试，不等于 turn 成功、双文件事务或断电保证，细节见 [JSONL.md](JSONL.md)。

需要实时文本预览时运行 `toy jsonl --stream-events`；可组合为 `toy jsonl --session-store --stream-events`。新增 `text_delta`、`turn_start`、`turn_end`，默认不输出它们。文本逐片段发送而非累计快照；预览不是已保存会话或空闲证明，仍需消费最终 response 和整批 settled。换行按 LF 分帧，客户端须持续读取 stdout。完整历史以 Runtime 树为准，不从 delta 重建；具体错误/取消和 turn 边界见协议文档。

需要在当前运行的完整 assistant/tool iteration 后注入输入时，显式使用 `toy jsonl --inner-steering`（可与另两个 flag 组合，默认关闭）。只消费 FIFO steering，follow-up 仍独立执行；注入共享 owner 的权限/取消/预算。Runtime 返回后发 `steering_recorded`，最终只发 incorporation receipt，不为注入请求伪造独立 answer 或生命周期。保存失败/取消仍可能已经记录输入，勿盲目重试；64 额度包含 queue+已移交未结算输入。默认协议不变；GUI 已接入会话独立队列，交互 CLI 已接入单 stdin／显式批准 ID 仲裁及运行中输入。完整语义见 [JSONL.md](JSONL.md) 及 [宿主契约](STEERING_HOST_CONTRACT.md)。

`toy jsonl` 使用逐行 JSON 协议，默认 `session_id` 只作 metadata。显式运行 `toy jsonl --session-store` 后，可用 `run.session_id` 恢复当前项目中已存在的托管会话；省略 ID 继续当前会话，成功响应的 `result.session_id` 可供后续恢复。未知 ID 不自动创建，坏树不回退导出，切换前保存失败则拒绝切换；队列固定使用根 run 已选会话。不要让多个进程同时写同一会话。完整请求、取消/队列语义和错误码见 [JSONL.md](JSONL.md)。

## 4. 自动验证

对 `write_file` / `edit_file` / `NotebookEdit` 生效：修改成功后自动执行验证命令，失败输出反馈给模型并重试（默认最多 2 次）。

```powershell
$env:TOY_VERIFY_COMMAND = "cargo check"
$env:TOY_VERIFY_RETRIES = "3"
```

也可写进 `<项目>/.toy/settings.json`：

```json
{
  "verificationCommand": "cargo check",
  "permissionMode": "danger-full-access"
}
```

## 5. 其他环境变量

| 变量 | 作用 |
| --- | --- |
| `TOY_CONFIG_HOME` | 配置目录，默认 `~/.toy` |
| `TOY_TOKEN_FILE` | token 文件路径 |
| `TOY_SHOW_THINKING` | 显示思考过程 |
| `TOY_PERMISSION_MODE` | 权限模式 |
| `TOY_VERIFY_COMMAND` | 修改文件后执行的验证命令 |
| `TOY_VERIFY_RETRIES` | 验证失败重试次数，默认 2 |
| `TOY_AUTO_COMPACT_INPUT_TOKENS` | 输入 token 超过该值时自动压缩历史 |
| `TOY_API_PROTOCOL` | 接口协议：`anthropic`（默认）、`openai` 或 `codex`（Codex App Server 网关） |
| `TOY_CA_CERT` | 额外的 PEM CA 证书集合路径；CLI／GUI／Feishu API 通用，空／坏文件报错，保留主机名验证 |

## 6. 协议兼容

Toy 默认使用 Anthropic Messages 协议（`/v1/messages`、SSE 流式事件），因此任何兼容该协议的服务或中转都可以直接接入；这仅涉及协议格式，与具体厂商无绑定关系。通过 `TOY_API_PROTOCOL` 也可切换到 OpenAI Chat Completions 或 Codex App Server 网关（`/v2/context`、`/v2/turn`），后者支持在网关侧保持会话上下文并回传工具调用。

## 7. 常见问题

- **GUI 中文显示为方框**：安装 `fonts-noto-cjk`（Linux）或确认 `C:\Windows\Fonts\msyh.ttc` 存在（Windows）。
- **Windows 下 bash 工具不可用**：程序会自动探测 `sh.exe`（PATH、Program Files\Git、UGit 自带 Git）；找不到时回退 PowerShell。
- **系统提示里带 git diff**：只注入截断后的快照（status 2k、diff 4k 字符）。

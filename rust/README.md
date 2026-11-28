# Toy — Rust 实现

Toy 是一个自用的跨平台 Agent 工具：Rust 实现的高性能 harness，提供桌面 GUI（`toy-gui`）与命令行（`toy`）。

## 快速开始

```bash
# 构建
cd rust/
cargo build --release -p toy-cli -p toy-gui

# GUI
./target/release/toy-gui

# 交互式 REPL
./target/release/toy

# 一次性提问
./target/release/toy prompt "explain this codebase"

# 指定模型
./target/release/toy --model glm-4.6 prompt "fix the bug in main.rs"
```

## 配置

```bash
export ANTHROPIC_API_KEY="sk-..."
# 或使用兼容服务
export ANTHROPIC_BASE_URL="https://open.bigmodel.cn/api/anthropic"
export ANTHROPIC_AUTH_TOKEN="..."
```

GUI 的设置保存在 `~/.toy/gui.json`。`ANTHROPIC_*` 仅表示兼容 Anthropic Messages 协议的请求格式（`/v1/messages`、SSE、`anthropic-version` 头），与具体厂商无绑定。

## 功能

| 功能 | 状态 |
|---------|--------|
| Messages 协议 + 流式 | ✅ |
| 桌面 GUI（eframe/egui） | ✅ |
| 交互式 REPL | ✅ |
| 工具系统（bash、read、write、edit、grep、glob） | ✅ |
| Web 工具（search、fetch） | ✅ |
| 子 Agent 编排 | ✅ |
| Todo 追踪 | ✅ |
| Notebook 编辑 | ✅ |
| TOY.md / 项目记忆 | ✅ |
| 配置层级（`.toy/settings.json`） | ✅ |
| 权限系统 | ✅ |
| MCP 服务生命周期 | ✅ |
| 会话持久化 + 分支 + 删除消息 | ✅ |
| 扩展思考（thinking blocks） | ✅ |
| 用量统计与成本估算 | ✅ |
| Git 集成 | ✅ |
| Markdown 渲染 | ✅ |
| 模型别名（opus/sonnet/haiku） | ✅ |
| 斜杠命令（/status、/compact、/fork 等） | ✅ |
| Hooks（PreToolUse/PostToolUse） | 🔧 仅配置 |
| 插件系统 | 📋 计划中 |
| Skills 注册表 | 📋 计划中 |

## 模型别名

| 别名 | 解析为 |
|-------|------------|
| `opus` | `claude-opus-4-6` |
| `sonnet` | `claude-sonnet-4-6` |
| `haiku` | `claude-haiku-4-5-20251213` |

别名只是协议层的模型 ID，可在设置或 `--model` 中换成任意服务商提供的模型名。

## CLI 参数

```
toy [OPTIONS] [COMMAND]

Options:
  --model MODEL                    指定模型（别名或完整名称）
  --dangerously-skip-permissions   跳过所有权限检查
  --permission-mode MODE           read-only / workspace-write / danger-full-access
  --allowedTools TOOLS             只启用指定工具
  --allTools                       启用全部工具（默认核心 6 个）
  --output-format FORMAT           输出格式（text 或 json）
  --token-file PATH                从文本文件加载 token / base URL
  --showThinking                   显示思考过程
  --version, -V                    打印版本信息

Commands:
  prompt <text>     一次性提问（非交互）
  init              初始化项目配置
  doctor            检查环境健康
  self-update       更新到最新版本
```

## 斜杠命令（REPL）

| 命令 | 说明 |
|---------|-------------|
| `/help` | 显示帮助 |
| `/status` | 会话状态（模型、token、成本） |
| `/cost` | 成本明细 |
| `/compact` | 压缩对话历史 |
| `/clear --confirm` | 新建空会话 |
| `/model [name]` | 查看或切换模型 |
| `/permissions` | 查看或切换权限模式 |
| `/config [section]` | 查看配置 |
| `/memory` | 显示 TOY.md 内容 |
| `/diff` | 显示 git diff |
| `/export [path]` | 导出对话 |
| `/session list` | 列出本地会话 |
| `/session switch <id>` | 切换会话 |
| `/fork [index]` | 从第 N 条消息分支出新会话 |
| `/resume <path>` | 载入已保存的会话 |
| `/version` | 显示版本 |

## Workspace 结构

```
rust/
├── Cargo.toml              # Workspace 根
├── Cargo.lock
└── crates/
    ├── api/                # Messages 协议客户端 + SSE 流式
    ├── commands/           # 斜杠命令注册表
    ├── compat-harness/     # 上游 manifest 提取工具
    ├── runtime/            # 会话、配置、权限、MCP、提示词
    ├── toy-cli/            # CLI 二进制（toy）
    ├── toy-gui/            # GUI 二进制（toy-gui）
    └── tools/              # 内置工具实现
```

### Crate 职责

- **api** — HTTP 客户端、SSE 流解析、请求/响应类型、鉴权（API key + Bearer）
- **commands** — 斜杠命令定义与帮助文本
- **compat-harness** — 从上游 TS 源码提取工具/提示词 manifest
- **runtime** — `ConversationRuntime` agent 循环、`ConfigLoader` 层级、`Session` 持久化、权限策略、MCP 客户端、系统提示词组装、用量追踪
- **toy-cli** — REPL、一次性提问、流式显示、工具调用渲染、参数解析
- **toy-gui** — egui 桌面界面：项目/会话侧栏、聊天流、分支与删除、设置窗口、停止
- **tools** — 工具定义与执行：Bash、ReadFile、WriteFile、EditFile、GlobSearch、GrepSearch、WebSearch、WebFetch、Agent、TodoWrite、NotebookEdit、Skill、ToolSearch、REPL

## 统计

- **9 个 workspace crate**（版本统一继承 `rust/Cargo.toml`）
- **二进制：** `toy`、`toy-gui`
- **默认模型：** `claude-opus-4-6`
- **默认权限：** `danger-full-access`

## License

Rust 工作区按既有 MIT 声明发行，见 [LICENSE](LICENSE)；此文件不为根目录上游分析源码重授权，第三方依赖各自许可另列。

候选包构建、来源与验收边界见 [RELEASING.md](../docs/RELEASING.md)；当前 `0.2.0-rc.1` 尚未发布 tag 或公开 Release。

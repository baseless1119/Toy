# Toy

Toy 是一个自用的跨平台 Agent 工具：Rust 实现，包含桌面 GUI（`toy-gui`）与命令行（`toy`）。支持 Windows 与 Ubuntu。

## 特性

- **桌面 GUI**：即时模式界面（eframe/egui），跨平台；设置 API/模型/主题，对话流式渲染 Markdown，工具调用折叠展示
- **自动 token 预算**：接口元数据优先、已知模型规格兜底，分别识别上下文容量与回复上限；预留回复和提示词／工具空间后自动计算压缩阈值，忽略旧配置中的固定 token 数。未知模型明确标注并使用保守预算；Codex 网关由远端管理模型与压缩，Toy 不按本地兜底容量提前压缩。
- **对话分支**：任一消息都可「从这里分支」，生成独立会话，原会话保持不变
- **会话管理**：编辑、删除和重新生成当前上下文，原历史以树修订保留（不是磁盘安全擦除）
- **工具系统**：bash、read_file、write_file、edit_file、glob_search、grep_search（可切换全部工具）
- **自动验证**：修改文件后自动执行验证命令，失败反馈给模型并重试
- **会话持久化**：按项目保存权威树 `<项目>/.toy/sessions/<id>.tree.json`，`<id>.json` 为兼容导出；CLI/GUI 共享无损恢复与上下文编辑
- **GUI 接口网络设置**：可保存 CA 证书路径及此接口直连开关，随自定义服务预设切换；配置后可直接启动 EXE，详见 [证书与直连设置](docs/GUI_NETWORK_SETTINGS.md)
- **协议接入**：默认 Anthropic Messages（`/v1/messages` + SSE），支持 OpenAI Chat Completions；实验性 Codex App Server 网关（`/v2/context` 与 `/v2/turn`）支持新远端会话携带历史文本，GUI 编辑提问创建新分支；不是原生线程恢复／fork，不就地同步压缩，详见 [分支接续边界](docs/CODEX_BRANCH_CONTEXT.md) 和 [使用说明](docs/USAGE.md)

## 快速开始

```powershell
cd rust
cargo build --release -p toy-cli -p toy-gui
```

产物：

| 平台 | 文件 |
| --- | --- |
| Windows | `rust\target\release\toy.exe`、`rust\target\release\toy-gui.exe` |
| Linux/Ubuntu | `rust/target/release/toy`、`rust/target/release/toy-gui` |

运行：

```powershell
.\rust\target\release\toy.exe               # 交互式 REPL（命令行模式）
.\rust\target\release\toy.exe -gui          # 桌面图形界面
.\rust\target\release\toy.exe prompt "解释这个仓库的结构"
```

`toy -gui` 会拉起同目录的 `toy-gui`；如果只单独运行 GUI，也可以直接执行 `toy-gui.exe`。

首次启动 `toy-gui` 后点击右上角「设置」填写 Base URL、Token 与模型即可开始对话。

## 文档

- [docs/USAGE.md](docs/USAGE.md) — 安装、GUI 使用、会话/分支/删除、CLI 参数、环境变量

## 仓库结构

```text
rust/
├── Cargo.toml              # Workspace 根
└── crates/
    ├── agent/              # 轻量对话封装与模型引导辅助
    ├── api/                # Messages / OpenAI / Codex 协议客户端 + SSE 流式解析
    ├── commands/           # 斜杠命令注册表
    ├── compat-harness/     # 上游 manifest 提取工具
    ├── feishu-bridge/      # 飞书长连接机器人桥接
    ├── runtime/            # Agent 循环、配置、会话、权限、提示词
    ├── tools/              # 内置工具实现
    ├── toy-cli/            # CLI 二进制（toy）
    └── toy-gui/            # GUI 二进制（toy-gui）
```

## License

见仓库根目录许可证文件。

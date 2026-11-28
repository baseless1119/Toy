# Toy 0.2.0-rc.1 候选包

**未签名、未完成真实终端／窗口验收的候选产物，不是正式发行。仅用于可信本机、可信项目。CLI／GUI 仍有全权限默认路径，可读写本机文件和执行命令；不是 sandbox。** 不要向不可信用户或项目暴露。校验和用于检测文件变化，不证明发布者身份。

## 包内文件

- `toy`／`toy.exe`：CLI（包括 REPL 与已有 opt-in JSONL）。
- `toy-gui`／`toy-gui.exe`：GUI。
- `BUILD.json`：完整源提交、版本、编译器、target、锁文件、补充许可 manifest 与两份二进制的 SHA256。以这些字段识别具体候选，不只看文件名。
- `LICENSE`：Toy Rust 工作区的既有 MIT 许可，不覆盖根目录上游分析源码或第三方依赖。
- `THIRD_PARTY_NOTICES.json` 和 `licenses/`：解析出的 CLI／GUI 源依赖闭包（含 build／proc-macro 依赖）的 SPDX 元数据和可找到的许可／notice 原文，可能是实际链接代码的超集。`legal_clearance: false` 及 `missing_license_texts` 不是许可审阅通过；公开分发前须核对缺项、字体／图标来源和许可义务。
- `ASSET_NOTICES.md`：内嵌字体、语法／主题数据和生成图标的来源、原始 notice 及许可审阅边界。补充许可原文固定上游 commit 并校验 checksum／SHA256，零缺项不等于法律清关。
- `RELEASE_NOTES.md`：能力边界、迁移及已知限制。

不含 API token、用户配置、项目、会话、日志、Feishu、legacy `agent` 或自动配置脚本。压缩包旁的 `.sha256` 对应整个压缩包。解压得到同名顶层目录，进入该目录再运行：

```sh
./toy --version
./toy --help
```

Windows PowerShell 使用 `./toy.exe --version`。Linux 可用 `sha256sum -c <压缩包名>.sha256` 验证下载；Windows 可用 `Get-FileHash <压缩包名> -Algorithm SHA256` 对照旁边文件中的摘要。

CLI 推荐先显式选择 `--permission-mode read-only`，按需再用 `workspace-write`；这两者也不是 OS 级文件／网络隔离。GUI 没有新增安全默认值，仍只用于可信项目。GUI 设置中配置自己的 API；不要共享 `~/.toy`。源码使用文档位于项目仓库的 `docs/USAGE.md`，请按 `BUILD.json` 的提交查阅，而不是假定最新 main 与包一致。

## 平台要求

- 官方候选 workflow 目标为 Ubuntu 22.04 x86_64 的 GNU/Linux（glibc，非 musl／静态通用包）与 Windows Server 2022 x64 构建的 MSVC 产物。不支持 macOS、ARM 或跨编译。
- Linux GUI 需要桌面显示、OpenGL 驱动及 X11／Wayland 系统库。Ubuntu 可先安装 `libx11-6 libxkbcommon0 libgl1 libwayland-client0 fonts-noto-cjk`；中文字体依赖系统，不随包分发。此列表不是所有发行版的完整安装器，仍须在目标系统运行冒烟。
- Windows 面向 Windows 10／11 x64；需要可用图形驱动，缺少 MSVC runtime 时安装微软 Visual C++ 2015–2022 x64 Redistributable。中文使用系统字体。尚未做干净用户机器／安装器／签名验收。
- 本地构建包的系统与 workflow 不一定相同，详见 `BUILD.json`；不能因为 target 名相同就承诺更旧 glibc 或系统兼容。编译与 `--version` 成功不等于 GUI 可启动。

## 历史与恢复边界

同一会话必须单 writer；禁止 CLI／GUI／Feishu 同时修改同一会话。canonical Session Tree 是唯一历史来源，文本 preview、receipt 和发送消息不代表已保存。树／导出／Feishu 路由不是跨文件事务，没有 fsync／断电恢复或重启 exactly-once 保证。退出／取消后仍须观察实际保存结果；不要盲目重放可能有工具副作用的输入。

保存取证可在启动前显式设置 `TOY_SESSION_TRACE=1`，仅在 store 的文件系统失败时向 stderr 输出 `session_io_failure` JSON（父目录／临时写入／替换／清理阶段、目标／临时路径、写入 pid、原生 OS 错误）。默认关闭，不记录会话正文，不改变协议 stdout、原错误或清理策略；成功保存不输出。路径可能敏感，先将 stderr 重定向本机文件并在分享前脱敏；记录有界不承诺写入延迟或识别持锁者。完整开关、长度限制及覆盖边界见源仓库 `docs/SESSIONS.md`，该诊断不是历史来源或存储事务。

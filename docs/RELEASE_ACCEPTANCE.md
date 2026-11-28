# RC 剩余阻塞项的执行与签核

本表是**待执行规程，不是验收通过记录**。当前不授权候选上传、tag 或公开 Release。
自动化结果见 [RELEASE_READINESS.md](RELEASE_READINESS.md)，依赖分析见
[DEPENDENCY_SECURITY.md](DEPENDENCY_SECURITY.md)。每条签核都必须引用真实证据，不能仅写“已看”。

## 统一记录格式

每个平台／每个候选单独保存：

```text
执行人／UTC 时间：待填
源提交（完整 SHA）：待填
BUILD.json 的 source_commit／target／版本：待填
压缩包 SHA256／二进制 SHA256：待填
获取渠道／原始归档／校验文件：待填
OS 版本／架构／终端或桌面环境：待填
干净用户／非管理员／无源码构建环境：待填
步骤、预期、实际、退出码、脱敏日志或截图：待填
结论：未执行／失败／通过（逐项填写）
未解决异常及负责人：待填
```

不要将 API token、飞书密钥、用户消息、真实项目内容或完整本机路径放入公开记录。
若截图含权限收据／工具参数，先检查并脱敏。不同 SHA 的产物不能拼成同一轮通过。

## 1. 历史 Windows 失败：仍未结案

`89d2e98` 的 `cancel_and_interrupt_after_transfer_keep_recorded_input_and_settle_once`
期望 `cancelled`，实际 `session_save_failed`，但日志没有底层 I/O。另一次 prompt
cleanup 的 OS 32 也没有捕获持锁者。前者的 `.previous` 缺陷修复、后者的 fixture
隔离修复均不能反向证明历史根因；后续绿灯不撤销这两份失败证据。

调查执行者需要：

1. 保留原失败日志、源 SHA、工具链、命令、退出码和原始 fixture 信息。
2. 在独立 checkout／target 下调试，不在用户项目复现；禁止覆盖旧日志。
3. 在新测试进程启动前显式设置 `TOY_SESSION_TRACE=1` 并捕获 stderr 文件（操作方法及边界见
   [保存取证](SESSIONS.md#保存-io-故障取证显式启用)），保留每条 `session_io_failure` 的阶段、目标／临时路径、
   writer pid、原生 kind／OS code；仅新失败可采集，不补造旧日志。当前完整响应断言仍记录
   `session_save_failed` 的底层消息。trace 不能识别持锁者；需要 Windows
   文件系统跟踪时，在运行前启动经维护者允许的 Process Monitor／等效跟踪工具，
   按测试进程树及临时目录过滤，捕获失败操作、目标／临时路径、OS 状态、PID 和句柄时序。
   跟踪工具的权限／安装另行确认，不默认提权。
4. 发现明确故障条件后先写确定性回归，证明旧实现红、新实现绿；不增加超时、重试、
   skip 或 ignore。保存失败仍优先于取消，旧 checkpoint 不丢失。
5. 若原环境／证据已消失，结论应为“无法还原历史根因”，而不是“已修复”。本规程不
   自动将此项降级为可接受风险，也不授权发布。

现有日志已缺失的信息不能通过重新执行历史测试恢复为当时的事实。

## 2. 维护者许可与依赖决定

### 许可签核

审阅 [第三方说明](../third_party/README.md)、`third_party/license-supplements.json`
及 `third_party/syntect-review.json`。必须明确记录：

- 固定版本／来源／原始文本和 SHA256 的一致性，不能将 root license 当作全部资产的统一 MIT。
- Packages 的 Rust 目录许可、C# 内嵌版权／MIT 声明、YAML 完整 MIT notice 的映射；
  包内确实保留这些原文。74 项语法输入清单是技术审查超集，不声称重现了上游 dump。
- 字体的 MIT／Bitstream Vera／OFL／Ubuntu Font Licence 及保留名称条件；未修改／单独销售字体，
  不能因选择 MIT 丢弃 SPDX `AND` 义务。
- syntect 主题来源／notice、生成 T 图标、根目录 artwork 未分发，以及目标分发渠道的义务。
- 结论及审阅人；如需法律意见，由维护者取得。`legal_clearance: false` 不得改为虚构批准。

### 剩余三项未维护依赖

`yaml-rust` 已通过关闭未使用的加载功能移出锁文件；`rustls-pemfile` 已通过
native-root WebSocket／证书栈迁移移除，保留本机证书信任及加载错误拒绝。
这些是实际移除，不是对其维护风险的接受；旧四项／五项审计仍保留原始结论。
剩余 `bincode`、`paste`、`ttf-parser` 必须逐项选择并签名记录：

```text
包／版本／advisory：待填
当前版本／平台／功能的实际可达路径：待填
决定：阻塞并迁移／经维护者审阅接受本次候选的明确范围（待选，不默认接受）
依据／可达输入／限制／替代方案／跟踪项／重新审查触发条件：待填
审阅人／日期／证据：待填
```

任何已知可利用漏洞／unsoundness 均须先修复；此格式不能替代技术门禁，不能新增 advisory ignore。
不能为了消除 PEM 维护提示而静默改变系统证书信任，或将不兼容的字体／序列化实现伪装成兼容补丁。

## 3. Windows／Linux 真实交互（各自独立执行）

仅使用可信的空测试项目和一次性用户配置；提供测试 provider，不使用生产项目或生产凭据。
Linux 要用普通用户的真实桌面／TTY，Windows 要用普通用户的真实终端／窗口。
伪终端脚本、loopback、PE 图标提取、`--version` 和 headless 测试均不能代替这些条目。

### TTY

- 校验解压包和完整 `--version` 身份，确认不是 PATH 中另一份 toy；先查看 `--help`。
- 用 `--permission-mode read-only` 进入交互，验证中文输入／回显、换行、流式输出及 prompt 恢复。
- 在一次性项目以 `workspace-write` 验证需批准的工具：错误／过期批准 ID 不生效，正确 ID
  只批准当前工具；工具不能争抢 stdin。只做可撤销的测试文件操作。
- turn／工具执行中取消或停止；确认只有一个终态，取消之后新输入仍可用，无遗留子进程。
- 保存后退出并恢复同一会话；检查 canonical 树及工具结果，不从显示文本判断保存成功。
- 验证 EOF、退出、保存失败提示。保存故障只能注入一次性目录：Linux 用普通用户移除
  该项目 `.toy/sessions` 的写权限；Windows 对具体 checkpoint 持独占句柄。
  先记录原权限／句柄，再于 `finally` 恢复。不要对真实 HOME 或生产会话操作。
- 故障时必须显式报保存失败，不能显示“取消成功／已保存”；恢复访问后验证未保存状态
  的处理，不盲目重放可能已有工具副作用的输入。拒绝用管理员权限绕过失败。

### GUI 与干净用户机器

- 无源码、无 Rust 工具链的新用户环境中解压并启动窗口；记录所需 VC++／OpenGL／桌面库，
  缺少依赖必须真实记录。不得把开发机的已安装依赖当作干净机器证据。
- 中文／emoji、图标、窗口缩放、项目切换、会话恢复和设置保存正常；每次只开一个 writer。
- 工具执行、停止、权限与收据展示、保存失败、退出／重启后恢复逐项观察。
- 触发受控保存失败后，GUI 必须区分内存中的进度与持久化 checkpoint；不把预览当作已保存。
- 原始窗口截图与实际源 SHA 绑定；启动进程存在或 PE 资源存在不算窗口通过。

### 本机已执行的子项与未通过项（2026-11-13）

基线 `ff52452e50bb2e50b58857c7831e924fef13fac9` 的实际 Windows ZIP
经 hash／解压身份核验后，在隔离 HOME／USERPROFILE、配置和空项目中，用实际 CLI
及一次 loopback provider 创建含中文／emoji 的 canonical tree；实际 GUI 两次启动、
保存窗口截图后正常退出，树 SHA 始终不变。Windows 中文 OCR 两次识别合成会话正文。
证据：忽略目录 `rust/target/local-gui-windows.json`、对应两张 PNG，以及
`local-gui-windows-ocr-v2.log`；报告绑定包／二进制／树／截图摘要。

只记录为开发机真实窗口的脚本子项；没有手工键鼠／工具批准／设置／失败提示验收，
没有完成 emoji 的视觉质量确认，也不是干净机器证明。
迁移源 `3a528d509453bffa7abc491e86e9c72c6e167cec` 的实际最终 ZIP 已独立完成
相同两次窗口启动／截图退出／恢复与树不变检查：
`local-gui-windows-websocket-native.json` 绑定新包／二进制／树／PNG 摘要，
PE 资源也与新包 GUI 二进制摘要相同。但是新图 OCR 经直接 WSL 及一次 native Windows
调用均无输出退出（255／4294967295），原因未知；保留相应 `websocket-native-gui-ocr-*`
日志，不复用基线中文识别结论，不算新图中文／emoji 视觉通过。
图像读取工具不支持当前模型，因此未虚构人工视觉结论。后续源 SHA 必须独立绑定。
Linux／WSLg 实际启动失败 `NoWaylandLib`，本机缺 Wayland 客户端库；失败保留在
`local-gui-linux-v1.log`，不能以 Windows 成功覆盖。
首轮 Windows 探测把只读加载 legacy 会话时不写树误当成失败；随后改由真实 CLI
建立 canonical fixture，不修改产品保存行为。另一次 seed 对不存在 session_id
错误请求而失败，均保留原日志。OCR PowerShell 源编码失败也保留，不算产品缺陷。

## 4. Feishu 实验性验收（声明支持之前）

两二进制 RC 包不包含 Feishu。若要验收实验性部署，在专用租户／测试 chat 中：

- 配置必须有精确非空 `allow_open_ids` 和显式 `allow_danger_full_access: true`；
  不在白名单的真实用户不能触发 provider、工具或 `/new`。
- 顺序发送两个 turn 和 `/new`，验证同一 FIFO、同一会话树，先保存后回复／切换映射。
- 受控保存／映射失败不能发送成功回复或安装新路由；发送失败不能自动重跑 provider。
- 重启后恢复已保存会话；记录真实租户投递／ACK 行为，但不宣称持久投递、重启 exactly-once、
  用户取消入口或退出 drain。不得将密钥／open_id 原值写入公开证据。

## 放行顺序

历史失败调查、维护者许可／风险审阅及上述适用验收未闭合前，不触发上传 workflow。
条件闭合后再冻结同一源 SHA 执行候选构建，下载实际产物、核验摘要并完成下载包验收，
之后才考虑 tag／prerelease。该规程本身不表示任何一条已经通过。

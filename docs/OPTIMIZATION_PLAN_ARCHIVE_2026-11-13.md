# Toy 后续优化方案

> 目标：把 Toy 从“功能较多的 Agent 应用”收敛为可扩展、可解释、可被多种宿主复用的 Agent Runtime。
>
> 本文是持续维护的执行清单。每完成一个阶段，都在“进度记录”中追加日期、commit 和验证结果；新增方案先写入本文，再实施。

## 总体原则

1. **Rust runtime 是唯一事实来源**：CLI、GUI、Feishu、RPC 都是宿主/适配器，不各自实现 Agent Loop。
2. **先稳定核心抽象，再扩展功能**：优先 Agent Loop、Session、Tool、Event、Resource、Permission。
3. **保存原始历史，单独构造模型上下文**：压缩、分支和删除不能破坏可审计历史。
4. **机器接口与人类界面严格分离**：JSONL/RPC 的 stdout 只输出协议数据，诊断写 stderr。
5. **安全默认**：权限、项目 trust、路径保护、取消和超时必须成为 runtime 能力，而不是 UI 特性。
6. **每项改造可验证、可回滚**：小步提交，先添加测试/文档，再切换行为。

## Windows shell-root 原生 fixture 续办（2026-11-13，实施前方案）

- 基线 3a528d509453bffa7abc491e86e9c72c6e167cec 的首次 [run 43490948861](https://github.com/baseless1119/Toy/actions/runs/43490948861) failure：Linux／advisories／Security audit success，Windows Feishu 41/41，但既有 runtime shell-root 测试 ready deadline 10 秒耗尽（146/147，Clippy 未执行）。fresh audit 494 依赖、0 漏洞、3 unmaintained、ignore=[]；保留总体红灯，不重跑 workflow。详细证据 `rust/target/websocket-native-final-evidence.json`。
- 旧 fixture 丢弃 stderr，故无法断定是 PowerShell 启动、shell login 或其他阶段；不把本机绿或猜测当历史根因。只改测试：用当前测试 exe 的 exact 原生子进程，经回环 IPC 确认 ready 后阻塞，父进程检查真实 shell PID 仍活且不同于 native PID，再显式 release；去掉固定 Start-Sleep，不加 sleep／retry／放宽 10 秒期限，不改生产 shell／工具权限／Job Object。
- 父环境不变、一次性 HOME／项目、并行 stdout／stderr drain、失败路径保留路径／PID／输出并 kill／reap root；helper 自身 I/O 有界，不能制造长存活 orphan。保留 shell-root 存活断言，增加 exact 子测试计数、native PID／成功退出断言；Windows 与无 Unix shell fallback 的命令语法明确处理。
- 首轮工作区 Windows 的新 shell-root／runtime 148 项通过；Clippy 指出输出上限 u64→usize 截断，改为 usize 常量和 checked read-limit 转换，无 allow；同轮未修改的 tools 测试进程异常退出 `0xc0000409 / STATUS_STACK_BUFFER_OVERRUN`，当前未获内部诊断，不能以重测通过断定根因或接受风险，保留原日志并与本测试片分开记录。
- 新切片先工作区、再干净 candidate／最终 SHA 双平台六门禁、各 35 Python、严格离线归档和实际包协议探针，首次 CI 独立取证。原 12 个保护路径原字节不变；无上传／tag／Release。前片最终 OCR 两次无输出退出（WSL 255／native Windows 4294967295）如实保留，不称新 SHA 中文或 emoji 视觉通过；基线 ff52452 OCR 与新 SHA 两次真实窗口截图是分别证据。

## 本机验收与依赖迁移续办（2026-11-13，实施前方案）

- 用户授权在本机执行测试并推进开发。基线 `ff52452e50bb2e50b58857c7831e924fef13fac9`，不代填法律签核、不触发上传／tag／Release；原 11 个 tracked 用户路径与 Codex 保持原字节，index 按切片隔离。
- 先对已核验归档解压出的 Windows／Linux GUI，使用隔离 HOME／配置／空项目与合成中文／emoji 会话，运行真实桌面渲染和既有 TOY_GUI_SHOT 截图退出路径；不截整个桌面，不读取生产凭据／项目，不新增 sleep／retry 或放宽截止。截图须实际检查，失败日志原样保留。结果仅对应本机桌面／WSLg，不称干净机器、完整人工验收或真实租户通过。
- 并行调查 Feishu WebSocket／native certificates 栈的维护版本，优先最小迁移消除 rustls-pemfile；保留 native-root 语义，禁止改为 WebPKI-only。先固定版本／API／源码及许可，再修改；覆盖真实本地 WebSocket binary／text／ping／close、断连、payload 上限和 TLS trust／拒绝场景，不能用编译成功冒充租户验收。
- 发现本机真实缺陷先补失败回归再修复；迁移与验收记录按实际证据独立交付。Rust 1.100.0 双平台六门禁、Python／严格归档与首次 exact-SHA CI 不降级。历史根因缺失、其余维护风险、法律批准和无法在本机执行的验收继续分别报告。

### 执行记录

- 已核验 published checksum 后审阅 tokio-tungstenite／tungstenite 0.30.0 及 rustls-native-certs 0.8.5（先调查 0.8.4，实际 resolver 选 0.8.5 后另行核验）。锁 delta 为 12 个新增／9 个移除 registry identities，保留项版本／checksum 不变，实际移除 rustls-pemfile；不加 ignore，不以删锁或 WebPKI-only 消除提示。新栈默认允许部分证书加载失败，故显式配置 native-root connector 并拒绝 reported errors／空根集；HTTP endpoint、调度／权限／canonical tree 未改。
- 新增 5 项 transport 测试，含 6 个 exact 子进程覆盖可信／未知 CA、hostname、missing／empty／partial 根源，真实 TLS／WebSocket loopback 覆盖 binary ACK、heartbeat、text、control-pong、close、坏 protobuf 和原 16 MiB frame limit。父进程不改 SSL 环境，10 秒截止、并发 drain／wait、超时 kill／reap，测试 CA 不安装系统信任。公开 test-only 密钥／证书有明确用途和到期说明。
- 首轮 Windows trusted TLS fixture 未发送 close_notify 导致真实 TLS EOF，补服务器正常 TLS shutdown，保留关闭断言；首次 Linux --offline 缺 openssl-probe 0.2.2，按 published lock checksum 下载公共 crate 后缓存，不冒称此前离线成功。首次双平台 Clippy similar_names／large_futures 红灯通过改变量名及 Box::pin 修复，未加 allow。`release-package-*-websocket-native-worktree-v2.log` 六门禁均通过；早期日志保留。
- 基线 ff52452 的 Windows 实际归档两次窗口截图／恢复成功、树 SHA 不变；Windows OCR 两次识别合成中文正文，不宣称 emoji 视觉质量或键鼠／干净机器验收。Linux 实际启动 NoWaylandLib 失败保留。首轮只读 legacy fixture 错误假设、一次 seed session_not_found 和 PowerShell 编码失败均保留；修测试脚本，不改产品保存／渲染行为。证据 `local-gui-*`，新 SHA 必须重做绑定。
- 文档计划一次 exact-edit 文本未匹配，未改变文件；按实际原文重新编辑。首个干净候选 fbb29f65e0df824ace198e6282f077d92df11452 双平台六门禁、各 35 Python、严格离线包和实际解压 CLI 协议／保存取证通过。辅助包装器传入的 label 未经 WSLENV 到达 Windows Python，误覆盖旧 a5e1c958 的三份 Windows candidate 辅助报告；已按实际 source_commit 转存为 websocket-native 前缀，旧三份报告不虚构恢复。旧实际归档、门禁日志以及 ff52452 最终归档／协议／汇总证据未受影响；详情与现存摘要在 `websocket-native-wrapper-incident.json`。改用显式 CLI label 防止重发；本段补充后重新生成干净候选并重做门禁／归档，不借用首候选结果。
- 第二干净候选的 Windows 首轮 workspace 40/41 失败：trusted TLS fixture 仅等 ACK 即 close，而首 heartbeat 尚可能 ready，得到 Sending after closing；Linux 同轮通过，不覆盖 Windows 红灯。服务器改为确认 ACK 和首 heartbeat 均收到后才发 close，并验证 service／seq／无重复，保留原关闭断言与 10 秒截止；不新增 sleep／retry，不改生产心跳或重连。修正 fixture 的 worktree-v3 双平台六门禁通过，新候选另行完整验证。
- 后续 candidate／最终 SHA、双平台归档与首次 CI 证据使用独立 `websocket-native-*` 命名；未取得的结果不预记成功。法律、三项余留维护风险、历史未知根因、Linux／手工／干净机器／租户验收仍独立待办。

## 本片：保存 I/O 阶段取证（2026-11-13，实施前方案及执行记录）

- 基线 `ad20940259cf7241ba0f94063ee482c710b60fec`：首次认证 run `43430324067` 四项成功，完整证据 `rust/target/fixture-drain-final-evidence.json`；保留更早的远端红灯及未知底层原因。不修改工作区已有 11 个 tracked 用户路径（含两份 workflow）及 Codex，不触发上传／tag／Release。
- 冻结新业务功能；仅补保存错误的诊断能力。显式 `TOY_SESSION_TRACE=1` 才输出有界单行 JSON 到 stderr，标识 create_parent／write_temp／replace／cleanup_temp、目标及临时路径、pid、原始 ErrorKind／OS code；不记录会话正文、工具输入、环境或凭据。路径可能敏感，默认关闭，分享前脱敏。
- 保持 SessionError::Io 内的原生 io::Error 不变，不包装丢失 raw_os_error，不变更 wire／错误码、save 优先级、原生 rename、临时文件清理、保存顺序或双文件非事务边界。trace 写失败不能替代保存错误，不新增重试／sleep／fsync／锁绕过。
- 用纯函数测试检查严格开关、有界／转义记录及坏 writer；用 exact 单测子进程验证真实 create_parent／write_temp／replace 故障及开关两态，避免修改并行父进程环境，并验证原生错误和旧 checkpoint。已有目标锁回归不降低断言。
- 本片独立提交推送，Rust 1.100.0 双平台工作区和干净 SHA 六门禁、各 35 Python、严格真实归档与认证首次 CI；维护者风险／许可批准及真实交互仍待实际执行，不把新取证能力当作旧失败根因。
- 实施：三个 store 写入口及原有 replace／cleanup 失败处接入诊断；SessionError 类型、原生 rename 和清理不变。四个新单测包括九个 exact 子进程场景（两态 × 三种真实错误／成功，以及只读 stderr），原生探针对比 kind／raw code、旧 checkpoint 与父环境不变。评审移除轮询 sleep，改为既有 Tokio 的异步并行 stdout／stderr drain 与 wait；原 10 秒上限不延长，失败 kill／reap。
- 真实失败保留在 `release-package-*-session-trace-worktree-v1.log`：Windows 新测试把期望路径拼成混合分隔符；Clippy 拒绝 naive_bytecount／too_many_lines。修正逐段路径构造和单行断言、拆分测试，没有抑制 lint。v2 及最终异步 fixture 的 v3 双平台六门禁通过（runtime 各 147 单测、JSONL 各 40）。文档检查通过 71 本地链接／23 JSON／18 文档；一次 shell 汇总器因外层 `$` 展开导致空 exit 状态，原文档验证日志确认为成功，该汇总错误不当产品错误。
- 干净候选、最终 commit／严格归档身份、原用户及外部 workflow 字节保护、首次 exact-SHA 远端结果记录于 `rust/target/session-trace-*.{json,log,txt}`；未取得的结果不预记成功。

## 未闭合项续办（2026-11-13，技术修复已验证；历史取证及人工批准未闭合）

- 在 `2133edd` 基线上继续冻结功能；不触发候选上传、tag 或 Release，不覆盖原用户修改与既有失败证据。
- 缩减 CLI syntect 到实际使用的内置语法／主题／Oniguruma 功能，移除未使用的 YAML／plist 文件加载入口；锁文件只能删去不再可达的依赖，不升级任何已有 registry 版本。双平台验证现有渲染与全量门禁后，才记录实际消除的维护提示。
- 按 syntect published VCS 的固定 gitlink 检查 Sublime Packages 全部输入及逐文件授权例外；发现遗漏须补原文、不可变来源和 SHA256，严格打包不豁免。技术资料审阅不冒充维护者法律批准。
- 历史 Windows 失败没有底层 I/O／句柄证据则继续明确未结案；不靠重跑到绿归因。JSONL fixture 在测试 panic 时保留原目录供取证，仍先 kill／reap 子进程；正常测试继续清理。增加真实 Client 正常／panic 分支回归，不更改生产生命周期。维护者风险决定及真实交互验收必须由实际执行者记录，不能生成虚构签字。
- 本片独立提交推送；真实失败、双平台验证及仍需人工参与的项目写入进度记录。

## 当前收尾：保存／许可／远端门禁（2026-11-13，修复及自动化验证完成；公开发布未放行）

- 前片 `c153b3c66c7ea7e1dc75a4e9630e1781189fa850` 已推送；冻结新功能，不触发上传／tag／Release。继续保留原 9 处用户修改及 Codex；共享 CLI main／GUI client 三方隔离。
- 远端认证确认旧 run 实际 Clippy 失败，版本为 Rust 1.100.0；安装同版本复现和修复，不降低 `-D warnings`。Dependabot 完整查询十项均 fixed、零 open，不以旧 HTTP 401／404 继续冒充未知或用本地绿覆盖远端失败。
- 保存先加确定性红灯：无关 `.json.previous` 文件被旧实现删除／其独占句柄导致 OS 5；改为原生 rename 替换，目标锁定的实际 OS 错误／旧内容／temp 清理仍严格验证。不能把新缺陷归因为旧无底层 I/O 的 session_save_failed。
- 许可补充按 published crate checksum／VCS／SPDX、固定 commit 原文及 hash 绑定，打包离线校验；补字体特殊 notice 和 syntect 资产资料，Windows PE 不再嵌入来源不明 PNG。保留 require-license-texts 和法律／逐文件例外的维护者审阅门禁。
- 工作区、独立干净候选及代码提交 `5bf9b9b` 的 Rust 1.100.0 双平台六门禁、各 34 Python 回归与严格真实打包／归档／版本核验已通过。代码提交远端 run `43390144780` 首次执行成功，双平台检查／advisories／Security audit 均通过；零漏洞、ignore=[]，5 项维护提示仍待决策。详见本轮进度记录，不以自动化替代 TTY／GUI／飞书租户验收。

## RC 版本与候选打包（2026-11-13，已完成；公开发布未验收）

- 决定以可信本机工具定位收敛 `0.2.0-rc.1`，CLI／GUI 为主产物，Feishu 实验性且不默认随包发布。冻结新功能，不打标签、不创建公开 release，不把候选包当作已验收发行。
- 统一 workspace／本地 lock 版本与 CLI build 元数据、Windows GUI 字符串版本。不得借版本变更更新 registry 依赖，保留用户原 9 处修改与 Codex；共享 CLI main 继续三方隔离暂存。
- 新增只读权限、手动触发、固定 SHA checkout 的双平台候选构建；包只含两份二进制及显式文档／许可／来源清单，排除配置、凭据、Feishu 和 legacy agent。附 archive／binary SHA256、源提交、工具链、target 与锁文件摘要；校验不等于签名或可复现构建。
- 打包脚本拒绝脏源码，执行 release／locked 构建及隔离 HOME 的本地 `--version` 冒烟；测试使用 fixture 和临时目录。验证工作区与干净提交的双平台六门禁、Python 测试及真实候选包，不用 GUI／真实 provider 替代离线门禁。
- 真实 TTY／GUI、维护者远端 CI／Dependabot 与发布许可审阅仍须单独验收；仅按现有 Rust MIT 声明补全 Rust 许可，不为根目录上游分析源码重授权。

## 发布前收尾：安全入口与干净基线（2026-11-13，已完成）

- 暂停 history/cursor 等新功能；以 CLI／GUI／JSONL 为 0.2.0 候选正式范围，Feishu 暂为实验性。先修复并验证风险，不直接打 tag 或发布未验收产物。
- 从 `d789210` 的独立 detached checkout 执行双平台六门禁，检查是否依赖用户未提交 Codex 等修改；修复后再验证干净候选。禁止覆盖／混入原 9 处用户修改及 Codex 文件。
- Feishu 取消空白名单允许所有人的默认入口：启动必须显式非空 open_id 白名单，并显式确认 `allow_danger_full_access`；接收层同步 fail closed。既有工具权限不假称 sandbox，不新增公网／所有人授权开关；旧配置需要迁移。
- 复查 GitHub CI 和依赖审计的真实状态，无法访问则记录 blocker，不能将本地检查当成远端成功。Windows singlejob，不增加 skip／allow／ignore，不重试到绿。
- Release 打包／tag、真实 TTY／GUI／飞书部署验收另行收尾；本片不扩展多 writer、存储事务或外部扩展。

## Feishu canonical Session Tree 生命周期（2026-11-12，已完成 `d789210`）

- 前片 Skills 已提交推送 `672e52d9802edb7706f8f0a3df792ff63e4513ae`。用户确认目前不需要多宿主共写同一会话，writer/CAS 不作为本片前置；同一会话仍禁止并发 writer。
- Feishu 改用 `load_session_state`／`save_session_state` 与 `resume_session_tree`，完整保留 baseline、archive、分支／旧 tip、typed compaction 与 context revision。仅树缺失时允许 legacy 迁移；坏树、坏映射、既有 ID 缺失不自动另建或回退线性副本。
- `/new` 和 turn 统一在唯一 FIFO worker 执行，worker 独占路由及待保存 canonical 树；新建 candidate 先保存完整树，再保存并安装 chat 映射。新建失败可留下未绑定孤儿文件，不承诺树／export／映射跨文件事务。
- 成功／Runtime 错误都先保存再回复；保存失败显式报错并保留进程内树，下一条同会话输入从该树继续，`/new` 必须先重试旧树保存才能切换。回复发送失败不重跑 provider，不从飞书文本／进度日志重建历史。
- 保持现有 provider／工具／权限边界，不新增 `/cancel`、steering、deadline wire、持久输入账本、重启 exactly-once 或全量事件消费。验证 Runtime 错误／取消 checkpoint，但不声称 Feishu 已提供用户取消入口或流中即时取消。
- 已新增 19 个 scripted provider、文件故障及 bounded loopback 回归，Feishu 共 31 个测试；Linux／Windows workspace tests、strict Clippy、fmt 六门禁全 0（Windows singlejob）。保留真实失败证据与原用户 9 处修改／Codex 文件；共享 USAGE 按备份隔离暂存，交付核验见本片进度记录。

## Skills 渐进披露与来源／信任诊断（2026-11-12，已完成 `672e52d`）

- 前片 REPL 已独立提交推送 `3bf0969b4d0710ce0ee914cd1468f77eef619586`；本片不改 Agent Loop、canonical 树、默认 JSONL wire／调度、工具权限或批准仲裁。
- 保留 `.toy/skills/*.md` 格式，为 descriptor 增加可选 description；共享 ResourceLoader 构建启动索引，只解析有界 frontmatter，不加载／注入 skill 正文。正文由模型显式调用现有 `read_file` 后作为真实工具结果进入 canonical；若 read_file 被 allowedTools 禁用，不自动绕过或激活。既有 `Skill` 工具的 Codex 路径解析是 legacy 独立入口，本片不将它假称统一 registry。
- 显式进程环境 `TOY_TRUSTED_SKILL_ROOTS`（平台路径列表）只授权 canonical 完全匹配的根，不递归授权子项目；不接受项目配置／skill 内容自授权。CLI／GUI 默认不索引未授权项目正文或 description，发出 trust_required 诊断。GUI 中该列表仅适用于匹配项目；不自动发现用户目录、外部 manifest 或执行入口，API 可显式添加用户根并单独授权。
- 来源与冲突诊断保留 project > user、同来源路径排序；同名优先项未授权／损坏时不偷偷 fallback 低优先项。检查 canonical skill 路径在已注册且已授权根的 `.toy/skills` 内，越界 symlink 拒绝；目录枚举、metadata、description、索引和诊断均有明确上限。文件读取仍存在 TOCTOU；此信任控制只决定索引资格，不是所有文件／工具的 sandbox，也不撤销已有 canonical 工具结果。
- CLI 诊断只到 stderr（JSONL stdout 不混文本），GUI 用非 canonical、按会话关联的有界诊断面板；可信索引给出 name／description／origin／path，正文不进初始系统提示。旧全文 API 暂保兼容但宿主不再调用，不把旧 bool trust 当新宿主授权 UI。
- 确定性 runtime 测试及 CLI／GUI bounded loopback 证明初始无正文、显式 read_file 才披露、真实工具 ID／canonical 保存、默认拒绝、来源／冲突、无效／超大 header、Unicode／路径、越界 symlink 和诊断隔离；无需外网、凭据、窗口。Linux／Windows workspace tests、strict all-targets Clippy、fmt 全部执行，Windows 仅 singlejob，不放宽断言／超时／skip／allow。
- 已备份 main/USAGE 与原用户 diff 到忽略的 `rust/target/skills-index-*`；共享文件隔离暂存并逐项核验后独立提交推送。完整统一资源发现、动态 reload、每项目 trust GUI、Feishu 生命周期、writer/CAS、远端 CI／依赖维护仍属后续，不扩大为 Pi 格式兼容重写。

## 交互 CLI 单 stdin／批准仲裁与批次输入：实施前方案（2026-11-12，现已完成）

- GUI 前片已独立提交推送 `2015e87240d14bf6e474d04613c9387f0e73174b`，双平台 workspace 门禁全 0；本片不重做 GUI 或改默认 JSONL/单次 prompt wire。
- REPL 仅一个 LineEditor 所有者，独立输入线程只做终端输入及短锁控制，不移动 Runtime、不创建第二 stdin reader。Runtime 留主线程，控制通道传 Root／旧 slash 命令／退出；busy 普通文本为 follow-up，显式 `/steer <text>`／`/follow-up <text>` 选型，64 queued+transferred，不含当前 owner。
- `/cancel`／空草稿 Ctrl+C 只取消当前并保队列；`/stop` 清未消费输入并拒绝至收尾，`/exit`／`/quit` interrupt 后等待保存；EOF drain 已接受输入但拒绝待批准和未来批准，不因无人回复挂住。idle Ctrl+C 保留原退出含义，带草稿 Ctrl+C 只清草稿。现有 slash 命令忙时拒绝，不把切换会话命令当 prompt；辅助 Runtime 的批准也走同一输入仲裁，工具 stdin 仍 null。
- 批准用唯一单调 ID 的 `/approve <id>`／`/deny <id>` 专用命令，不接受 bare y/yes；等待批准时普通文本拒绝并提示显式输入命令，避免误当 steering。取消／退出撤销对应批准，迟到批准不能命中下一 owner；等待检查当前 RunContext token/deadline。
- 复用唯一 `run_turn_in_batch_with_steering`，完整工具迭代后一条 steering，当前 follow-up 也可成为 owner；recorded≠saved，每 owner 保存后短锁冻结整组结果，再发布终态并退休移交账本，下一 owner fresh token，最后一次 settled。输出／锁／输入故障仍尝试保存，不重放已移交项；设置变更只在 idle 处理，未保存状态不得被会话切换丢弃。
- 增加确定性控制／批准／batch 单测、真实 bounded loopback REPL 黑盒（含工具／取消／EOF），无外网、凭据或窗口。补 Linux/Windows workspace tests、strict all-targets Clippy、fmt，保 Windows singlejob、既有断言/超时，不新增 skip/ignore/allow。
- 已备份 main/USAGE 与原用户差异至忽略的 rust/target/repl-queue-*，共享文件相对备份隔离暂存；用户 CA/Codex/API/GUI/README 改动不混入提交。输入账本非持久、stdout/terminal 背压及回显交错、强杀/断电/多 writer/Exactly-once 不在保证内。

## GUI steering/follow-up 与 canonical 批次收尾：实施前方案（2026-11-12，现已完成）

- 实施前方案：每个 `(project_root, session_id)` 的 worker 独占一个 Runtime，复用 `TurnQueue<T>` 和 `run_turn_in_batch_with_steering`；UI 仅持有短锁控制句柄、预览和非持久收据，不另写模型/工具循环。
- 显式选择 steering/follow-up；64 个 queued+transferred（不含当前 owner），移交不释放额度。Runtime 返回后 recorded；每个 owner 保存后冻结整组结果，未消费项继续独立执行并使用 fresh cancellation token；最终仅一次 settled/SessionFinished。
- “仅取消当前”保队列；“停止”和退出 interrupt 未消费队列、拒绝后续输入，并保留 receiver 等待 canonical 保存。批准回复保持专用通道，停止/退出拒绝当前批准，不把 composer 当批准输入。既有运行中编辑/删除/分支/配置限制、工具 cwd 锁不放宽。
- 测试：确定性 scripted provider 与 bounded loopback SSE，覆盖 owner 关联、完整工具交换、迟到/未 poll、容量、fresh token、取消/interrupt/退出、保存/观察失败、冻结竞争及项目隔离；无需凭据、外网或窗口。
- 交付：先独立完成 GUI，再设计交互 CLI 单 stdin/批准仲裁。保留既有 Codex/API/GUI 修改，共享 client.rs 隔离暂存；双平台 workspace tests、strict Clippy、fmt 在保留用户修改的工作区执行，不冒称干净提交或远端 CI 验证。
- 状态：GUI 已完成，见 `2015e87` 及下方验证记录；交互 CLI 由独立后续切片交付，不混在 GUI 提交中。

## 分阶段路线

### Phase 0：收敛事实来源与工程基线

- [x] 建立本方案和架构说明。
- [ ] 明确 `rust/crates/runtime` 为唯一 Agent runtime。
- [ ] 梳理并合并 `rust/crates/agent` 与 `runtime` 的重叠职责。
- [ ] 将根目录 `src/` 明确为兼容/分析代码，移除“与 Rust 运行时保持一致”的模糊要求。
- [x] 建立 CI：`cargo fmt --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`（Linux + Windows，锁定依赖）。
- [x] 已有 JSONL、会话路由/保存、实时流和查询的 hermetic CLI 黑盒回归，并纳入双平台门禁。
- [ ] 补充 workspace 架构边界测试，防止宿主重新引入模型/工具循环或展示历史反向写入。

### Phase 1：稳定 Agent Kernel 与事件协议

- [x] 已有共享 `ConversationRuntime`、`AgentEvent`、context-aware `ApiClient`/`ToolExecutor` 和实时文本回调基础。
- [ ] 完成公共 API 生命周期/错误边界的稳定化及 legacy agent 重叠职责收敛；不把当前基础当作所有宿主已统一。
- [x] `RunContext` 已提供 session/run identity、cwd、取消 token、deadline/timeout 和 cooperative cancellation。
- [ ] 评估是否需要进一步统一 event sink 封装；当前由方法显式传入，不为字段对齐而破坏 API。
- [x] CLI/GUI provider 的实时文本回调复用 Runtime 事件，完整返回消息才写 canonical 历史。
- [x] Feishu 完整会话树生命周期、唯一 worker 路由、先保存再回复、失败树保留与恢复。
- [ ] 补齐 Feishu 全量事件消费与用户取消等输入契约，继续收敛宿主收尾差异。
- [x] 已有 context-aware 工具取消/超时、结构化结果、大输出保存和 Windows foreground Job Object 清理。
- [ ] 完善逐工具增量输出及取消覆盖；legacy/background/MCP 不冒称已具备相同进程树保证。
- [x] Runtime-only opt-in 内循环 steering API 与回归已完成（`5be7fdf`）。
- [x] 确认 [宿主 steering 契约](STEERING_HOST_CONTRACT.md)，完成 JSONL --inner-steering opt-in、recorded/receipt 和保存后冻结整组结果；默认仍按完整 run_turn 调度。
- [x] 将同一契约接入 GUI/交互 CLI，落实输入、停止/退出及批准仲裁；非 Pi RPC 兼容声明。
- [ ] 继续梳理验证、权限、hook、compaction 的组合边界；可变 middleware/Extension 不作为已完成能力。

### Phase 2：Session Tree 与可靠持久化

- [x] 从 `Vec<ConversationMessage>` + `archived` 演进到带 `id`/`parent_id` 的权威 Entry Tree，并在 CLI/GUI 恢复/编辑/保存中保留完整树。
- [x] typed compaction/context revision、model change、system event 已进入权威 Entry Tree。
- [x] 已有 restore/resume/fork、active branch 和分支 metadata API；CLI/GUI 保留完整 typed 前缀与归档。
- [ ] 补齐宿主分支导航、clone 管理和独立 branch summary。
- [x] version 2 无损树及旧线性/展示树迁移已实现；坏树不静默回退。
- [ ] 按性能/恢复需求评估增量存储；当前为整树替换，不为模仿 Pi JSONL 强制重写。
- [x] session 写入使用临时文件，避免直接覆盖原文件；已有重复保存、替换读取和临时文件清理回归。
- [ ] 完整覆盖 Windows 替换失败恢复、双文件修复、崩溃/断电恢复与跨进程 writer/CAS。
  - 树优先保存不是双文件事务；导出失败时树可能已提交，不能承诺失败自动回滚。若需要多宿主共写，本项立即前置。

### Phase 3：ResourceLoader、Skills 与 Extensions

- [x] ResourceLoader 已有 descriptor、按需单资源读取与 trust 基础 API。
- [ ] 补齐 settings/instructions/skills/prompts/MCP/extensions/themes 的统一发现、来源、冲突和优先级诊断。
- [x] 为 Skill descriptor 增加 description，CLI/GUI 启动只注入已授权索引，正文显式调用现有 `read_file` 后加载。
  - 首片使用进程环境 canonical 精确根授权、有界来源／冲突诊断；不代表完整 trust UI、自动用户根发现、动态 reload 或统一 registry，见 [SKILLS.md](SKILLS.md)。
- [x] 可信 manifest 显式绑定进程内工具及观察型 AgentEvent hook，接入真实 runtime；原子 reload 与结构化诊断。
- [ ] 扩展生命周期覆盖 session、context、model、tool、compaction 和 UI（可变 hook、加载/卸载与宿主 UI 仍待完成）。
- [ ] 支持 project-local resource 的 trust 和 reload。
- [ ] 建立资源冲突、优先级和来源诊断。

### Phase 4：结构化接口与多宿主

- [x] 提供严格 JSONL event mode（首版 run/cancel、生命周期与工具事件，见 `JSONL.md`）。
- [x] 单 Runtime 长驻 JSONL、运行中 cancel、64 pending 的 steering/follow-up/interrupt 及整批 AgentSettled 已实现。
- [x] 显式 existing-only managed ID 路由、可选实时文本进度、只读 get_state/get_capabilities 已实现；状态明确 checkpoint_only，不是完整实时历史。
- [x] JSONL 内循环 steering 宿主契约首片已实施：显式开关、当前 owner、64 queue+transferred、recorded/receipt、冻结终态；默认协议/调度/查询形状不变。
- [ ] 补齐完整历史/增量游标、message/block 标识与完整结束事件、wire 会话/分支管理；wire deadline 单独设计。
- [x] CLI/GUI 已在现有 turn 路径保留 canonical 会话树并通过共享 Runtime 执行。
- [x] GUI 会话独立 steering/follow-up 队列、每 owner canonical 保存／整组冻结、停止/退出与批准仲裁。
- [x] 交互 CLI 单 stdin／批准仲裁及运行中 steering/follow-up 输入；辅助 slash Runtime 也不增加 stdin reader。
- [x] Feishu canonical 树持久化/恢复与 `/new` 串行路由，非持久输入账本或事务保证。
- [ ] 未来 Web/RPC UI 独立设计，不等于当前已接入。
- [ ] 继续收敛渲染职责，防止 Markdown、工具卡或流式预览成为历史来源。

### Phase 5：安全与可观测性

- [ ] 增加路径白名单/黑名单和敏感文件保护。
- [x] 已有 foreground context-aware shell timeout/cancellation 及 Windows Job Object 清理基础。
- [ ] 分别审查 sandbox、REPL、legacy/background/MCP 的权限/进程清理边界；Job Object 不是 sandbox。
- [ ] 默认权限从全权限调整为可配置的安全模式。
- [ ] 增加 `/doctor`、配置来源解释、context budget、tool timing、cost 诊断。
- [x] 精确 TOY_PROCESS_TRACE=1 提供不记录 prompt/工具 payload/凭据的 stderr 进程阶段诊断。
- [ ] 继续完善结构化运行指标与来源/成本诊断；不将单项 trace 等同完整可观测性产品。
- [x] 修复锁文件当前可识别的已知漏洞/unsoundness，并建立定期 RustSec 审计；未维护依赖继续独立跟踪（见 `DEPENDENCY_SECURITY.md`）。

## 当前执行策略

### 当前排序（2026-11-12 Pi 源码复核后）

本轮评估和范围证据见 [PI_COMPARISON.md](PI_COMPARISON.md)。共享实时文本流、只读 RPC 状态/能力发现、Runtime 内循环 steering 及 JSONL 显式 opt-in 首片已落地。已确认 [宿主 steering 契约](STEERING_HOST_CONTRACT.md) 中的开关、incorporation receipt 和停止语义；GUI 会话独立输入队列、每 owner 保存／整组冻结、停止／退出与批准仲裁已接入；交互 CLI 单 stdin／批准仲裁及运行中输入也已完成，Skills metadata-only 索引、显式读取及来源／信任诊断首片也已实施。Feishu canonical 树生命周期首片已完成；当前冻结新功能，优先处理 [发布门禁](RELEASE_READINESS.md) 的安全入口、干净候选、远端核验、构建及人工验收。只读历史/游标和独立会话管理进入后续 backlog，不作为 0.2.0 前置。跨进程 writer 保护是 Toy 的独立可靠性需求：若需要多个宿主共享写同会话，立即提升为前置任务；未实现前继续禁止并发写同会话。用户确认目前不需要多宿主共写，writer/CAS 暂不前置；双文件恢复/断电、Feishu 用户取消／全量事件消费、wire deadline 单独设计，不为“对齐 Pi”自动执行扩展或扩大路径权限。

### 初始阶段执行顺序（2026-04-01，历史方案）

1. **先稳定跨平台工程门禁**：用 Ubuntu WSL2 覆盖 Linux-only 测试和 Clippy，优先清理 runtime/api/tools 的真实阻断项；GUI lint 分批处理，不用全局 allow 掩盖问题。
2. **落地 JSONL 宿主 runner**：新增 stdin 一行一请求、stdout 一行一响应/事件、stderr 诊断的长驻适配器；明确 `agent_end` 与 `agent_settled`，补充取消、超时和 malformed input 黑盒测试。
3. **接通 Extension 生命周期**：将 manifest registry 接到 runtime 的 tool/event registry，只注册已信任且校验通过的声明，未知 tool/event 结构化拒绝。
4. **补齐 Session Tree 收尾**：resume/fork/active branch 元数据联动、并发保存锁和崩溃恢复测试。
5. **最后处理安全与可观测性**：路径保护、敏感文件防护、`/doctor`、配置来源、tool timing/cost 摘要，以及 Dependabot。

当前切片：CLI/GUI 恢复、配置/输出模式 Runtime 重建、编辑/删除/重新生成、压缩和保存已整体采用完整 Session Tree；GUI 停止/退出等待 canonical worker 收尾，失败状态按项目/会话保留，不再从显示文本拼造历史。完整 API、格式版本、外部路径及失败/安全删除边界见 [SESSIONS.md](SESSIONS.md)。JSONL 已增加显式既存托管 ID 路由、可选实时文本进度、只读状态/能力发现及 opt-in 内循环 steering；下一步按上面的重新评估推进，而非把初始方案当成未完成清单。并发写保护、双文件事务和 Windows rename 崩溃窗口仍待独立设计。Windows Job Object 已完成且不等于 sandbox，legacy background/MCP 生命周期、外部扩展加载/schema/可变 hook 继续独立跟踪。

- 每次只推进一个可独立验证的小切片。
- 不重写或覆盖用户已有的未提交修改。
- 提交时只包含本次改造相关文件，不把工作区其他修改混入 commit。
- 在本机缺少 Rust 工具链时，至少完成静态检查、代码审查，并明确记录未执行的命令。
- 推送前检查 commit 文件列表、分支和远端，避免误推送无关工作。

## 进度记录

### 续办远端红灯：fixture 正常退出与清理诊断（2026-11-13，本地工作区已验证）

- 前片 `eac8a0c9e7c1dd8b2e15d38b51aef0a0881e8fa5` 已推送，exact-SHA 首次 [run 43427380354](https://github.com/baseless1119/Toy/actions/runs/43427380354) 为 failure：Linux、advisories、Security audit success；Windows JSONL 39／40，新 `client_cleanup_retains_only_failed_fixture` 的正常分支目录仍存在，exit 1，Clippy 未运行。保留完整认证 API／日志，不重跑 workflow 到绿。该提交本地双平台六门禁、严格离线包／全部许可 hash 与身份实际通过，不能覆盖远端红灯。
- 旧测试 fixture 的 remove_dir_all 结果被丢弃，新失败没有底层 I/O，不能声称已知持锁者或归因于历史保存失败。本片先补失败时的真实 OS 错误／kind／目标和 child pid 诊断；正常分支先读取能力响应确认 host 已初始化，再使用既有有界 finish 走 EOF／退出成功／stdout 和 stderr drain。保留“成功目录必须删除”断言；panic 分支仍对实际运行中的 host 展开、kill／wait 并验证文件证据保留，不增加 sleep／期限／重试／skip。
- 同一远端的 fresh 全锁扫描：RustSec DB `4ef2df8e806a65e2f1ecc14f56f51249062b23d6`，491 依赖，0 vulnerabilities，4 unmaintained，ignore=[]；已证实 yaml-rust 提示随锁文件移除。仅安全审计通过，不代表整个 workflow 通过，更不代表维护者批准。
- Commit：`test(jsonl): drain normal fixture before cleanup`（本片独立标题，父提交 `eac8a0c`）。Rust 1.100.0 双平台工作区六门禁全部 0，日志 `release-package-*-fixture-drain-worktree.log`，JSONL 保持 40 项。只改测试 fixture 与四个状态文档；未改变生产代码／wire／权限，未增加 sleep／超时或弱化删除断言。独立干净交付 SHA 的验证／远端另核验，不能提前声称成功；原清理错误及历史持锁者仍未知。保留用户修改，未触发上传、tag 或 Release。

### 未闭合项续办：功能裁剪／逐文件 notice／失败取证（2026-11-13）

- Commit：`fix(release): trim unused loaders and retain blocker evidence`（本片独立提交标题；hash 见 git log），父提交 `2133edd`。不改生产保存／取消／wire／权限／canonical 生命周期，不触发上传、tag 或 Release。
- CLI syntect 只启用内置语法／主题和 Oniguruma；新回归保留 Rust／C#／YAML 语法、完整高亮输入及所选主题。锁文件精确删除 `yaml-rust 0.4.5`、`linked-hash-map 0.5.6`、`plist 1.10.3`、`quick-xml 0.42.0`、`time-macros 0.2.32`，其余版本／checksum 不变，没有新增包。`RUSTSEC-2024-0320` 随包移除，不加 ignore；另外四项技术可达性及迁移分析见依赖安全文档，未伪造维护者风险接受。
- 从固定 Packages gitlink 的原始 archive 技术检查 1,219 文件，清点 74 项 `.sublime-syntax` 输入，依据 pinned Makefile／gendata／loader 记录 notice 映射。发现遗漏的 Rust 目录 MIT 原文、C# 内嵌版权／MIT 声明及 YAML 完整 MIT notice，原文件逐字节补入 manifest 并随包复制；完整输入及 SHA 在 `third_party/syntect-review.json`，不是重现 dump 或法律清关。C# 原文第 21 行的空白原样保留，暂存 whitespace 输出仅此一项；其余路径严格检查通过，不改上游文件消除告警。
- JSONL Client 原 Drop 会在断言 panic 后删除全部 fixture。现在仍先 kill／wait，再于 unwind 保留目录并打印位置／child pid，正常测试继续清理；真实 Client 正常／panic 两分支回归使 JSONL 共 40 项。仅测试侧取证改动，不假称它恢复了 `89d2e98` 当时已删除的目录或补回缺失 I/O，历史保存失败及 prompt OS 32 具体句柄归属仍未结案。
- Rust 1.100.0 工作区双平台六门禁通过（`followup-worktree-v5`），Windows singlejob；各 35 Python 回归通过，新增逐文件 notice 的 CRLF／空白和 percent-encoded C# URL 在两种归档中原样保留且 `legal_clearance=false`。首次 Rust 测试缺模块作用域导入导致 E0433；后续 Clippy assert_is_empty／fmt，以及取证回归的 Debug 格式／manual_assert 红灯均保留并逐项修正，未加 allow、skip、ignore 或放宽断言／期限。
- 独立干净候选 `864832798d2d34b49028cfdd2e33c6713373ef50` 双平台六门禁与各 35 Python 回归全部通过，原生 release／locked／offline／require-license-texts 构建成功。Linux 300／Windows 292 个包，各 564 份许可资料、零缺项；逐份 hash、完整 payload 白名单、manifest 摘要、解压后隔离 HOME 的 CLI 完整身份验证通过。实际 metadata 严格重建成功，篡改 published SPDX 必须拒绝且无归档／checksum。证据 `release-package-*-followup-clean.*`、`followup-archive-{linux,windows}-clean.json`。后续仅补验证文档，执行源／lock／manifest／notice 与该候选保持一致。
- 辅助全平台 offline metadata／cargo-tree 检查分别遇到本机缓存缺 `futures 0.3.34`／`js-sys 0.3.107`，保留真实失败，不当作依赖不存在；实际支持 target 的检查及严格打包成功。Linux／Windows inverse tree 均没有 paste 的活动路径，锁文件仍有 wgpu-hal → metal → paste；不能据此声明全平台或整锁文件无风险。shell 汇总器一度被外层展开成空退出码，两个原始 unittest 日志均为 35 passed；不把汇总错误说成产品失败或重跑到绿。
- 原 9 处用户修改及 Codex 保留；共享文件未整文件暂存，既有 snapshot 的三方正反 roundtrip／原 diff 片段／index SHA 核验通过。本片仅 16 路径。新增 `RELEASE_ACCEPTANCE.md` 给出历史取证、逐项风险／许可签核及真实终端／窗口／干净用户／租户步骤，所有人工字段待填；自动化和技术资料补齐不替代真实执行者签核。
- 已证明的远端状态仍是前片 `2133edd`／`5bf9b9b`；本片推送后另做认证 exact-SHA／首次 attempt 核验，不能预先填绿。无需为事后绿灯无限追加纯文档提交。公开分发继续 fail closed。

### 交付核验：代码／严格归档／认证远端（2026-11-13，自动化完成；发布未放行）

- Commit：`docs: record verified release blocker gates`（本验证记录独立提交标题），代码前片 `5bf9b9ba6844fb34cea52fcce7497a73fa222acb` 已推送。本片仅更新计划、readiness、依赖安全及 RC 说明四个文档；不修改已验证执行源、依赖、wire 或 canonical 生命周期，不纳入原 9 处用户修改及 Codex。
- 已交付代码的独立 checkout 再次通过 Rust 1.100.0 六门禁、各 34 Python 回归、真实 `--release --locked --offline --require-license-texts` 归档与解压身份／完整白名单／569 份 hash；Windows PE 版本及实际图标提取通过。日志为 `release-package-*-blockers-head-final.*`。Linux 12,956,154 bytes／SHA256 `3d21c7ddc4ee2f05f371440ff83598757f2f4237334c7ba5756eb5a2aaad8d34`；Windows 11,805,094 bytes／`bdfd30d94d57b545ba5657df2a71eac6463e27d26934b55434e3a0411c0015b7`，均仅本地审阅、不分发。
- 认证 [run 43390144780](https://github.com/baseless1119/Toy/actions/runs/43390144780) 的 exact head_sha／run_attempt=1：Linux、Windows、advisories、额外 Security audit 全 success。下载日志确认两平台实际 Rust 1.100.0；RustSec DB `af7b3ec33460b8e2de8d422e16d628518891a519` 零漏洞、ignore=[]，5 项 unmaintained 保留。再次全状态、无分页 Dependabot 查询仍为十项 fixed、零 open／dismissed；表中各 ID 与 JSON 对照。证据 `release-blockers-remote-code.json`／`release-remote-43390144780/`；下载重定向未带 Authorization。监控器首次假设仅三个 workflow jobs，实际 API 还返回 audit action 的 Security audit job，故本地完整性断言报错；改为明确要求四项 success 后核验同一已成功 run，无 workflow 重跑或放宽产品门禁，原日志仍保留。
- 文档与执行源身份分开：上述已证明的是代码提交 `5bf9b9b` 的远端状态，不先称本记录提交的后续 CI 已成功。历史 `89d2e98` 保存失败无底层 I/O／具体句柄，仍不结案；新 prompt cleanup OS 32 的具体句柄归属也未捕获，不用修改后的绿覆盖原红灯。许可法律／资产逐文件例外、五项维护风险、真实 TTY／GUI／干净机器／飞书仍待维护者验收；未触发上传 workflow／tag／Release。

### 发布阻塞：原生保存替换／许可来源／Rust 1.100 门禁（2026-11-13）

- Commit：`fix(release): close native save and license-text blockers`（本片独立提交标题；hash 见 git log），前片 `c153b3c66c7ea7e1dc75a4e9630e1781189fa850`。不变更 wire、Agent Loop、权限、调度或 canonical 唯一事实来源，不创建 tag／公开产物。
- 远端证据：既有非交互凭据认证 private 仓库成功，完整 all-state Dependabot 查询返回 #2–#11 十项全 fixed、零 open／dismissed，详见依赖安全文档与忽略的 `release-blockers-dependabot.{json,log}`。旧 run `43375966700`／`43368291087` 的双平台 tests／Security audit 成功但 strict Clippy 失败；下载日志实际是 Rust 1.100.0，新 lint 为 map_unwrap_or。本机补装同版，两平台逐轮暴露并修复 15 条链，fallback 值不变；不新增 allow／skip／ignore。保留 v1／v2／v3 所有红灯日志。
- Windows 红灯先证实 `.json.previous` 兄弟被误删、独占句柄导致保存 `Io(OS 5, PermissionDenied)`，不是根据后续绿猜测。删除 backup dance，直接 std::fs::rename 替换；三个新回归覆盖无关文件、独占兄弟和真实目标锁定。目标锁错误必须等于本平台原生替换探针的 raw_os_error／kind，旧 checkpoint 不变且清理 temp。首次新断言固定 32 不适用于原生替换，修正为探针比较而非忽略错误；初始失败日志仍保留。Runtime fixture 加 nanos＋atomic 序号与排他目录。原 `89d2e98` 取消回归无底层错误，不能认定同因，继续列发布阻塞。
- 首个干净候选 `194dc7d19e1ef53b78184c952413ca47207245e0` 的 Linux 六门禁／严格真实打包通过；Windows tests=101（Clippy／fmt=0），143 项 Runtime 中 prompt 配置测试 cleanup 报 OS 32，因此没有启动 Windows 打包。代码审查发现该 fixture 临时改变整个并行测试进程 cwd／HOME，局部 mutex 不能保护无锁的其他子进程启动；不宣称已捕获该 OS 32 的具体持锁进程。改为原测试在独立单测子进程设置 cwd／HOME／TOY_CONFIG_HOME，10 秒有界等待／超时回收，保留两项原断言并新增 child 确实执行恰好一项且无 ignore、父 cwd／HOME／TOY_CONFIG_HOME 不变的断言。生产 prompt API 不改。修改后工作区六门禁各 0（`blockers-worktree-v3`），不是原样重跑到绿；原 v1 失败日志／旧候选保留，不归因为历史 session_save_failed。
- 补入 22 个精确 crate 版本的离线补充资料，含原 20 个缺项及 epaint_default_fonts／syntect：lock checksum、published VCS commit／subdir、repository／SPDX、固定 raw URL、每份原文／资产 SHA256。保留原始版权、GPU 实际 MIT／Apache 文本、hexf CC0 声明和官方 legalcode。字体 Hack／emoji 特殊 notice 不再漏收，字体四资产和 syntect 四 dump 校验，后者附四个固定 gitlink 来源 notice。字体 SPDX 复合 AND 不能选择 MIT 来抹掉其余义务。`.gitattributes` 对 vendored 原文禁换行转换。
- 初次真实 metadata 校验拒绝复合字体 SPDX（不能简单按 OR 拆分），证据在首轮调用输出；修为复合表达式仅准原样保留，另加不可删 AND 条款回归，不放松字体条件。真实 Linux 闭包 305 包、Windows 297 包均各 569 份原文／notice，缺项为零且全部复制 hash 复核；补充包各 21／22。字体与 syntect 的来源说明以 ASSET_NOTICES.md 入包、manifest SHA 入 BUILD.json，legal_clearance 保持 false，Sublime 逐文件例外等仍待维护者审阅。
- Windows executable icon 改为本仓库 MIT 代码生成 32px 蓝白 T 的 ICO，不复制根 assets PNG；跨平台确定性测试验证 header／尺寸／像素／透明 mask。运行时外部图标查找不改，根 artwork 不随包分发。新增 Python 正反例覆盖 checksum／VCS／SPDX／repository／固定 URL／路径逃逸／文件上限／字体 notice／资产篡改；严格缺许可拒绝仍有回归。
- 工作区在 Rust 1.100.0 的 Linux／Windows workspace tests、strict all-targets Clippy、fmt 六项全 0（Windows singlejob），`release-package-*-blockers-worktree-v3.log`；Python 两平台各 34 个通过（`release-blockers-python-*-v4.log`）；新增 parent-symlink 分支测试首次因 fixture 引用未导入 mock 名称报 NameError，改用已有 patch 导入后通过，原失败日志未覆盖。
- 三方隔离暂存通过：原 7 处非共享用户文件及 Codex 字节不变，共享 CLI main／GUI client 的原始 diff 片段精确不变，正反 merge roundtrip 与 index blob SHA 均一致；未整文件 add 共享文件。原版 InspiredGitHub LICENSE／hexf README 自带的两处 EOF 空行作为未经修改的上游原文保留，完整 git whitespace 输出仅此两项；其余路径检查通过，原文逐份 SHA 另行严格核验，没有改 Rust fmt／tests／Clippy 门禁。
- 最终执行源候选 `aafa059dc9ee98d4a95adf3918cdb5f5779cbbbf` 双平台六门禁全部 0、各 34 Python 回归通过；真实原生 `--release --locked --offline --require-license-texts` 构建与归档通过。每平台 569 份原文 hash、补充 manifest 摘要、白名单及解压后隔离 HOME 的 CLI 完整版本身份均验证；以实际 metadata 严格重建成功，篡改 published SPDX 则失败且无 payload。Linux tar.gz 12,956,614 bytes／SHA256 `b9e20c8a51fb7fa4e8b863b6c94aa3598c7e65c54ad2b88d6e524d26b7f7a3dd`，Windows zip 11,805,096 bytes／`4a7fa2d1a15e90862a3537ff84a42df65c840a3ec3be6a41c66b4aecba62f0d9`；均仅本地审阅、不分发。Windows PE 版本及实际提取图标的 32px／蓝白像素／透明角也通过。证据 `release-package-*-blockers-clean-v2.*`、`release-blockers-gui-resource-clean-v2.log`；之后只补验证文档，源代码／manifest／资源与此候选保持一致。
- 本片推送前新远端 CI 尚无证明；提交推送后仍须认证核验，不触发候选上传 workflow。
- 边界：十个安全告警 fixed 不代表五项 unmaintained 已修或已获维护者风险批准；不承诺 fsync／断电／跨文件事务／多 writer／exactly-once。公开上传、许可最终审阅、真实 TTY／GUI／干净机器／飞书租户验收仍未放行。

### 收尾复验：JSONL fixture 隔离与诊断（2026-11-13，补片完成；原失败未闭合）

- 前片 `89d2e98` 已创建本地提交，尚未推送或发 tag；最终 HEAD Windows workspace tests 出现真实失败：`inner_steering::cancel_and_interrupt_after_transfer_keep_recorded_input_and_settle_once` 得到 session_save_failed 而非 cancelled，37／38 JSONL 测试通过，exit 101；同轮 Windows Clippy／fmt 与 Linux tests／Clippy／fmt 通过。保留 `release-package-workspace-windows-head-final.log`，不以旧候选成功或重跑替代失败。
- 原断言只打印 error.code，失败时 Client Drop 已清理临时目录，没有足够资料确定底层保存错误。检查发现 fixture 仅用 pid＋时钟并 create_dir_all，不能证明并行同时间戳下项目独占；改为进程内 AtomicU64 序号并 create_dir 排他创建，新增固定相同时间戳／32 线程的确定性隔离回归。取消断言保持原值／期限，增加 workspace、interrupt 与完整错误响应，不再丢失最关键诊断。
- 这只修复可确认的测试隔离弱点，不修改 Runtime／保存策略／取消语义，不证明原 session_save_failed 就由目录碰撞引起。原底层 I/O 原因仍是未闭合发布阻塞项，后续新门禁通过也不能自动把它标已修复；不放宽 deadline／断言或新增 skip／allow，不重试同一失败到绿。
- 修改后的工作区与独立干净候选 `39ba5b9a3188bfa1dc8d2265bae38b9c6b4d36a0`（不推送）均通过双平台六门禁，JSONL 共 39 个；干净候选各 17 个 Python 回归、真实 release／locked／offline 构建、归档全 payload／SHA／解压 CLI 版本与实际许可资料严格上传拒绝验证通过。执行源文件与补片暂存相同，之后仅补验证文档。不能据此结案原底层保存失败。
- 补片恰好 5 路径（fixture／断言 2，计划／readiness／候选说明 3），不修改已完成的打包实现；两片累计 16 个不同路径。补充候选说明中的原失败及许可硬门禁，避免包内文档隐瞒已知问题。原 9 处用户修改与 Codex SHA256 保持，不纳入交付。

### RC 版本与候选打包：验证记录（2026-11-13，已完成）

- Commit：`build(release): prepare verified 0.2.0-rc.1 candidates`（本片独立提交标题），前片 `d02e08783ec1f992e7f57bb34362f9f2ee870514`。冻结可信本机工具范围，只构建 unsigned candidates，不创建 tag／公开 Release。CLI／GUI 为两份主产物，Feishu 及 legacy agent 不随包发布，用户 Codex／CA 修改不纳入。
- workspace 与 9 个本地 lock 包改为 `0.2.0-rc.1`；逐项比较其余 487 个 registry 包的版本／校验和／依赖均不变。CLI build 日期改为独立 `TOY_BUILD_DATE`（未提供则 unknown），不再冒用固定 prompt 日期；prompt 日期策略不变。packager 显式注入 SHA／target／UTC 日期并验证本地 `--version`；GUI Windows FileVersion／ProductVersion 字符串保留 prerelease，数值四段无法表达 rc。
- 手动 workflow 仅 contents:read，checkout immutable SHA；Ubuntu 22.04 与 Windows Server 2022 原生 x64，Windows singlejob，先 Python 回归与六门禁，再 release／locked 构建并上传 14 天临时 artifact。没有 tag／publish 权限或命令。YAML 已用既有缓存 yaml-rust 单独解析并检查手动触发、权限、SHA 与两个 matrix 目标；这是结构检查，不是远端执行。
- Python packager 拒绝 dirty／untracked 源码、稳定版冒充 RC、跨编译、缺失二进制、不安全输出及覆盖候选。仅复制两份 bin 和明确文档／许可清单，不递归复制工作区；SHA256 绑定归档／二进制／锁文件与源 SHA。不等于签名、可复现构建、安装器或 sandbox。Rust MIT 文件只补现有 workspace 声明，不重授权根目录分析源码；依赖许可资料为含 build／proc-macro 的闭包超集，缺原文显式记录，legal_clearance=false。
- 新增 17 个 Python 测试覆盖双格式 payload／checksum、执行位／匿名 tar metadata、重复输出、缺二进制、许可缺项／越界／来源、闭包选根、版本四字段、dirty／untracked、非法版本／SHA、输出 fail-fast 与 subprocess 错误。初轮 Windows 15 测试中 Linux tar 执行位断言失败，原因是 Windows chmod 不能赋 Unix execute bits；修正归档 filter 显式设置 bin／目录 0755、其他 0644（不放宽断言），之后两平台 16 个测试全通过；发现真实许可缺项后新增第 17 项，验证 require-license-texts 拒绝归档／checksum，补齐 fixture 后同一门禁放行。工作区双平台六门禁全部为 0，无新 skip／ignore／allow。
- 独立干净候选 `9349ac498dcb1d91b36838b19a073bc2ddcb852b`（只用于本地验证，不推送）双平台六门禁全 0、Python 各 17 测试全通过；其后仅补验证文档，全部执行源文件／manifest／lock／资源／脚本与交付暂存一致。两平台真实 release／locked／offline 构建成功，归档 SHA、全部 binary／许可原文 SHA、payload allowlist、匿名 tar metadata、解压后隔离 HOME／null stdin／10 秒 CLI `--version` 均验证成功；不是 GUI／TTY／provider 验收。Windows GUI 实际 FileVersion／ProductVersion 均读取为 `0.2.0-rc.1`。首个 inline PowerShell 检查受外层 shell 展开 `$v` 影响报 EmptyPipeElement，未更改源码／index；改用明确 `.ps1 -File` 后执行相同断言通过，未放宽检查。
- 许可清单真实暴露新发布阻塞项：Linux 闭包 305 个第三方包／522 份许可原文、Windows 297／521，分别 19／20 个包缺原文（Windows 多 clipboard-win，含 egui 家族等）。闭包是含 build／proc-macro 的超集，不能认作每个都链接；仍须在公开分发前补齐版权／notice 与资产来源审阅，不靠 SPDX 或生成 archive 冒充清关，不擅自给第三方补授权。CI 追加强制 require-license-texts，在生成归档前拒绝缺项，不上传；双平台真实 metadata／实际二进制资料均验证门禁按预期拒绝且未留下归档／checksum，而不只是 fixture 测试。当前 workflow 会因此被挡住，不能因为 artifact 叫候选就把公开仓库下载当私有渠道。候选包约 Linux 12.3 MiB／Windows 11.3 MiB；未签名、不公开上传，不打 tag。
- 16 份文档的 61 个本地链接／23 个 JSON 值校验通过。共享 CLI main 三方往返与原 edits 等价核验通过，其余 8 个原用户 patch 与 Codex SHA256 保持；只暂存本片 14 路径。日志／候选只在忽略的 `rust/target/release-package-*` 与独立 checkout 的 `rust/target/release-artifacts/`，不进提交。
- 真正公开发行前仍需远端 CI／Dependabot、下载包系统兼容、真实 TTY／GUI、许可缺项和资产来源核验；当前无凭据 API 404／401 约束不改变，不以打包成功冒充已验收。

### 发布前安全入口与干净基线：完成与验证（2026-11-13）

- Commit：`fix(feishu): require explicit trusted access before startup`（本片独立提交标题；hash 见 git log），前片 `d789210b13ba919e1fc8c78708a2cf7756279404`。冻结新功能，发布范围／真实门禁见 [RELEASE_READINESS.md](RELEASE_READINESS.md)；不打 tag、不宣称已发布或远端通过。
- Feishu 旧的“空白名单允许所有人”改为启动拒绝；空白／首尾空格 ID 同样拒绝。要求显式布尔 `allow_danger_full_access: true`，接收层再次验证配置及 exact sender，拒绝普通输入和 `/new` 入队；缺字段旧配置必须人工迁移，不能从 GUI／聊天自授权。Runtime 工具执行策略、CLI／GUI 权限默认值、JSONL wire 和 canonical 历史保持不变；此确认不是 sandbox 或逐工具授权。
- 新增 8 个回归：配置 4 个覆盖 legacy 缺确认、空／非法混合名单、精确 ID、无效凭据／非布尔字段；SDK loopback 1 个覆盖空名单／未确认／未知 sender 的两种输入均不入队；真实二进制启动 3 个在隔离 HOME 下验证 legacy／空名单／混合空白均在 API／会话 setup 前退出（10 秒期限，stdin null）。Feishu 共 36 单测 + 3 集成测试，无真实外网凭据／飞书租户／窗口。
- 真实失败：首个新增 loopback fixture 的 token 响应缺必填 `msg`，SDK 解码失败、server 等待下一请求到原 10 秒期限，35/36 单测通过；补齐合法 token 帧后全部通过，没有放宽期限／断言。首轮工作区 Windows 三项门禁全 0；Linux tests／fmt 为 0，Clippy E0599 指向用户已有 Codex／CA API 符号缺失。根因是工作区与 detached checkout 共用 target，跨源根缓存污染；改为按 checkout／平台独立 target，从空构建缓存重建，两平台六门禁全 0（`release-preflight-{workspace,clippy,fmt}-{linux,windows}-isolated-v1.log`）。没有编辑用户 API／GUI 来掩盖错误。旧 `baseline` 和 `worktree-v1` 结果保留但不能作为最终独立干净构建证据。
- 重新扫描 committed lockfile 的 487 个 registry package versions，并逐项取回 5 条 OSV advisory，均为既有 unmaintained 信息提示；无新漏洞／unsoundness 命中，没有依赖／lock／ignore 变更。不等于完整 RustSec 或 Dependabot 安全担保。GitHub runs API HTTP 404、alerts API HTTP 401，远端 CI／历史告警仍待维护者认证核验；不能标绿或声称已修复。
- 独立干净候选 `671772a4c87d2abcbf933a824b8dbf83b6cff1ea`（仅本地验证对象，不推送为发行 tag）在平台独立、初始为空的 target 下通过 Linux／Windows 六门禁，证据 `release-preflight-{workspace,clippy,fmt}-{linux,windows}-clean-final.log`。候选没有 Codex 文件或用户 diff，全部执行源文件／manifest／lock／资源与交付暂存完全一致，之后仅补本文与发布清单的验证记录；不是用带用户改动工作区冒充干净候选。共享 USAGE 三方往返、原 9 份用户 edits／其余 8 份独立 patch 和 Codex SHA256 均保持，精确 10 条暂存路径，cached whitespace 通过。12 文档 52 个本地链接与 23 个 JSON 值校验通过。证据均在忽略的 `rust/target/release-preflight-*`，不纳入发行包。
- Release 构建／校验和／版本策略、真实双平台 TTY／GUI、维护者远端核验及权限定位仍为发布门禁。Feishu 暂列实验性；legacy agent 合并、history/cursor、多 writer／CAS、fsync／事务、外部扩展和 5 项未维护依赖迁移继续独立设计，不以“发布收敛”为由假称实现。

### Feishu canonical Session Tree 生命周期：完成与验证（2026-11-12）

- Commit：`feat(feishu): preserve canonical session lifecycle`（本切片独立提交标题；hash 见 git log）；前片 Skills 为 `672e52d9802edb7706f8f0a3df792ff63e4513ae`。用户明确当前不需要多宿主共写同一会话，writer/CAS 不前置；仍禁止并发 writer。
- 新 `session_owner.rs` 由唯一 worker 独占路由和失败树；接收回调只把 turn／`/new` 放入同一个 FIFO，顺序指通道接受顺序而非网络到达时序。固定项目在启动时 canonicalize 并设置进程 cwd，不在回调／每轮执行中修改 cwd。既有 ID 的坏树／缺失状态拒绝，不偷偷回退线性副本或另建；坏映射／不可读／无法确定映射路径阻止启动，只有缺失文件允许空表。
- `load_session_state`／`resume_session_tree` 恢复所有分支、archive、typed compaction／revision、usage 和 metadata；不从线性投影重建树、不凭磁盘 model marker 加载模型／凭据。`TurnRequest`／`TurnOutcome` 传递完整树，fresh RunContext 运行同一 Agent Loop，预处理／resume 失败返回原树，不伪造 user 消息；Runtime 错误／取消仍返回 canonical checkpoint。provider／工具／DangerFullAccess 权限与既有 SSE 适配语义不扩展。
- worker 收到 outcome 后还要 join，等待线程清理，再树优先 checkpoint；保存成功才回复回答／运行错误。保存失败优先报告并附运行错误，按 ID 保留完整树，下一条同 chat 输入从内存继续并累计保存；不同 chat 不替换该缓存。`/new` 先成功重试旧 checkpoint，再创建／保存 candidate、写映射并安装；失败不切换／不报新建成功，可能留下孤儿文件。回复失败只日志、不重跑 provider／回滚历史；本轮无文本不回放旧回答。
- 新增 19 个测试（Feishu 共 31）：owner 8 个覆盖 candidate 落盘、tree-only／坏导出／坏树／缺失 ID、legacy 迁移、树失败／export 失败的保内存与 `/new` 重试、跨 chat 隔离、映射失败／损坏／不可读；Runtime scripted 4 个覆盖完整树和真实工具 ID、provider 错误／预取消保存、非法恢复原子拒绝；agent loopback 3 个覆盖真实 provider+read_file／host model／旧 tip、断裂 SSE 预览不落历史、预处理失败；bridge loopback 3 个覆盖接收回调 FIFO 不切路由、真实 SDK 本地端点发送失败不重跑、保存错误优先且回复前已写树；另 1 个无本轮文本不得回放旧回答。无需外网、真实凭据、飞书租户或窗口，固定 10 秒 fixture 期限与 accepted socket 显式 blocking 保持。
- 真实失败：首次 focused test 19/20 通过，失败断言错误地期待保存失败后 metadata 完全不变；共享 save API 在 I/O 前更新时间／标题，改为仅对齐这部分 metadata 后仍比较整棵树；独立恢复／loopback 用例另验证 archive／分支不丢失。legacy 测试保存后的整 Session 比较改用保存返回值，避免更新时间跨秒的脆弱预期。首次双平台 workspace tests／fmt 均 0，Clippy 均 101，发现 3 处空集合断言及 2 处 fixture 无消费传值；改为有失败值展示的集合断言和引用参数，无新增 allow／skip／ignore 或放宽期限。
- 修正后 Linux／Windows workspace tests、strict all-targets Clippy、fmt --check 六项全部退出 0，证据 `rust/target/feishu-tree-{workspace,clippy,fmt}-{linux,windows}-final.log`；Windows 仅 `CARGO_BUILD_JOBS=1`，无依赖／lock 变更。门禁在带用户 Codex/API/GUI/README 修改的工作区执行，不冒称干净 checkout 或远端 CI／Dependabot 通过。
- 新增 [FEISHU.md](FEISHU.md)，同步 SESSIONS／ARCHITECTURE／USAGE／PI_COMPARISON／PARITY 和本计划。共享 USAGE 相对切片前备份三方隔离，核验 roundtrip、原 9 份用户 edits／其余独立 patch、Codex SHA256 和精确暂存路径；10 文档 45 个本地 Markdown 链接及 23 个 JSON 值校验通过（`feishu-tree-doc-check.log`）。证据保留于忽略的 `rust/target/feishu-tree-*`。交付命令首次因 shell 包装下内联 Git 路径变量展开为空退出 127，未执行 commit，失败命令本身未改变暂存或工作树；改为直接使用 Windows Git 绝对路径调用。
- 边界：普通 JSON 映射写入不是原子／事务或持久输入账本；中途 I/O 错误不保证旧映射字节完整，重启损坏时 fail closed，需要人工修复。树／export／映射无跨文件事务、fsync、断电恢复或 writer/CAS。没有用户 `/cancel`／steering、流中即时取消、持久去重／重启 exactly-once、输入／回复配额、退出 drain、panic／强杀保存或真实飞书部署验收。保存失败内存仅在本进程可用，须修复路径并用后续输入／`/new` 重试。只读 history/cursor、wire deadline、外部扩展、依赖风险及远端核验另片设计。

### Skills 渐进披露与来源／信任诊断：完成与验证（2026-11-12）

- Commit：`feat(resources): add trusted metadata-first skill disclosure`（本切片独立提交标题；hash 见 git log）；前片 REPL 为 `3bf0969b4d0710ce0ee914cd1468f77eef619586`。
- `resources/skills.rs` 提供可选 description、metadata-only `SkillIndex` 与结构化来源／信任诊断；CLI（单次／REPL／JSONL）和 GUI 不再调用全文 renderer，初始只有 name/description/origin/canonical path 索引。正文通过现有 `read_file` 的真实 ID／完整工具结果按原规则进入 canonical，没有另一个 loop、合成激活消息或新 wire 事件。
- `TOY_TRUSTED_SKILL_ROOTS` 仅由显式可信进程环境授权存在的绝对目录，canonical 精确匹配注册根；不递归授权子项目，不接受项目 metadata/settings 自授权，不自动扫描用户目录。Runtime API 可显式注册用户根并分别授权；信任只决定索引资格，不是文件 ACL/sandbox、不改变 allowedTools／批准，也不撤销已有工具结果。
- project > user／路径稳定排序、先占名称再验证，同名优先项拒绝不 fallback。目录 canonical 检查在枚举之前，目录越界／不可读拒绝整个索引，避免外部名称泄漏与其他根 fallback；文件越界及非 UTF-8 路径不进入模型索引。32 roots、256 scanned entries、16,384-byte header、512-char description、65,536-byte index、512 diagnostics；目录总量超限拒绝整个 catalog，避免枚举顺序影响选取。只解释单行 frontmatter 子集；缓冲可能有有界正文预读，不承诺零正文 I/O。
- CLI 诊断只到 stderr，JSONL stdout 保持纯 JSON；GUI 面板只保留最近收到的一份、最多 512 项且只对匹配项目／会话显示，结束可查看，后台新报告可替换旧报告，不持久化、不并 canonical。旧 `Skill` 工具与全文 renderer 是独立 legacy 入口，不冒称统一 registry／完整 trust UI。
- 新增 23 个测试：Runtime 16 个覆盖 UTF-8／CRLF、只解码 header、大／无效 UTF-8 正文、无 metadata fallback、无自授权、绝对／精确根、冲突／坏优先项、容量、Windows junction／Unix symlink 越界和 root alias、目录不泄漏外部名、悬空文件／目录链接不 fallback、转义终端控制字符；CLI 3 个 bounded loopback（JSONL 默认拒绝、授权后真实读取与纯 stdout、REPL 禁用 read_file 不被绕过）；GUI 2 个真实 provider／工具／保存 loopback，加 2 个 UI 状态单测验证有界、跨项目同 ID 隔离和 canonical 不变。CLI unit 106、JSONL 38、REPL integration 9、session 8、GUI 58 均通过，无真实外网／凭据／窗口。
- 真实失败保留于 `rust/target/skills-index-*`：初始 Clippy 的 Debug 路径输出改 JSON 转义，文档 backticks／byte slice／大栈数组／空集合断言修正；fixture E0277（Session 非 serde Serialize）改用既有 `to_json().render()`。GUI SSE fixture 缺少 `content_block_stop` 导致工具未完成和第二次 accept 到相同 10 秒期限，补齐真实事件帧；未放宽期限／断言。拆分过长 fixture helper，并让新 CLI case 共享原 REPL support，避免错误扩大测试模块公共 API。目录预检查收口后修 let-else lint；收尾审查发现 `path.is_file()` 会过滤悬空 `.md` 链接而错误激活同名用户项，改为不跟随链接的 file_type 枚举、先占名后 canonical 普通文件验证，并补 Unix symlink／Windows junction 同一回归用例，悬空目录同样拒绝 catalog。首次 Windows workspace tests/fmt 为 0，Clippy 为 101，仅 junction helper 的 uninlined_format_args，改内联变量后再跑完整六项门禁。
- 最终 Linux／Windows workspace tests、strict all-targets Clippy、fmt --check **全部退出 0**，证据 `skills-index-{workspace,clippy,fmt}-{linux,windows}-final-v2.log`；Windows 仅 `CARGO_BUILD_JOBS=1`。门禁保留用户已有 Codex/API/GUI/README 修改，不代表干净提交或远端 CI／Dependabot 通过。无新增 skip／ignore／allow、依赖或锁文件变更。
- 同步 [SKILLS.md](SKILLS.md)、USAGE／ARCHITECTURE／PI_COMPARISON／PARITY，8 文档的 35 个本地 Markdown 链接与 21 个 JSON 值校验通过（`skills-index-doc-check.log`）；共享 main/USAGE 相对切片前备份三方隔离暂存与往返核验，其余用户 diff 和 Codex hash 保留。隔离脚本首次直接比较整份 user patch 字节，因本片新增内容导致共享文件的正常 blob hash／hunk 行号变化而报错；改用共享文件原用户 edits／三方往返和其余 7 份完整 patch 逐项核验，没有改动用户正文或工作树。TOCTOU、并发文件变更、真实 TTY／窗口视觉、动态 reload、完整统一资源发现／trust UI、外部扩展执行、多 writer、双文件事务／断电恢复仍未解决；下一独立切片设计 Feishu canonical 树生命周期，存在多宿主共写需求时立即前置 writer/CAS。

### 交互 CLI 单 stdin／批准仲裁与批次输入：完成与验证（2026-11-12）

- Commit：`feat(cli): add single-owner REPL steering and approval arbitration`（本切片独立提交标题；hash 见 git log）；前片 GUI 为 `2015e87240d14bf6e474d04613c9387f0e73174b`。
- `repl/reader.rs` 独占 LineEditor／stdin，只发送 Root／旧命令／退出工作及短锁输入控制；主线程保留唯一 LiveCli／Runtime。busy 普通文本排 follow-up，显式 `/steer`／`/follow-up`，64 queued+transferred（不含当前 owner），移交不释放容量；输入／批准 ID 在本 REPL 进程内单调，溢出拒绝，不是持久请求 ID。
- `repl/batch.rs` 只适配共享 Runtime steering 入口，不复制模型／工具 loop。每 owner Runtime 返回后 recorded、总是尝试 canonical 保存、短锁冻结 save > cancel > Runtime 整组结果；一行 finished 包含 owner／全部 incorporated ID，输出后退休移交账本，再按 steering FIFO 优先 follow-up 提升 fresh-token owner，最后一次 settled。错误／取消不回滚已移交输入；保存失败保留同一 Runtime，后续成功提交累计树，不改旧终态。
- `/cancel`／busy 空草稿 Ctrl+C 保队列；`/stop`／显式退出 interrupt 未消费项，拒绝至真实收尾。EOF drain 已接受输入但撤销／拒绝全部批准，辅助 slash Runtime 也经同一 broker；普通 y/yes 不是批准，pending 时普通文本拒绝，显式 queue 仍需按工作状态验证。取消／deadline 撤销单调批准 ID，迟到回复不能授权下一 owner；工具 stdin 继续 null，MCP 管道不接 terminal，原权限策略（含 read-only 不弹批准）不变。
- 配置／会话旧 slash 忙时拒绝，不变成 prompt。命令执行及保存尝试结束后给出 `[command finished]`；批量管道输入旧 slash 必须等待这个 readiness，不能把 REPL 当同步脚本。未保存 Runtime 在执行旧命令前先重试 checkpoint，失败拒绝切换。输入线程异常退出 fail-closed 取消当前；输出／控制锁故障不跳过 canonical 保存、不执行余下未消费项，未确认输入为 unknown，核对历史勿盲重试。
- 新增 29 个确定性单测（control 9、approval 2、batch 11、reader 7）及 6 个真实 bounded loopback REPL 黑盒。覆盖 FIFO／current follow-up owner、容量不提前释放、ID 溢出、取消／停止／EOF／finishing、fresh context、冻结后取消、输出失败、移交后锁中毒仍保存、完整多工具真实 ID／大输出、provider／树已提交而导出失败、精确批准及旧 ID 拒绝、辅助 Runtime 不污染主历史。CLI unit 共 106，既有 JSONL 38、session 8 断言继续通过。审查另补丢弃收据的终态发布归属：输入线程只控制并记录丢弃 ID，Runtime owner 在停止接受且队列退休后统一发布 discarded，再 settled，避免 reader 输出竞争把终态排在 settled 后；新增冻结输出时 stop 的确定性测试与保持 provider socket 开放的真实 stop 黑盒。
- 真实失败保留于忽略的 `rust/target/repl-queue-*`：初编译 E0502（fixture 捕获的可变 ID 改 Cell）、树 entry 与消息比较 E0277（改比较 restore_session）、strict Clippy 的可见性／传值／分号／空集合断言均已修。首轮 loopback 错误地期待 read-only 写工具弹批准，按原有策略修为 workspace-write 的显式 bash 升级请求，没有改生产权限。既有多 slash burst 回归暴露 busy 拒绝导致模型标记未变，改成逐命令等待真实完成，保留全部原树／分支／模型断言，并新增不得出现 busy 拒绝断言。
- Windows 首次完整 workspace test 退出 101：并行 fixture 只用时钟纳秒导致目录碰撞（会话数 2≠1），以及 accepted socket 继承 nonblocking 导致 10035／批准等待失败。修复为进程内 AtomicU64 唯一路径及 accept 后显式 blocking，读写仍受相同 10 秒期限约束；不是重试到绿、放宽等待或减少断言。证据为 `repl-queue-workspace-windows-initial.log`。
- 修复后 Linux／Windows 的 workspace tests、strict all-targets Clippy、fmt --check 全部退出 0（`repl-queue-{workspace,clippy,fmt}-{linux,windows}-final.log`；Windows 仅 CARGO_BUILD_JOBS=1）。门禁是在保留用户 Codex/API/GUI/README 修改的工作区执行，不冒称干净提交／远端 CI 通过。共享 main/USAGE 相对切片前备份隔离暂存，逐用户 diff 和三方往返核验，用户改动不混入本片。
- 同步宿主契约／USAGE／ARCHITECTURE／PI_COMPARISON／PARITY；7 文档的 27 个本地链接及 21 个 JSON 值通过校验（`repl-queue-doc-check.log`）。文本 notice／LineEditor history 都不是 canonical，也不是稳定机器 wire。stdout／terminal 背压与异步回显交错、真实 TTY／窗口视觉、panic／强杀／断电、双文件事务/fsync、多 writer、持久输入投递／重启 exactly-once 不在保证内；正常退出若最后保存失败会报错，不能保证进程结束后保留内存。Skills 渐进披露、Feishu 生命周期和 writer/CAS 仍需独立设计；远端 CI/Dependabot 与既有依赖维护风险未确认解决。

### GUI steering/follow-up 队列：完成与验证（2026-11-12）

- Commit：`feat(gui): add per-session steering and follow-up batches`（本切片独立提交标题；hash 见 git log）。JSONL 前片为 `c77dcdf`；本片只完成 GUI，不提前把交互 CLI 标完。
- 每 canonical 项目／会话一个 worker/Runtime、64 queued+transferred，不含当前 owner；完整 iteration 边界 FIFO 单条注入，follow-up 永不注入，迟到／预算未 poll 输入独立回退。每次独立 owner 使用 fresh token，provider、工具及批准等待不被已取消根轮的旧 token 污染；保既有 cwd 工具锁和权限边界。
- Runtime 返回后才 InputRecorded，保存后短锁冻结 save > cancel > Runtime 的整组终态，单个 OwnerFinished 发布 owner／injected 收据与 canonical 检查点；其后退休移交账本并 advance，最终一次 AgentSettled／SessionFinished。保存／UI输出／锁错误不跳过 canonical 保存，不重放已移交输入，输出或队列致命故障不继续后续任务；保存后导出失败保树，后续 owner 可在同一 Runtime 成功保存累计状态。
- composer 运行中显式 Steering／Follow-up，接受才清文本；拒绝保留原输入。仅取消当前保队列，停止／退出 interrupt；停止后拒绝输入至真实收尾。UI 仅用 canonical 检查点更新历史，收据上限 128、预览 512 字符、非持久；recorded≠saved，断连／不可观察项标 Unknown 并提示核对勿盲重试。每会话独立，切换项目不搬移待执行输入。
- 批准请求通过专用 reply channel FIFO 仲裁，不能覆盖前一个弹窗／reply；composer 文本不能充当批准。取消／停止／收尾只拒绝对应会话，退出全部拒绝；保 receiver 至最终 canonical 状态、既有失败缓存／退出重试，不以 AgentEnd／收据冒充保存结束。
- 新增 26 项 GUI 回归，GUI 总计 54（既有 28）：queue 6 + poison-after-transfer 保存 1、scripted batch 10、UI 7、真实 bounded loopback SSE 2。覆盖 FIFO/当前 follow-up owner、64 额度移交后不释放、cancel/interrupt/fresh token、未 poll／finishing 回退、冻结后 interrupt、provider/setup/save/export/UI断连/锁中毒失败、多工具真实 ID 与完整输出、跨项目隔离／128收据/并发批准及 composer 不批准。无真实外网、凭据或窗口依赖，loopback gate 保留 10 秒有界等待。
- Linux/Windows **workspace tests、workspace strict all-targets Clippy、fmt check 全部退出 0**；Windows 仅 CARGO_BUILD_JOBS=1。日志 `rust/target/gui-queue-{workspace,clippy,fmt}-{linux,windows}-initial.log`；运行脚本 `run-gui-queue-gates.sh`。门禁在保留用户未提交 Codex/API/GUI/README/main/USAGE 修改的工作区执行，不声称隔离提交的干净 checkout 或远端 CI 已通过。
- 真实失败证据 `gui-queue-clippy-linux-initial.log`／`v2.log`：wildcard import、不必要 Result 包装、String 空断言、missing semicolon 和过长函数，正常修复并提取 run_owner／SSE tool_pair helper，无新 allow/ignore/skip，无放宽断言、调度或超时；v3 focused strict Clippy 及最终 workspace 均通过。后台 nohup 启动未产生进程／日志，不算门禁；最终改同步独立脚本逐项记录真实退出码。
- 同步 USAGE／ARCHITECTURE／STEERING_HOST_CONTRACT／PI_COMPARISON／PARITY 与本计划，校验 26 个本地 Markdown 链接和 21 个 JSON 值；`gui-queue-doc-check.log` 保留证据。共享 client/USAGE 相对本片前备份生成增量 patch 隔离暂存，`gui-queue-shared-isolation.log` 核验三方往返及原用户 diff 内容不变，不混入用户 CA/Codex/API 修改。无持久输入账本、重启 exactly-once、双文件事务/fsync/断电恢复、多 writer 或真实窗口视觉保证；交互 CLI、Skills 渐进披露与 Feishu 磁盘生命周期继续独立切片。远端 CI/Dependabot 未确认，既有维护风险不变。

### JSONL opt-in 内循环 steering：完成与验证（2026-11-12）

- Commit：`c77dcdf feat(cli): add opt-in JSONL inner steering receipts`。
- 三 flags 独立八组合，默认协议/调度/查询形状不变；--inner-steering 复用既有 Runtime API，完整 assistant/tool iteration 后只取一条 FIFO steering，follow-up 不注入。移交账本按接受项保存，重复 request_id 不覆盖；owner 为当前执行请求而非 batch root。公共 ProtocolEvent 新增 SteeringRecorded，外部 Rust 穷尽 match 需适配，wire 仅 opt-in 增加事件。
- 独立 Arc<Mutex<Inputs>> 短锁只覆盖队列/移交，不持 stdout/宿主输出锁，也不覆盖 provider/tools/save。queued+transferred 未结算共 64，移交不释放名额。Runtime 返回后才 recorded，观察/输出/锁错误仍尝试 canonical 保存；保存后宿主调度锁冻结整组 outcome，再输出 owner AgentEnd/response 和 FIFO injected receipts，之后 advance/settled。失败优先级 save > cancel/timeout > Runtime；不复制 answer、不伪造 injected 生命周期、不重跑已移交输入。
- 新增 18 个测试函数：调度 10、保存/观察失败 1、bounded loopback JSONL 黑盒 7。覆盖八组合及默认字段缺席、FIFO/text-only/当前 follow-up owner、真实多工具交换和 canonical IDs、64 queue+transferred 与 128 查询、重复 IDs、cancel/interrupt/fresh token、迟到/未 poll 独立回退、EOF drain、malformed abort、provider/树已提交而导出失败、冻结后取消不拆组、独立输入锁不覆盖 stdout/锁中毒；既有 Runtime steering 9 保留预算和自动验证边界覆盖。无真实外网/凭据/GUI 测试依赖。
- 双平台 workspace tests、strict all-targets Clippy、fmt 通过：Runtime 单测 Linux 136 / Windows 124、CLI 单测 77、JSONL 38、CLI sessions 8、GUI 28，Runtime steering 9/session 31/host-state 6/extension 10/text_stream 3 保留。无新权限/路径/依赖、skip/ignore/lint allow 或既有调度/超时调整；Windows 仅 CARGO_BUILD_JOBS=1。门禁在保留用户 Codex/API/GUI/README/main/USAGE 改动的工作区运行，不把通过结果冒称为隔离提交的干净 checkout 或远端 CI 已验证。
- 失败证据保留于 rust/target/inner-steering-*：初始 PendingTurn API 使用错误，focused-v4 的 fixture import/encode/tree API 错误，focused-v7 的嵌套模块路径/保存 fixture 接口错误；修复真实 API/路径而非削弱断言。focused-v8 / workspace-initial 的 4 项失败来自新 fixture 错读不存在的 session_store capability、SSE 回答无 Content-Length 且连接未关闭却等待下一请求；改查现有 session_routing 并复用已有 Content-Length answer helper，保留 10 秒有界等待和全部断言。workspace-v2 的导出阻塞 fixture 未先删除 startup 导出文件；修正 fixture，再创建目录模拟实际导出失败。strict Clippy 的 format_push_string/map_unwrap_or/四 bool 参数/unused import/pass-by-value 均用正常代码修复，无 allow。内联 shell 状态变量被执行包装层提前展开，已改忽略目录独立脚本逐项保留真实退出码；以日志失败内容为准，未将早期空白状态或 cp 次生错误算通过。
- 同步 JSONL/宿主契约/ARCHITECTURE/USAGE/PI_COMPARISON/PARITY 及清单状态；GUI/交互 CLI 输入与停止/退出、单 stdin/批准仲裁仍待后续接入。stdout 背压、无持久请求账本/重启幂等或 exactly-once、多 writer、双文件事务/fsync/断电边界不变。远端 CI/Dependabot 未确认，既有维护风险继续保留。
- 共享 main/USAGE 相对本片开始备份生成 patch 并隔离暂存；仅提交本片增量，用户 Codex/API/GUI/README 改动不混入提交。最终门禁日志 `/tmp/inner-steering-{workspace,clippy,fmt}-{linux,windows}-final.log` 均复制到忽略目录 rust/target；文档校验 `inner-steering-doc-check-final.log` 通过 25 个本地链接、21 个 JSON 值。`inner-steering-shared-isolation.log` 验证共享文件三方隔离/反向合并回原工作区以及用户原编辑内容完全不变；slice/index patch、暂存差异也留在该目录。

### JSONL opt-in 内循环 steering：实施方案（2026-11-12）

- 用户确认继续契约方案；本片只实现 `--inner-steering` JSONL 适配与回归，GUI/交互 CLI 不在范围。默认 wire/调度保持原样，新模式的 injected 请求使用 recorded 事件和 incorporation receipt，共享 owner 的冻结执行/保存结果；公共 ProtocolEvent 新增成员，外部穷尽 match 需适配。
- Runtime 唯一执行循环不改；reader/host 通过非阻塞 poll 移交 FIFO steering，follow-up 留队。owner 使用当前执行请求而不是 batch root；queued+transferred<=64，移交不释放额度；输出/观察/锁失败仍必须尝试 canonical 保存。
- 实现终态冻结、完整工具交换与真实会话 ID、cancel/interrupt/fresh token、迟到/预算回退及一次 settled。新能力/状态字段只在 opt-in 返回，三 flags 共八组合；不新增权限/路径/依赖/交互批准通道。
- 新增 host deterministic 单测、真实 bounded loopback SSE 黑盒与保存/输出失败回归；Linux/Windows workspace tests、strict Clippy、fmt 门禁，不改超时/调度、不放宽断言或新增 ignore/allow。
- 工作区已有用户 Codex/API/GUI/README/USAGE/main 未提交改动，用户同意保留继续。已保存 main/USAGE 基线及原差异至忽略的 rust/target；只改本片区域并以相对基线 patch 隔离暂存共享文件，禁止把用户改动混入本片提交。门禁在保留这些用户改动的工作区运行，须单独说明此边界。

### Steering 宿主契约与清单整理：文档完成，产品选择待确认（2026-11-12）

- Commit：`docs: define host steering contract and refine runtime roadmap`（本切片独立提交标题）。
- 新增 `docs/STEERING_HOST_CONTRACT.md` 提案，覆盖输入移交/记录/最终响应、当前 owner 与 batch root、64 个 queued+transferred 未结算输入、延迟/预算回退、冻结整组 outcome、cancel/interrupt/EOF/输入与输出失败、保存优先级及 GUI/stdin 所有权。列出实现顺序和验收矩阵，不新增运行能力。
- 拆分 Phase 0–5 的基础完成项与产品未完成项；补记 Runtime 内核提交 `5be7fdf`。增量存储改为按需求评估，不为逐字段对齐重写；保存失败目标明确为解释/恢复而非虚假自动回滚。ARCHITECTURE/JSONL/PI_COMPARISON 链接提案并强调未实施。
- 待用户确认：显式 `--inner-steering`（默认关闭）、已注入请求返回 incorporation receipt（非独立 answer）、GUI 停止用 interrupt/另设仅取消当前。确认后先 JSONL opt-in 回归，再 GUI/交互 CLI；多 writer 需求出现则前置可靠性保护。
- 本切片仅 5 个 Markdown 文件，无 Rust/API/依赖/权限/运行行为改变、无新增产品测试。既有 Linux/Windows workspace tests、strict all-targets Clippy、fmt 全通过；Windows 仍仅 CARGO_BUILD_JOBS=1。日志 `/tmp/steering-contract-{workspace,clippy,fmt}-{linux,windows}-final.log`；21 个本地 Markdown 链接与 2 个提案 JSON 示例校验通过，记录 `/tmp/steering-contract-doc-check-final.log`。
- 文档校验首个内联命令的 Markdown 反引号被执行路径解释为 shell substitution，尚未完成 JSON 校验便失败；保留 `rust/target/steering-contract-doc-check-initial.log`。改用忽略目录内独立 Python 校验程序，保留原存在性/JSON 解析断言并增加示例数量断言，未改产品代码或放宽门禁。此次现有 Rust 门禁无失败；本地通过仍不代表远端 CI/Dependabot 已确认。

#### 实施方案（先于文档修改记录）

- 用户同意先落实宿主请求契约，再接交互输入，同时整理顶层大条目。此切片仅文档：核对 JSONL 的 ActiveRun/enqueue/control/advance、LiveCli 收尾、GUI SessionFinished 和终端 stdin 所有权，形成待确认的 STEERING_HOST_CONTRACT 提案，不实现/宣称任何新 flag、事件或结果。
- 提案须覆盖当前执行请求与 batch 根请求的区别、queued/transferred/recorded/finalized 阶段、64 个未结算输入预算、取消/interrupt、模型预算与晚到输入的独立 turn 回退、canonical 保存失败、同一执行结果冻结及唯一最终响应、输出失败和重启不幂等边界。
- 整理 Phase 0–5：将有验证证据的基础拆成已完成项；保留完整历史、宿主输入、Skills、Feishu、writer/CAS、双文件恢复、资源安全和审计等未完成项。不把 Runtime API 或单文件替换夸大为产品接入或事务保证，不为 Pi 逐字段兼容强制重写存储。
- 明确后续实施顺序与测试矩阵；显式开关、incorporation receipt 及 GUI 停止行为属于待确认产品选择。文档完成后执行双平台既有门禁，独立提交推送；本切片不新增 Rust API、依赖、权限或执行通道。

### Runtime 内循环 steering：完成与验证（2026-11-12）

- Commit：`5be7fdf feat(runtime): add opt-in iteration-boundary steering`。
- 新增 `run_turn_in_batch_with_steering` 和泛型 `TurnQueue::drain_steering`，复用唯一模型/工具循环。完整 assistant/tool iteration 及自动验证后、下一模型请求前最多接一条 FIFO 输入；text-only assistant 也可继续。下一模型预算不足或观察到取消时不 poll，不取 follow-up，不清除 interrupt 元数据。
- 返回 Some 即将真实 user 输入移交 Runtime；立即写入 canonical 树，随后取消/provider 失败不丢已消费输入，不回滚为 pending。输入共享同一 RunContext、取消 token/deadline、权限/prompter、iteration 预算；只有独立后续 turn 由宿主提供 fresh token。一个调用仍只产生一套 turn 生命周期，不额外 settled，最终 auto-compaction 的时机不变。
- 本切片不接入 CLI/GUI/JSONL、不新增 wire flag/event、不改变既有每请求最终 response 或队列默认行为；get_capabilities 仍报告 between_run_turns。宿主接入、injected 请求结果/保存归属、交互式输入和 GUI 队列展示仍未完成，下一切片先定义这些契约，禁止伪造生命周期或重复执行已消费输入。
- 修复测试揭露的 context-aware Bash 普通非零退出码解释缺失：现在与 legacy 路径一样返回 exit_code:N，避免自动验证把 exit 1 判成功。未改进程调度/超时、信号状态模型或 background/MCP 边界。
- 新增 12 项测试函数：steering integration 9、queue 2、Bash 1（零/1/7 退出码）。覆盖多工具顺序、无工具继续、FIFO/每 iteration 一条、follow-up 隔离、取消前/移交中/工具中、fresh context、provider 失败、iteration 上限、自动验证失败消息先于 steering、canonical 序列化/恢复，以及旧 RunQueue 仍按独立 turn 执行。Provider/工具均为内存 fixture；验证与直接 Bash 回归只运行固定 exit 命令，无外网/凭据/GUI 窗口。
- 双平台 workspace tests、strict all-targets Clippy、fmt 全通过：Runtime 单测 Linux 136 / Windows 124、新 steering 9；CLI 单测 66、JSONL 31、CLI session 8、GUI 28，原 Runtime session 31、host-state 6、extension 10、text_stream 3 保留。无新增依赖、ignore/skip、lint allow 或既有调度/超时修改；Windows 仅 CARGO_BUILD_JOBS=1。
- 最终日志：`/tmp/steering-{workspace,clippy,fmt}-{linux,windows}-final.log`。失败证据保留：`/tmp/steering-focused-linux-initial.log`（新 fixture 未登记 read_file 的只读权限要求，工具被正确拒绝，故执行/cancel 断言失败；在 fixture 显式登记最低所需权限后修复，未放宽生产权限/断言）、`/tmp/steering-focused-linux-v3.log`（exit 1 被错误判成功；修复输出解释，原 !success 断言保留）。本地门禁不代表远端 CI/Dependabot 已通过或关闭。
- 同步 ARCHITECTURE/JSONL/PARITY/PI_COMPARISON，明确 Runtime API 可用不等于宿主已支持。Skills 索引/显式激活/信任、多 writer/CAS、双文件事务/断电恢复、完整历史/message/block、Feishu 和 wire deadline 继续独立设计。

### Runtime 内循环 steering：实施方案（2026-11-12）

- 用户同意继续 steering 阶段。先拆出可独立验证的内核切片：新增 opt-in `run_turn_in_batch_with_steering`，调用方提供同步、非阻塞的 `FnMut() -> Option<String>`。Runtime 在当前 assistant 及其整组 tool_result、自动验证完成后、下一模型调用前取一条输入；无工具的 assistant 也可在结束前接住输入。第一次模型调用前不消费，follow-up 不在该入口消费。
- 不改变既有 run_turn/RunQueue/JSONL/CLI/GUI 行为，不新增 wire flag 或自动宣称宿主已支持 inner steering；`get_capabilities.steering_boundary` 继续准确报告 between_run_turns。没有新 Agent Loop、权限/外部执行能力、依赖或可变 Extension hook。
- `TurnQueue::drain_steering` 只取 FIFO steering，不取 follow-up，不清除 interrupt 标志或丢弃请求 metadata；宿主仍负责容量、控制锁、取消/fresh token 和所有最终 response。
- 每完整模型 iteration 最多取一条，只在未取消且仍有下一模型调用预算时消费；不在工具交换中间注入。回调返回 Some 即移交输入，Runtime 立即将真实 user 消息写入 canonical 树，不能因随后取消/provider 失败把已消费输入丢失或伪装成未消费。该回调不是已完成响应或保存确认。
- 成功工作仍属于一个 Runtime run_turn，AgentStart/TurnStart/AgentEnd 各一次、不额外发 AgentSettled；最终 auto-compaction 仍在整个调用结束执行。预算耗尽前不盲目取输入；取消时完整补齐剩余 tool_result、不执行跳过的工具、保留未消费队列。
- 新增纯内存 scripted-provider/tool 测试，覆盖多工具完整顺序、无工具继续、每 iteration 一条/FIFO、follow-up 隔离、取消前后移交、provider 失败、iteration 上限、完整树恢复及旧入口兼容。双平台完整门禁后独立提交推送。
- 测试发现并纳入本切片的小修正：`/tmp/steering-focused-linux-v3.log` 中 `exit 1` 自动验证断言 `!success` 失败。源码确认 context-aware Bash 的 exit_code 已记录，但 return_code_interpretation 始终 None；自动验证读取该字段，导致误判成功。补齐与 legacy 路径相同的非零退出码解释，并新增直接零/非零回归；不改调度/超时，不放宽验证断言。
- 下一宿主切片需明确 injected steering 的请求归属、事件/结果及保存状态：不得为满足旧每请求最终响应而伪造 AgentStart/End、重复执行已注入 prompt，或直接照搬 Pi 的 accepted/queued ack。CLI 交互输入、GUI 生命周期和队列展示在该契约落实后接入；本内核切片不把它们标为已完成。

### 只读 JSONL 状态／能力发现：完成与验证（2026-11-12）

- Commit：`113792a feat(cli): expose read-only JSONL state and capabilities`。
- 新增显式 get_state/get_capabilities；run_id 可省略且只用于查询关联，不筛选/控制活动 batch。每个查询仅一个普通 response，不入队、不选路、不触发 Agent/provider 或保存。现有默认 turn/event/result 形状保留，公共 ProtocolMessage additive 枚举变化已记录外部穷尽 match 适配要求。
- 实时宿主记录包括 preparing/running/saving/finishing、当前/根请求、batch、64 pending 总数、取消和 interrupt；执行线程在 startup/turn_start/before_save/after_save 发布轻量检查点。真实 ID 来自成功选择的托管 handle；active entry 和当前/归档消息数来自 canonical Runtime，不读取磁盘、不复制消息内容、不从预览重建历史。明确 checkpoint_only，不能将其当作运行中的实时全量历史。last_turn_save 只追踪最近实际 turn 的保存尝试，不涵盖选路前保存旧会话。
- typed HostUpdate 与 stdin/wire 隔离，阶段更新和查询同锁；provider/工具/保存不持有宿主调度锁，stdout 背压边界保持。保存前/后观察失败仍执行 canonical 保存。能力按四种 storage/stream flag 组合返回，明确不支持并行 batch、完整历史 API、命名创建、任意路径、wire deadline、交互批准或多 writer。
- 新增 7 项测试函数：协议 1、宿主阶段/容量 2、保存前后观察失败注入 1、真实 CLI 黑盒 3。真实 loopback SSE 故意等客户端查询完成才发尾部，证明活动 provider 中响应；覆盖四种 flag 组合、只读/无 provider/无保存副作用、128 次查询不占满队列、取消后 fresh token、metadata 不冒充真实 ID、预览不写历史、陈旧导出/完整树/archive/150KB 原工具 payload、树已提交但导出失败、未知 ID 拒绝后检查点不变。无需真实外网、凭据或窗口。
- 双平台 workspace tests、strict all-targets Clippy、fmt 全通过；Runtime 单测 Linux 133 / Windows 121、CLI 单测 66、JSONL 31、CLI session 8、GUI 28，原 Runtime session 31、host-state 6、extension 10、text_stream 3 保留。无新增依赖、ignore/skip、lint allow 或调度/超时修改；Windows 仅 CARGO_BUILD_JOBS=1。
- 最终日志：`/tmp/state-{workspace,clippy,fmt}-{linux,windows}-final.log`。失败证据：`/tmp/state-focused-linux-v2.log`（新增测试缺 std::fs 导入）、`/tmp/state-clippy-linux-initial.log`（新增测试 101/100 行，提取 fixture helper 修正）、`/tmp/state-clippy-linux-v3.log` / `/tmp/state-clippy-windows-initial.log`（新增 Rust doc run_id 缺反引号）。各次修正后重新门禁，不原样重试到绿、不放宽 lint/断言。
- 同步 JSONL/USAGE/ARCHITECTURE/PARITY/PI_COMPARISON；下一切片建议先设计并推进 Runtime 内循环 steering 边界与交互输入，保留每请求唯一最终响应、完整工具交换及 cancel/interrupt/settled 契约，不直接照搬 Pi 的 accepted/queued response。Skills description 索引/显式激活及信任诊断随后；若需要多宿主共写则立即前置 writer/CAS 设计。完整历史/游标、message/block、独立会话管理、Feishu、双文件事务/崩溃恢复及远端 CI/Dependabot 均未作已完成承诺。

### 只读 JSONL 状态／能力发现：实施方案（2026-11-12）

- 用户同意按 Pi 复核后的顺序推进。新增显式 `get_state`、`get_capabilities` 请求，request_id 必填，run_id 可省略（响应回显空字符串；提供时仅作查询关联，不选择/过滤活动 batch）。公共 ProtocolMessage 枚举新增成员，外部穷尽 match 需适配；现有请求和默认事件/response 形状不变，无新依赖、权限或磁盘路径入口。
- `get_state` 在独立 reader/宿主锁下响应宿主 busy、当前/根 request、batch、preparing/running/saving/finishing、队列总数、取消/interrupt 状态。读取不入队、不占 turn 容量、不发 Agent 生命周期、不调用 provider，不为查询另造 Runtime loop。
- 唯一执行线程发布轻量检查点：真实 session ID 来自已选托管 handle，active entry ID 和当前/归档消息数来自 canonical Runtime getter；在启动、路由选择后 turn 开始、保存前、保存后采集。标注 observed_at / checkpoint_only，不把旧快照冒充运行中最新历史；不读磁盘、不从文本重建、不复制完整历史。last_turn_save 只表示最近一次实际 turn 的保存尝试，不保证双文件事务/断电安全，也不涵盖路由切换前的独立保存。
- 内部 typed HostUpdate 与 wire ProtocolMessage 分离；发布检查点和 wire 输出共用宿主锁，但保存、provider 和工具不持锁。保存前后更新失败仍须尝试保存 canonical Runtime，不能因新增观察路径绕过原有错误/取消保存收尾。
- `get_capabilities` 按启动配置报告实际支持的命令/事件、64 pending、单 batch、session metadata 或固定项目 existing-only 路由、stream-events 开关、steering 的 run_turn 边界，以及不支持的 history API、wire deadline、交互批准和并发 writer。仅暴露能力，不返回 token/provider URL、prompt、完整工具内容或项目绝对路径。
- 补协议、宿主阶段/锁/快照、真实 JSONL idle/活动队列/取消/fresh token、路由拒绝和保存失败的 hermetic 回归；证明查询可在 stalled provider 中完成，快照不会从陈旧磁盘或预览构建，查询不改变生命周期与唯一响应。双平台 workspace tests、strict Clippy、fmt 后记录证据并独立提交推送。

### Pi 对照与共享文本流：完成与验证（2026-11-12）

- Commit：`00fe8be feat(runtime): stream live text through shared host events`。
- 完成 Pi 1.5.1 官方文档/发布源码核验及 [PI_COMPARISON.md](PI_COMPARISON.md)，明确未审计远端 main。已修正“Pi 已有完整 writer 锁”“Toy steering 已等价 Pi”“底层 Skill 延迟读取就是启动渐进披露”等不能由源码支持的推断；wire deadline 是 Toy 可选增强，不冒称 Pi prompt 已有统一字段。更新本清单中已完成/部分完成的树和长驻接口状态。
- `ApiClient::stream_with_text_events` 保留旧 provider 默认适配，通过同步片段回调发布展示事件，完整返回 events 才构建 canonical 消息。CLI/GUI SSE 在真实首段到达时转发，Runtime 不再结束后重复发送合并全文；错误/取消的预览不被伪造为已提交 assistant 历史，GUI 最终状态仍由 canonical worker 保存收尾。
- JSONL 新增 `--stream-events`，可独立使用或与 `--session-store` 任意顺序组合；未知/重复 flag 拒绝。只增加 delta-only TextDelta 和既有 Runtime TurnStart/TurnEnd，不改变默认事件序列、metadata/session 路由、唯一 response、队列/取消/settled 契约。turn_end 不是保存/空闲证明，不等价 Pi assistant iteration；没有 message/block id 或完整 message_end，不能从 run 预览重建完整历史。Rust 公共 ProtocolEvent 新枚举成员需外部穷尽 match 适配。
- 新增 Runtime 3 项回归、JSONL 4 项黑盒、GUI 2 项真实 loopback SSE 测试，以及协议 round-trip、flag parser 和相同时间戳 fixture 唯一性单测。服务端等待客户端实际收到首段再发送尾部，确定性验证响应结束前 flush；覆盖 Unicode/内嵌换行/U+2028/U+2029、thinking 不进入 wire、无重复全文、错误/取消后树正确、下一请求不带预览、队列 request 关联、flag 独立/组合及默认兼容。无需外网、凭据或 GUI 窗口。
- 双平台最终 `cargo test --workspace --locked`、`cargo clippy --workspace --all-targets --locked -- -D warnings`、`cargo fmt --all -- --check` 全通过。CLI 单测 63、JSONL 集成 28、CLI session 8、GUI 28；Runtime 单测 Linux 132 / Windows 120，新 text_stream 3，原 session 31、host-state 6、extension 10 保留。无新增依赖、skip/ignore、调度/超时修改或 lint allow；Windows 仅 `CARGO_BUILD_JOBS=1`。
- 最终日志：`/tmp/pi-stream-{workspace,clippy,fmt}-{linux,windows}-final.log`。原失败保留：`/tmp/pi-stream-workspace-windows-initial-failed.log`（旧 prompt fixture Git cwd 无效）；同目录命名缺少唯一性，新增 PID/原子序号及相同时间戳回归消除碰撞风险，但不声称日志已证明该次错误的删除者。修复后才重新执行完整门禁，没有原样重试到绿。
- 其他失败证据：`/tmp/pi-stream-focused-linux-v2.log` 的新测试错用了专门断言旧事件序列的 helper；保留原 helper/旧模式断言，新增扩展模式完整精确序列断言，未改协议输出掩盖问题。`/tmp/pi-stream-clippy-linux-{initial,v2}.log` 保留 match 同体/semicolon/空集合断言/help 行数诊断，按类型和分解 JSONL help 修复，无 lint 放宽。首次 Linux 门禁的三条 cargo 命令均成功，额外 shell exit 状态变量被执行层展开而报空数字；移除该后处理，最终以 && 命令链核验退出码。
- 同步 `JSONL.md`、`USAGE.md`、`ARCHITECTURE.md`、`PARITY.md`。下一切片建议只读 RPC 状态/能力发现，之后推进真正 steering、Skills 索引/激活；多 writer 需求出现时优先其安全/冲突设计。双文件恢复、完整 message/block 事件、Feishu、依赖维护和远端 CI/Dependabot 状态仍未完成；本地通过不代表远端确认。

### Pi 对照与共享文本流：实施方案（2026-11-12）

- 先核验 Pi 1.5.1 官方文档及发布源码，结论/证据和重新排序见 [PI_COMPARISON.md](PI_COMPARISON.md)。Pi SessionManager 的排他首次创建/追加写不等于跨进程 writer 生命周期锁；wire deadline 也不是所查 Pi prompt 的统一字段。多 writer 保护按实际多宿主共享写需求前置，不凭“Pi 已有”推导优先级。
- 当前切片优先共享真正实时文本流：ApiClient 新增带文本回调的兼容默认方法；Runtime 用它发布 TextDelta，不再完成后重复发送合并全文。默认适配旧 provider 仍可用；CLI/GUI 的真实 SSE provider 接入回调，部分流错误/取消也能展示已见文本，但不从预览拼造 canonical 消息。
- JSONL 增加显式 `--stream-events`，与 `--session-store` 可组合，未知/重复 flag 拒绝。仅开启时输出 TextDelta 和 Runtime TurnStart/TurnEnd；每条只携带增量、关联 request/run、逐行 flush，保留原有默认事件/response/settled，不泄漏 thinking，不增加累计快照。ProtocolEvent 为 additive Rust 枚举变化，外部穷尽 match 需适配；wire 扩展显式 opt-in。
- 保持现有 turn 定义：Toy TurnStart/TurnEnd 对应当前 Runtime 整个 run_turn，不冒称 Pi 的单次 assistant iteration。此次不改变 steering 粒度，不新增权限/外部执行能力、依赖或跨进程锁。
- 补兼容 provider、真实回调时序/不重复、错误与取消后 canonical 状态、CLI/GUI 流式路径和 JSONL flush/Unicode/队列/默认兼容的 hermetic 回归。双平台 workspace tests、strict Clippy、fmt 门禁后记录完成、失败证据、边界和下一步，再独立提交推送。
- 验证中 Windows 旧 `prompt::tests::discover_with_git_includes_diff_snapshot_for_tracked_changes` 出现 `git init ... Os { code: 267, kind: NotADirectory }`，同组临时目录只用时钟纳秒值，不保证并发唯一。纳入该 helper 的隔离修复：保留时间戳并增加 PID/原子序号，补相同时间戳的确定性唯一性回归；不更改调度/超时/产品行为。日志不足以追溯实际删除者，不把碰撞风险推断冒充该次错误的完整因果证据。原日志保留，修复后再做双平台完整门禁。

### JSONL 磁盘 session 路由：完成与验证（2026-11-12）

- Commit：`bb74380 feat(cli): add opt-in JSONL managed session routing`。
- 实现 `jsonl --session-store`，默认 metadata 语义及响应形状保持；显式模式按固定项目既存 managed ID 恢复完整树，tree-only 可用，未知/非法/坏树结构化拒绝。省略 ID 继续当前会话，成功响应返回真实 session ID；不隐式创建命名 ID，不接受任意路径或项目切换。
- 候选树恢复、Runtime 构建、保存当前状态全部成功才安装，保存失败不能借切换丢弃 canonical 内存。同 ID/权威来源别名不从陈旧磁盘重载；Windows 大小写及 Unix 符号链接别名通过实际来源识别，非跨进程锁或文件系统 sandbox。
- runner 用 typed `BatchInput::{Root,Queued,Settled}` 区分边界，只在根请求解析路由；queued turn 固定使用已选 Runtime，即使别名中途变更也不换会话。reader 仍独立处理取消、interrupt 和队列；缺省 ID 更新与 settlement 共用宿主锁，拒绝不在上个会话执行输入，不伪造 start/end，已接受队列逐个最终拒绝并恰好一次 settled。
- 新增 5 项真实 CLI/loopback 黑盒及 2 项单测：完整 revision/未选分支/archive/150KB 工具结果和原 ID、跨会话与缺省 ID、tree-only、非法/未知/坏树且旧导出不动、默认 metadata 兼容、失败保存阻止切换、原内存不被陈旧磁盘及别名覆盖、取消后 follow-up 仍在原会话、活动 batch 拒绝第二个根请求、queued turn 不受来源别名改指影响、拒绝所有已接受请求的唯一 response/settled。无真实外网、凭据或窗口。
- Windows/Linux 最终 workspace tests `--locked`、all-targets strict Clippy `--locked -- -D warnings`、fmt check 全通过。CLI 单测 62、JSONL 集成 24（原 19）、session 集成 8，GUI 26；Runtime 单测 Linux 130 / Windows 118，原 session 集成 31、host-state 6、extension 10 全保留。无新依赖、skip/ignore、断言放宽或测试重试；Windows 仅用 `CARGO_BUILD_JOBS=1` 限制构建并行，不改测试调度/超时。
- 日志：`/tmp/routing-workspace-{linux,windows}-final.log`、`/tmp/routing-clippy-{linux,windows}-final.log`、`/tmp/routing-fmt-{linux,windows}-final.log`。本地门禁不代表远端 CI/Dependabot 已确认。
- **失败证据**：`/tmp/routing-cli-focused-linux-initial.log` 中新测试错误假设生成 ID 有 `session-` 前缀，实际共享生成器为时间/计数 ID；改为严格验证实际唯一默认会话 ID 及无意外新建，未改变产品实现。`/tmp/routing-clippy-linux-initial.log` 保留 needless generic borrows 和 bool match 诊断，已按实际类型/if 表达式修正，无 lint allow。根/队列路由边界经审查主动拆为 typed phases 并增加别名改指回归，不通过重试或削弱断言掩盖问题。
- 文档同步 `JSONL.md`、`SESSIONS.md`、`ARCHITECTURE.md`、`USAGE.md`、`PARITY.md`。剩余跨进程 writer 保护、双文件事务/崩溃恢复、wire 会话管理、交互 RunQueue、deadline、Feishu 磁盘接入、资源诊断、依赖维护及远端核验另行推进。

### JSONL 磁盘 session 路由：实施方案（2026-11-12）

- 新增显式 `toy jsonl --session-store`，默认不启用，保留旧 wire `session_id` 仅为 metadata 的行为。开启后固定进程启动项目根，`run.session_id` 仅接受共享校验通过且已存在的 managed ID；不接受任意文件路径，不隐式创建未知 ID。省略 ID 继续当前会话，成功响应返回实际 session ID 供调用者恢复。
- 仍只有一个 Runtime/一个活动 batch，仅在新根 run 上切换；队列继承根上下文。候选完整树先恢复/构建，再保存当前 Runtime，全部成功才安装，避免读取失败覆盖当前状态或切换丢弃未保存 canonical 状态。同 ID 不从磁盘重载，防止失败导出后的旧状态覆盖内存。
- reader 保持独立以即时处理控制，Runtime 仍由执行线程独占；宿主锁保护缺省 session ID 更新和 batch settlement。路由失败返回结构化错误，不调用 provider、不在旧会话上执行输入，已接受队列逐个最终拒绝并恰好一次 settled，不伪造执行生命周期。
- 保留树优先、tree-only、坏树不回退、模型/权限为显式宿主配置、JSONL stdout 逐行 flush JSON、非交互权限和 stdin null。新增 hermetic 单元/loopback 黑盒测试覆盖跨会话恢复、默认 ID 更新、完整树分支/archive、拒绝未知/非法/坏树、保存失败的原子切换、队列和取消边界及默认模式兼容。
- 不新增依赖，不实现跨进程 writer 锁、任意路径/项目切换、命名会话创建/管理 wire API、deadline 或并行 session。同步更新协议及会话文档，完成双平台 workspace tests、strict all-targets Clippy 和 fmt check，保留失败证据后独立提交/推送。

### CLI/GUI 树状态整体接入：完成与验证（2026-11-12）

- Commit：`7fe0015 feat(hosts): preserve canonical session trees across CLI and GUI`。
- Runtime 增加显式外部路径 state API、共享树编辑/metadata/typed compaction 入口；托管列表合并并去重树和导出，支持 tree-only，坏树不回退。JSON 路径邻接 sidecar，非 JSON 路径使用 `.toy-session-trees/<完整原文件名>.tree.json`。保留 `.tree.json` 线性目标和 `.tree` ID 后缀（含 ASCII 大小写变体），防止相互覆盖；少见旧命名需要显式迁移。
- CLI 新建/恢复、model/permission/JSON/内部 prompt 重建均携带完整树；离线 clear/compaction 保存候选成功后安装。错误/取消也保存实际 Runtime 状态，JSONL 保存失败给出唯一结构化 `session_save_failed` response，最终宿主 `agent_end.ok` 为 false；未改变 wire session_id 只作 metadata 的边界。
- GUI worker 传入/返回完整树；初始化失败也尝试保存并发送明确最终状态。停止只请求取消并拒绝权限等待，保留任务至 `SessionFinished`；退出取消所有项目任务并继续轮询，失败缓存重试仍失败则取消正常退出。worker 断连不伪造历史，并取消当次待退出请求；强杀、断电、worker panic 无最终状态不在保存保证内。
- GUI 编辑/删除/重新生成、typed compaction、标题及子会话分支均使用 canonical 状态；分支保留完整工具前缀和相应 archive，父树不动。项目根规范化，任务及失败缓存按 `(project_root, session_id)` 隔离；权限弹窗显示来源。失败内存树覆盖列表/重选状态，包括从未成功落盘的会话。后续 worker 成功保存会清除同 key 的旧缓存，防止退出重试覆盖新状态。
- 新增 Runtime 宿主集成 6 项、CLI 黑盒 8 项；GUI 现共 26 项单测，包括真实 Runtime 多工具取消、原 ID/完整已记录输出/跳过工具无副作用、权限等待取消、setup/export 失败、跨项目同名任务、编辑/重生成/压缩/rename/history、退出等待与失败重试、旧缓存不覆盖新 canonical 状态。移除 2 项 UI 拼造历史测试，用真实 Runtime 及严格完整树比较替代；另验证 Unicode 有界显示。无需真实凭据、外网或窗口，CLI 使用 loopback provider fixture。
- 最终 Linux/Windows 均通过 workspace tests `--locked`、all-targets strict Clippy `--locked -- -D warnings`、fmt check。Runtime 单测 Linux 130 / Windows 118，session 集成 31、host-state 6、extension 10、JSONL 19、CLI sessions 8、GUI 26；既有联网 smoke 的 ignored 不变，无新增依赖、skip/ignore、断言放宽或测试重试。Windows 仅设置 `CARGO_BUILD_JOBS=1` 限制构建并行，不改变测试调度/超时。
- 最终日志：`/tmp/hosts-workspace-{linux,windows}-final.log`、`/tmp/hosts-clippy-{linux,windows}-final.log`、`/tmp/hosts-fmt-{linux,windows}-final.log`。本地门禁不代表远端 CI 或 Dependabot 已确认。
- **保留失败证据**：初轮新测试错误使用了无 PartialEq 的 SessionTree、不存在的 permission API/ToolResult.content 和错误 CLI 命令/确认 flag；分别补全完整树 Eq、使用真实 authorize/output 和正式命令修正。`/tmp/hosts-focused-linux.log`、`/tmp/hosts-{gui,cli}-focused-linux*.log` 保留诊断。取消 fixture 初版在工具返回前取消，因此真实 Runtime 正确标 error；现明确在第一条 ToolCallEnd 取消，继续严格断言第一条完整成功结果与第二条未执行工具的取消结果，不放宽断言。初次严格 Clippy 问题已修复，无全局 allow；日志 `/tmp/hosts-clippy-linux-{initial,v2}.log`。权限来源显示的 key 可见性编译错误保留于 `/tmp/hosts-workspace-{linux,windows}-visibility-failed.log`，已改为 crate 内可见。初轮全量测试输出通过但 shell exit 变量传递错误令包装命令返回 2，最终改为无变量 `&&` 链确认真实门禁状态。
- 仍不提供双文件事务、跨进程 writer 锁、fsync/断电保证或 Windows rename 备份窗口自动恢复；UI 删除不是磁盘安全擦除，工具自身输出上限/artifact 策略不变。Feishu 磁盘接入、JSONL session routing、交互 RunQueue、wire deadline、资源诊断及依赖维护继续后续切片；历史依赖维护风险和远端验证缺口不因本地通过而关闭。

### CLI/GUI 树状态整体接入：实施方案

- 一次迁移宿主恢复、model/permission/输出模式 Runtime 重建、手动/自动压缩、编辑/删除/重新生成、分支、新建、重命名与保存；不只替换磁盘 API。宿主始终携带完整树，展示 Session 仅是投影，不复制 Agent Loop。
- Runtime 提供共享的树投影修改/压缩/metadata 方法和显式路径 state API，CLI 外部 JSON 路径使用邻接 `.tree.json`；非 JSON 旧路径使用同目录 `.toy-session-trees/<原文件名>.tree.json`，避免不同扩展名冲突。tree-only 会话可恢复和列出；坏树不回退旧导出。相邻树文件是新的权威恢复来源，旧 reader 兼容导出不作修改入口。
- CLI 交互及离线 resume 命令均用树状态，清空离线会话记录 revision 而非删历史；模型 marker 只记录显式宿主配置。所有重建先构造并恢复完整树，再原子安装；错误/取消也保存 Runtime 已记录的 canonical 状态，保存失败不谎报成功。新 ID 复用 Runtime 唯一序列生成器。
- GUI worker 接收/返回完整树，真正结束后在 worker 内保存 canonical 状态；AgentError 只是诊断，不抢在 SessionFinished 前移除任务。显示文本/截断输出不再构造工具 ID/结果。停止保留任务至完成，取消权限等待；退出取消所有项目/会话任务、保持事件轮询到全部结束后再关闭，保存失败保留内存并阻止正常退出，允许再次退出重试保存。不保证强制结束进程/断电下的保存。
- GUI 编辑/删除/再生成通过共享树修改 API；压缩通过 typed compaction。分支只复制选定的完整 typed 前缀及相应 archive，保留父树；不再把半个 assistant tool call 剥成文字当作有效完整交换。标题同步树 metadata。并发运行中禁止编辑/重命名/删除同一会话；失败保存的跨项目状态在宿主内保留并可重试。
- 补充无需网络/凭据/真实窗口的确定性测试：外部路径和 tree-only 列表、坏树拒绝、CLI 离线修改及重建保留未选分支、GUI canonical 完成/取消/权限等待/保存失败及退出状态。删除 UI 拼造历史的旧测试，以真实 Runtime 历史的更严格断言替代，不跳过或降低原断言目的。
- 执行 Windows/Linux workspace tests、all-targets strict Clippy、fmt；Windows 构建使用 `CARGO_BUILD_JOBS=1` 避免上一切片已确认的并行链接内存不足，不修改测试并行度/断言/超时。不新增依赖。双文件事务、多进程写锁、Windows rename 崩溃恢复、JSONL session 路由仍不在本切片内。

### 上下文修改增量：完成与验证（2026-11-12）

- Commit：`feat(runtime): preserve context edits as session tree revisions`。
- 完成 `ConversationRuntime::replace_active_messages`，目标工具交换先校验；成功以 typed splice 改变有效上下文，保留 archive/metadata/宿主绑定及所有原 entry。无操作不追加 entry、不重置 tracker；非法修改不改变内存 session/tree/usage。
- 新增 `SessionEntryKind::ContextRevision` 和 version 2 格式；旧 0/1 继续读取，未知版本拒绝。首次修改升级，后续 turn/compaction/切分支不降级。旧 reader 不支持修改后的 version 2 树；外部穷尽 enum 匹配需适配。
- 新增 8 个确定性测试（session 集成共 31 项）：单消息 splice、完整工具交换删除、未配对工具修改原子拒绝、截断/清空/无操作、修改前 tip 往返、重复压缩后摘要编辑及清空仍保留 archive、state 保存恢复、后续真实 provider 请求、插入边界和恶意 serde delta。原未知版本测试改用 `u32::MAX`，继续明确拒绝未知格式。
- 最终 Linux / Windows workspace tests `--locked`、all-targets strict Clippy `--locked -- -D warnings`、fmt check 全部通过。runtime 单测 Linux 130 / Windows 118、session 集成 31/31、extension 10/10、JSONL 19/19；既有联网 smoke test 保持原 ignored，无新增依赖、skip/ignore、断言放宽或测试重试逻辑。
- **保留失败证据**：Windows 首次默认并行构建在运行测试前失败，日志 `/tmp/revision-workspace-windows.log` 包含 MSVC `LNK1102: 内存不足` 及多个 rustc 进程异常退出；随后只设置 `CARGO_BUILD_JOBS=1` 限制构建并行度（非测试并行度），全量门禁通过。没有修改 timeout、测试调度或项目默认构建配置。
- 最终日志 `/tmp/revision-workspace-{linux,windows}-final.log`、`/tmp/revision-clippy-{linux,windows}-final.log`、`/tmp/revision-fmt-{linux,windows}-final.log`。本地门禁不代表远端 CI/Dependabot 已确认。
- 文档明确删除仅移出上下文、不是敏感数据擦除；旧 tip 可以恢复但未必作为 leaf 出现在 `branches()`；Usage 仍非跨分支实际付费总账。
- 仍未迁移 CLI/GUI 入口，未改变 GUI 的停止/退出行为；下一实现切片整体迁移宿主，不把此 Runtime 前置当作宿主接入完成。磁盘事务、并发保存及 Windows 崩溃恢复仍未实现。

### 宿主树接入前置：上下文修改增量方案

- 入口审计发现 CLI 的 model/permission/JSON 输出/恢复/手动压缩等路径只传递线性 session；GUI 的编辑、删除、重新生成直接改线性消息，停止/退出还会用截断过的流式显示内容拼接工具历史。不能仅替换 load/save，否则会丢失未选历史或把展示内容当作 canonical payload。
- 本前置切片先补 Runtime `replace_active_messages`：验证完整目标工具交换后追加 typed `ContextRevision` entry，以最大公共前缀/后缀计算单个 splice 增量；保留旧 entry、archive、metadata 和工具完整 payload，不复制整个 session 快照。失败不变；相同消息不追加空操作。
- 树格式在首次上下文修改时升为 version 2，旧 version 0/1 继续读取；后续追加消息不得降级版本。未知版本、无 delta 的修改 entry、kind/id 错配、溢出/越界 splice、无效消息和不完整工具交换均拒绝。公开 `SessionEntryKind` 新增 `ContextRevision`，外部穷尽匹配需适配。
- Usage 继续按选中投影的 active + archive 重建，不冒充跨分支全部计费总账；删除/截断仅改变当前上下文，旧 tip 可用 Runtime fork 恢复。
- 确定性测试覆盖编辑/删除/截断/清空/无操作、工具交换原子拒绝、压缩后修改及分支往返、保存加载与格式版本、恶意 serde delta。双平台 workspace tests/strict Clippy/fmt 验证后独立提交，再整体迁移 CLI/GUI；本前置不声称宿主已接入。
- 后续宿主切片：CLI 保留外部 session 路径的邻接树语义，列表排除 tree 文件并识别 tree-only session；GUI worker 传入/返回完整树，停止保持任务至最终状态、最终 canonical 状态落盘，退出取消/保存不使用 UI 文本伪造工具历史。编辑/删除通过 Runtime 修改入口，标题改动同步元数据，分支操作不覆盖父树。并发写锁和 Windows rename 崩溃恢复仍另行设计。

### Session Tree / Agent Loop：完成与验证

- Commit：`feat(runtime): resume and fork lossless session trees`。
- 完成 Runtime 持有并同步无损树：user/assistant/tool/verification 消息、取消/错误历史、compaction 增量与 model/system marker；resume/fork 先验证结构、payload 和当前工具配对，失败保留原内存状态及宿主 provider/tool/policy/extensions。
- 增加 `SessionBranchMetadata`、tree-first state load/save、旧线性和匹配展示树迁移。旧 `.json` 格式不变；树权威恢复不依赖过期/缺失/损坏导出，旧 API 仍可独立读取线性数据。已有 archive usage 在 resume 时不再漏算。
- 修复所有 tree/state 路径的 ID 校验（含 Windows drive/ADS 冒号及 NUL）、临时文件同进程重名风险；拒绝目录目标，替换失败尽力清理临时文件。
- 新增 23 个确定性 Runtime 集成测试：真实分支往返、结构化工具和 usage/archive、错误/取消及多工具结果补齐、自动/重复 compaction、model/system metadata、保留扩展绑定及观察器、旧格式迁移、损坏/缺失 payload、非法工具交换、过期导出与保存失败恢复。
- 最终 Linux + Windows 均通过 `cargo test --manifest-path rust/Cargo.toml --workspace --locked`、`cargo clippy --manifest-path rust/Cargo.toml --workspace --all-targets --locked -- -D warnings`、`cargo fmt --manifest-path rust/Cargo.toml --all -- --check`。Windows 使用独立 `rust/target-windows`；runtime 单测 Linux 130 / Windows 118，新增 session 集成 23/23、既有 extension 集成 10/10、JSONL 黑盒 19/19。原有 `live_stream_smoke_test` 因网络/凭据要求保持既有 ignored，未新增 ignore、放宽断言或加入重试。
- 日志：`/tmp/session-workspace-{linux,windows}.log`、`/tmp/session-clippy-{linux,windows}.log`、`/tmp/session-fmt-{linux,windows}.log`。无新依赖或 lockfile 修改；本地通过不代表远端 CI/Dependabot 状态已确认。
- 限制：不是双文件事务、fsync durability 或多进程锁；Windows rename 备份崩溃窗口仍在。仅保存线性 session 的宿主尚未迁移，不声称 CLI/GUI/JSONL session 路由已使用新 API。旧展示树未选分支缺失原 payload 时保留展示但不猜测执行恢复。详见 [SESSIONS.md](SESSIONS.md)。
- 下一步：成套迁移 CLI/GUI 的恢复、编辑、compaction、model/permission 重建和保存入口，再推进 session 路由、交互 RunQueue、并发写保护及完整崩溃恢复。

### Session Tree / Agent Loop：实施方案

- 先完成宿主无关 Runtime/SessionStore 切片；CLI/GUI 的交互恢复入口、队列和 session 路由另行接入，不复制 Agent Loop。
- 树增加兼容式可选字段，保存 canonical message JSON（含完整工具配对和 usage）、迁移基线及 compaction 增量。旧线性 JSON 不改格式；旧展示树只有在与 companion 线性历史匹配时补全无损 payload，不能将压扁的工具文本冒充有效工具历史。
- Runtime 持有并同步树；提供原子验证后 resume/fork、branch metadata、显式 model/system marker 和实际 compaction 应用入口。错误/取消已追加的消息也写入树；分支切换拒绝未配对工具上下文，失败保留原状态。
- 新增 tree-first state load/save：`.tree.json` 为恢复来源，线性 `.json` 为兼容导出；缺少树时迁移旧 session，损坏树不静默回退。保存先树后线性，明确不是双文件事务或多进程并发锁；并发写和 Windows rename 崩溃窗口仍独立跟踪。
- 增加确定性 provider/tool 测试覆盖真实 turn、分支往返、工具配对、取消/错误、重复 compaction、旧格式迁移、损坏输入和 stale 线性导出。双平台 workspace tests、strict Clippy 和 fmt 后记录结果并独立提交。

### Windows Job Object 清理：实施方案（用户已确认）

- 新增 Windows-only `process-wrap` 安全封装及其 Windows 类型依赖；关闭不需要的默认 features。创建 suspended 子进程、分配 job 后恢复，保留 CREATE_NO_WINDOW，启用 kill-on-job-close；分配失败返回错误，不回退 taskkill/PID。
- Context-aware bash 保持 Unix process group；Windows 使用持有 job 的私有 child adapter，即使 root 提前退出也能按 job 终止。正常结束释放 job，不遗留不持有管道的后台子孙；legacy `execute_bash`（含显式 background）本切片不变。
- 不把 wrapper 的 wait 返回当成子孙全部退出的证据：取消后关闭 job 并等待 stdout/stderr reader 真实结束，不使用 runtime shutdown timeout，也不放宽既有 10 秒断言。
- 添加自包含原生进程 fixture，覆盖 root 提前退出、继承管道、子孙延迟副作用与 drop 清理；错误/拒绝启动路径用可控 wrapper 注入测试。执行双平台 workspace tests/strict Clippy/fmt、Windows deadline 与 JSONL 重复回归，扫描新增 registry 依赖安全状态。

### Windows Job Object：完成与验证记录

- 新增私有 `ToolProcess`；Windows-only `process-wrap 10.0.1` + `windows 0.62.2` 提供安全 API/类型，workspace `unsafe_code = forbid` 不变。不执行 taskkill，不把缓存 PID 当清理句柄；job 分配失败即错误，不降级。正常前台完成即关闭 job，因此 quiet background 后代也不再留存。
- wrapper 的 completion-port poll/wait 不作为整个 job 的退出证明：仅借用内部 native root 获取 status，持有外层 job 直到清理结束，不用会丢失所有权的 `into_inner`。Windows 取消后关闭 job，再 join 两个真实 reader；没有 abort blocking read、shutdown timeout、放宽断言或新增 ignore/skip。
- 新增 3 项 Windows 行为测试及 1 个原生 fixture：三代进程、root/中间进程提前退出且孙进程持有双管道时仍能终止并得到 EOF；无输出管道的 quiet 孙进程用私有 loopback socket EOF/reset 正向证明被清理，并检查无延迟写入；注入分配前 wrapper 安装失败，验证 suspended 命令不执行且无 fallback。临时目录/当前测试可执行文件/动态本地端口，不依赖开发者路径、远程 API 或全局环境修改。仅 fixture 故意 orphan 的 spawn 局部 allow `clippy::zombie_processes`，外围 job 持有清理责任。
- 最终 Linux/Windows workspace `cargo test --locked`、workspace/all-targets `cargo clippy --locked -- -D warnings`、`cargo fmt --check` 均通过；Windows runtime 118 passed，JSONL 19 passed。日志 `/tmp/job-workspace-{linux,windows}.log`、`/tmp/job-clippy-{linux,windows}.log`。
- 最终重复回归：既有 100ms deadline 用例 10/10，通过 trace 记录 runtime drop 在 123–129 ms 完成；原生 fixture 全组 10 轮（每轮 4 个测试）通过；JSONL 全部 19 个黑盒连续 5 轮通过。日志 `/tmp/job-deadline-final-repeat.log`、`/tmp/job-native-final-repeat.log`、`/tmp/job-jsonl-final-repeat.log`。未发现本轮失败，不把有限重复当作对任意宿主/特权干扰的普遍保证。
- 锁文件仅新增 9 个 registry 包、无现有版本更新；新增项 OSV querybatch 均无 advisory 匹配。这是增量扫描，5 项既有 unmaintained 与远端 Dependabot/CI 未确认状态不变，详见 [DEPENDENCY_SECURITY.md](DEPENDENCY_SECURITY.md)。
- 下一步按既定路线推进 Session Tree resume/fork/branch metadata 与 Agent Loop；legacy/MCP、外部 broker/service 非成员进程的清理和完整 sandbox 仍单独规划。

### Windows 进程清理诊断：方案与证据（Job Object 修复前）

- 保持当前清理语义，先为 shell 准备/spawn、取消观察、tree helper spawn/wait、root kill/reap、pipe reader abort、runtime drop 添加显式 opt-in 的分段诊断；stderr 单行 JSON，不写命令、输入、cwd、凭据或 session 内容。
- 默认关闭诊断；测试验证开关、固定字段、时间顺序、stdout 协议隔离；使用真实 Windows deadline/JSONL 回归收集阻塞阶段，而不是仅凭约 300 秒耗时推断 taskkill。
- 确认阻塞阶段后再决定清理方案；有限等待必须同时验证 descendants/继承句柄收尾，不重复提交上一切片已撤回的半成品。Job Object 或新增安全包装依赖涉及安全边界，先说明方案，保持 `unsafe_code = forbid`。
- 不提高既有 10 秒断言、不跳过测试；修复和诊断结论以证据为准，无法复现也明确记录。
- 已捕获一次 457 ms → 300558 ms 的 runtime drop 阻塞；helper 已在 457 ms 前返回。另一次 helper exit 255，临时测试诊断显示子进程无法终止、操作不受支持；Git `bin/sh.exe` 原生链路观察到额外 `conhost.exe`。临时完整路径/本地化诊断不保留在生产 trace 中。
- 候选修复曾验证绕过 Git `bin/sh.exe` launcher，选用同一安装根下 `usr/bin/sh.exe`，但仍复现 runtime drop 424 → 300455 ms，因此该实验已完整撤回，shell selection 保持不变。不用 runtime shutdown timeout 掩盖未结束的 reader。
- 诊断子切片提供 `TOY_PROCESS_TRACE=1`，默认关闭；具体证据、字段、隐私边界及未实现的 Job Object 方案见 [PROCESS_DIAGNOSTICS.md](PROCESS_DIAGNOSTICS.md)。新增依赖及“无法分配 job 就拒绝执行”的行为变化需用户确认；已只读审查 `process-wrap` 10.0.1，未改 Cargo.toml/lock。

### Windows 诊断子切片：完成与验证记录（修复前）

- 实现仅 stderr、内容无关、默认关闭的 trace；保留原清理/等待与 shell 发现语义。没有新增依赖、放宽 unsafe 或调整 timeout 断言，也没有合入已证伪的 backend/shutdown timeout 试验。
- 新增 4 个 trace 单测：显式开关、关闭时无输出、固定 JSON 字段/计时/关联及 helper exit code、坏 sink 错误；不修改全局环境来验证开关。新增 Windows native foreground/root 生命周期测试（fixture 自行在一秒后退出，不用缓存 PID 清理），以及 CLI stdout 协议隔离/诊断不含命令或凭据的真实进程黑盒测试；共 6 个新增测试。
- Linux 最终 workspace tests `--locked`、workspace/all-targets strict Clippy `--locked -- -D warnings`、fmt check 全部通过。日志 `/tmp/process-trace-linux-tests-final.log`、`/tmp/process-trace-linux-clippy-final.log`。
- Windows 新增 5 个 runtime 测试通过，JSONL 全部 19 个黑盒通过；独立执行的 workspace/all-targets strict Clippy 和 fmt check 通过。日志 `/tmp/process-trace-windows-jsonl-final.log`、`/tmp/process-trace-windows-clippy-final.log`。
- **Windows 最后一次 workspace tests 仍失败**：runtime 113 passed / 1 failed，既有 `context_deadline_is_a_timeout_not_user_cancellation` 再次超出 10 秒，runtime 总计 303.32 秒；见 `/tmp/process-trace-windows-tests-final.log`。此前一次全量通过不构成稳定性证明，不重试到绿后掩盖失败；没有新增 skip/ignore。直接定位证据在 `/tmp/process-trace-windows-repeat.log`，失败 backend 试验在 `/tmp/process-trace-backend-repeat.log`。
- 下一步需确认 Windows-only 安全 Job Object 封装与 job 分配失败即拒绝执行的策略；之后补 root 提前退出/继承 pipes/子孙无延迟副作用等确定性测试，再谈修复通过与重复稳定性。远端 CI 状态未确认。

### Extension 工具与观察型事件 hook：方案

- 已信任 manifest 只声明能力，不执行 entrypoint；宿主显式绑定进程内工具处理器和观察型 AgentEvent hook，再原子安装到 ConversationRuntime。
- 工具使用隔离命名空间，保留既有 permission/pre/post hook 与 RunContext 路径；校验声明、事件名、重复绑定及宿主保留名称，未绑定能力拒绝安装。
- 所有共享宿主通过 runtime 获取相同事件；队列只在整批完成时触发 settled hook。hook 返回错误记录为有界结构化诊断，不隐式批准权限或向 stdout 输出。
- reload 通过重新发现、绑定、验证、原子替换完成；失败保留旧扩展，移除不再保留旧工具/hook。
- 增加真实 ConversationRuntime 工具/事件/权限/取消/队列及 registry reload 测试；回归双平台 workspace tests、strict Clippy、fmt。
- 本切片不包含外部进程/动态库执行、模型工具 schema 发布、宿主自动发现/信任 UI、可改写上下文或批准权限的 hook。

### Extension 执行绑定：完成与验证记录

- `ExtensionRuntime` 实现共享 `ToolExecutor`；使用 `ext__<extension>__<tool>` 隔离命名空间，显式校验宿主保留工具名，未安装扩展不改变基础工具路由。未知声明、冲突、重复/缺失绑定使用结构化错误拒绝。
- `ConversationRuntime::set_extensions` 验证后原子替换；工具仍通过 permission/pre/post hook、RunContext、结构化 ToolCallEnd 和可选 verification；不执行 manifest entrypoint。
- 观察型 hook 接收与宿主相同的 AgentEvent；失败不改变 turn 结果，不打印日志，最近 128 条诊断由宿主显式获取。实现没有上下文改写或隐式权限批准。
- 新增 `run_turn_in_batch` / `notify_settled`；runtime queue 及 JSONL 外部调度各 turn start/end 配对，仅整批完成才通知 settled。失败 turn 同样补齐 agent_end，待处理队列仍由宿主保留或丢弃。
- 新增 10 个真实 runtime 集成测试：结构化工具结果、事件一致性、权限拒绝、取消/deadline、未知/重复/缺失声明、命名空间冲突、基础路由、原子 reload/移除、hook 诊断上限、queue 与 compaction 顺序。JSONL 18 个黑盒测试保持通过。
- 最终提交代码在 Linux/Windows 的 workspace `cargo test --locked`、workspace/all-targets Clippy `--locked -- -D warnings`、fmt check 全部通过。日志：`/tmp/ext-tests-final.log`、`/tmp/ext-clippy-final.log`、`/tmp/ext-windows-tests-restored.log`、`/tmp/ext-windows-clippy-final.log`。未将本地通过视为远端 CI 已确认。
- **仍有 Windows 稳定性风险**：本轮此前两次原始实现测试复现 `context_deadline_is_a_timeout_not_user_cancellation` 约 300 秒等待；独立/全量重跑可通过，不代表根因已修复。`taskkill` 和 reap 无期限等待是待调查路径，尚无逐段计时证据证明具体阻塞点。
- 曾试验有界 helper/reap/runtime shutdown，deadline 连续 5 次通过，但 JSONL `tool_timeout_is_not_reported_as_user_cancellation` 出现 `stderr closes: Timeout`，仍不能保证树和继承句柄收尾。**试验改动及其测试已完整撤回**，最终 `bash.rs` 无 diff；没有延长断言、跳过测试或把半成品修复混入提交。失败日志保留于 `/tmp/ext-windows-tests.log`、`/tmp/ext-windows-deadline-repeat-.log`、`/tmp/ext-windows-tests-final.log`。
- 下一切片优先隔离 Windows helper、root reap、pipe reader/runtime shutdown 的耗时并建立确定性测试，评估 Job Object 或安全包装方案；workspace `unsafe_code = forbid` 不放宽。随后恢复 Session Tree resume/fork/并发保存工作；完整扩展加载器与可变生命周期仍单独规划。

### 2026-11-12（JSONL RunQueue 宿主接入）

- 复用 runtime 队列实现，增加可携带 request metadata 的 typed queue，保留 `RunQueue` 字符串 API；不复制 Agent Loop。
- 新增 `steering` / `follow_up` 请求，在当前 turn 边界按 steering FIFO 优先消费；只接受匹配的活动 batch，最多 64 个待处理 turn。
- `turn_queued` 事件确认入队，每个请求最终恰好一个 response；每个已执行 turn 有 start/end，整批队列耗尽后只发一次 root `agent_settled`。
- `cancel` 只取消当前 turn，队列使用新 RunContext token 继续；`interrupt` 同时取消、清空队列并回复所有被丢弃请求，阻止 interrupt 后重新入队。
- EOF drain 全部已接受工作；非法输入取消活动 turn、丢弃 pending requests，避免错误关闭后仍执行工具。
- 增加 8 个真实 CLI/本地 mock provider 黑盒测试，JSONL 黑盒总数达到 18；新增 7 个 runtime/host 单测，另扩展 compaction 测试验证下一 turn 和整批 settlement 顺序。
- 修复 runtime 多工具取消后的上下文完整性：为尚未执行的 tool_use 补齐被跳过的错误 tool_result 和 ToolCallEnd，不执行其副作用；下一 queued turn 可继续使用合法会话历史。真实 bash 取消 + 未执行写文件调用的黑盒验证此路径。
- 同步 `run_turn_with_queue` 成功时只在队列耗尽后 settled；错误时把 pending queue 留给宿主决策，不提前发出空闲信号。JSONL 宿主为失败/取消后的队列继续分配 fresh token 并完成每个请求响应。
- 黑盒覆盖 priority/FIFO、共享历史、retry 取消后继续、整批 settled、fresh token、interrupt 丢弃响应、64 项上限、错误 run id、非法输入与 EOF；宿主单测确定性覆盖 end/settled 边界和 interrupt 后拒绝入队。
- Windows 整批回归曾出现一次既有工具 timeout 测试超出 10 秒；独立重跑及 5 轮全套 JSONL 重复测试通过。为避免新增 shell 测试同时启动/终止共享 Git Bash/MSYS，Windows 的真实 shell 测试使用测试内互斥锁，未跳过测试或放宽生产权限。
- 验证：Linux/Windows workspace tests、workspace/all-targets strict Clippy、fmt check；协议见 `JSONL.md`，提交见包含本节的 Git 提交。
- 尚未完成：交互 CLI/GUI 的输入队列、session 路由/恢复、wire deadline、增量内容及 Extension 生命周期；未将整个 RPC 阶段误标为完成。

### 2026-11-12（JSONL 运行中取消与黑盒验证）

- CLI 宿主新增独立 stdin/control reader、单活动 RunContext、同步输出锁；运行期间 cancel 不再排在 turn 后面。第二个 run 返回 `run_active`，没有伪装成已完成的 RunQueue 调度。
- provider adapter 实现 context-aware stream，在 HTTP headers、SSE、retry/backoff 和非流式 fallback 等待期间均可丢弃请求 future 并取消；下一轮使用新的 RunContext，不继承取消标记。
- 生命周期实时输出：每轮恰好一次 start/end/settled，run response 位于 end 和 settled 之间；失败、取消路径也完整收尾。
- 机器模式不再调用交互式权限 prompter；bash 的 stdin 使用 null，避免继承/消费协议输入（实际 Windows 黑盒暴露并验证了这一问题）。
- runtime context-aware bash 补齐工具 timeout，Unix 进程组终止和 Windows `taskkill /T /F` 清理；继续监视 shell 退出后仍未关闭的输出管道，避免取消被 pipe drain 阻塞。结构化结果区分主动取消与超时。
- 增加 10 个真实 CLI + 本地 mock provider 黑盒测试及 1 个 runtime deadline 测试；覆盖取消、复用、错误 id、并发拒绝、工具子进程、超时、权限拒绝、provider 错误、malformed input、EOF 与 stdout 纯协议。
- Windows 验证修复 mock socket 继承 nonblocking，以及 bash 测试和环境变更测试之间的共享环境锁问题；未新增环境依赖跳过。
- 协议与限制见 `JSONL.md`；RunQueue、wire run deadline、session 路由/恢复、主动脱离进程的强清理仍未完成。
- 验证：Linux/Windows workspace tests、workspace/all-targets strict Clippy、fmt check；提交见包含本节的 Git 提交。

### 2026-11-12（依赖安全与跨平台工程门禁）

- 基线提交：`1029757` 完成 workspace Clippy 清理，`9ef9ff2` 使可选 Python 测试可在无 Python 主机运行。
- 安全：逐项扫描锁文件全部 registry 包，升级 TLS/QUIC/XML/Markdown 等依赖；升级 Windows `tray-icon` 并禁用未使用的 Linux backend，彻底移除含 unsoundness 的旧 glib 依赖链。
- OSV 复扫：没有已知漏洞或 unsoundness 命中，保留 5 项上游未维护提示，不设置 advisory ignore；详情、版本及剩余迁移任务记录于 `DEPENDENCY_SECURITY.md`。
- 限制：GitHub Dependabot alerts API 返回 401，不能宣称远端历史 10 条告警已经关闭；推送后仍需远端重新扫描。
- 完成计划 Phase 0 的完整 CI 门禁：Ubuntu + Windows 矩阵、workspace tests、workspace strict Clippy、fmt、`--locked`，另增加每周/手动 RustSec audit。
- 修复 Windows-only 托盘原始指针借用、重复匹配和字体文档 lint，实际 Windows 编译验证新版托盘 API。
- 验证：本机 Linux/Windows `cargo test --manifest-path rust/Cargo.toml --workspace --locked`、`cargo clippy --manifest-path rust/Cargo.toml --workspace --all-targets --locked -- -D warnings` 和 fmt check 通过。
- 未完成任务仍保留：JSONL 并发取消、RunQueue 宿主接入、Extension 执行生命周期、Session Tree 恢复/并发保存、资源 reload 和 `/doctor`；本切片没有把这些标记为完成。
- 提交：依赖修复 `5cfd15c`；工程门禁见包含本节的 Git 提交（分开提交，便于回滚）。

### 2026-03-31（初始记录）

- 完成：阅读 Pi 1.5.1 的 Agent Loop、Session Tree、Compaction、Resource、Extension、SDK、CLI/RPC 设计。
- 完成：审查 Toy 的 runtime、tools、session、config、hooks、prompt、CLI/GUI 边界。
- 完成：确定优先级为“收敛 runtime → 稳定事件/工具协议 → Session Tree → ResourceLoader/Extension → 安全与多宿主”。
- 完成：Phase 0/Phase 2 的 session 持久化可靠性切片，使用带进程 ID 的临时文件和跨平台安全替换。
- 完成：Phase 1 的低层 run 生命周期事件，新增 `AgentEnd`，与 `AgentSettled` 保持语义区分。
- 完成：验证事件改为使用验证命令的结构化成功状态，不再通过最近一条消息是否包含 `failed` 推断结果。
- 审查：当前工作区的大批 Rust/Python 修改经 `git diff --ignore-space-at-eol` 对比后确认均为 CRLF/LF 换行差异，未发现额外语义改动；不将其混入 Runtime 改造。
- 完成：补充根目录 `.gitattributes`，统一源码、配置和 Markdown 使用 LF，PowerShell 使用 CRLF，降低 Windows/WSL 交替编辑产生伪变更的风险。
- 验证：`cargo` 已通过 WSL 包装器恢复可用；`cargo fmt --manifest-path rust/Cargo.toml --all --check` 可执行，但当前仓库已有文件存在未格式化差异，未自动修改。
- 验证：`cargo test --manifest-path rust/Cargo.toml -p runtime` 通过（83 tests）。
- 完成：session store 增加重复保存回归测试，确认替换后的 session 可读取且不遗留临时文件。
- 修正：`.gitattributes` 改为仅识别文本、不强制转换既有文件换行，避免 Windows 工作区将历史 CRLF 文件持续显示为伪修改。
- 完成：对 Rust workspace 执行 `cargo fmt --manifest-path rust/Cargo.toml --all`，将既有格式差异一次性规范化；仅保留格式调整和本次 runtime 改动。
- 验证：`cargo fmt --manifest-path rust/Cargo.toml --all --check` 通过。
- 验证：`cargo test --manifest-path rust/Cargo.toml -p runtime` 通过（84 tests）。
- 进展：修复了 Windows icon build script 的安全整数转换、runtime 的文档/排序/字符串构造 lint，并为刻意保留的大函数和 hook 参数增加局部说明。
- 进展：继续修复 `api`、`tools`、runtime 测试中的 Clippy 问题，包括 OpenAI 文档标记、Option 链、断言风格和测试专用 lint。
- 验证：格式检查和 runtime 84 项测试通过。
- 已知限制：workspace Clippy 目前进入 GUI/CLI 的大批既有 lint，主要是绘制代码的数值转换、UI 函数长度、Option 风格和局部文档；这些与 runtime 核心无关，后续按 crate 分批清理。
- 完成：GUI 输入框底部增加当前对话的权限模式菜单，支持“需确认”“自动批准”和“完全放行”；选择会随下一条消息传入 runtime，自动批准模式不会再阻塞在权限弹窗。
- 完成：为 `ApiClient` 和 `ToolExecutor` 增加兼容式 `*_with_context` 扩展入口；旧实现无需立即改写，runtime 已通过 `RunContext` 调用新入口。GUI worker 开始使用真实 session/run context，并共享取消令牌。
- 完成：增加公开的结构化 `ToolResult`，包含输出、错误、取消、超时和耗时字段；保留旧 `Result<String, ToolError>` 实现，并由兼容适配层自动包装，runtime 已消费结构化结果。下一步将让 bash/MCP/provider 直接填充这些字段。
- 完成：`AgentEvent::ToolCallEnd` 增加 `duration_ms`、`cancelled` 和 `timed_out`，宿主可以在不解析工具输出的情况下展示执行诊断。
- 完成：`RunContext` 增加明确的 `is_timed_out()`，结构化工具适配层现在能区分主动取消与 deadline 超时。
- 完成：runtime 新增 `execute_bash_with_context`，bash 使用 tokio 子进程、独立 stdout/stderr reader 和 cancellation polling；收到取消后会终止子进程并回收进程，返回 `interrupted` 结构化结果。GUI 的 bash executor 已接入该入口，普通旧 API 保持不变。
- 完成：GUI Anthropic SSE client 接入 `ApiClient::stream_with_context`；流读取期间以短轮询响应 `RunContext` 的取消/deadline，停止生成不必等下一条 SSE 事件到达。
- 完成：MCP executor 接入 context-aware 调用；MCP 请求期间以可取消等待与 runtime 竞争，主动停止和 deadline 会返回对应错误并由 `ToolResult` 标记状态。
- 完成：verification command 改用 `execute_bash_with_context`，验证过程支持停止和 deadline；PreToolUse/PostToolUse 在取消状态下不会继续启动新的 hook 工作。
- 完成：CLI `CliToolExecutor` 增加 context-aware bash 执行入口，输出格式与原 CLI 保持一致；CLI 的文本和 JSON turn 已迁移到显式 `RunContext`，并通过独立 Tokio signal watcher 将 Ctrl-C 转换为当前 turn 的 cooperative cancellation；交互式输入阶段的 Ctrl-C 仍由 rustyline 自身处理。
- 完成：扩展 `ToolResult` 的结构化结果 schema，加入 `stdout`、`stderr`、`exit_code` 和 `content_blocks` 字段；兼容旧工具时自动将成功输出映射到 stdout、错误输出映射到 stderr。具体 bash/MCP executor 的字段填充和 UI 展示继续推进。
- 完成：CLI 和 GUI 的 bash context-aware executor 开始填充结构化 bash 结果，包括 stdout、stderr、interrupted 状态、耗时和 structured content；旧的 output 字段继续保留兼容。
- 完成：`BashCommandOutput` 增加可序列化的 `exit_code`；Unix/Windows 工具路径、超时和取消结果均显式填充退出码（取消/超时使用 `None`），并传入 `ToolResult`。
- 完成：MCP executor 增加 structured result 入口，记录 MCP 文本内容块、耗时、取消和超时状态；旧的字符串执行入口继续兼容。
- 完成：`AgentEvent::ToolCallEnd` 现在传递 `stdout`、`stderr`、`exit_code` 和 `content_blocks`，并由 runtime 的 `ToolDiagnostics` 在工具执行、权限拒绝和 hook 场景下统一生成。
- 完成：GUI 工具卡片在工具结束时显示耗时、exit code、取消、超时或错误状态；原始工具输出仍保留在卡片内容中。
- 完成：CLI 人类可读模式在 bash 工具执行后通过 stderr 显示耗时、exit code、取消、超时或错误状态；JSON 模式保持 stdout 协议输出不变。
- 完成：API retry/backoff 增加 context-aware 入口；GUI provider stream 和非 stream fallback 都使用当前 `RunContext`，取消/超时会打断请求和 retry backoff，不再等待整个退避周期。
- 完成：bash 大输出超过 64 KiB 时自动保存到项目 `.toy/tool-output/`，结果继续携带 `raw_output_path`；GUI 工具卡片已有可展开/滚动区域，CLI/模型仍接收兼容的 stdout/stderr 结果。
- 完成：CLI 人类可读诊断在大输出落盘时显示原始输出文件路径；JSON 模式仍只通过 stdout 输出协议数据。
- 完成：新增宿主无关的 `RunQueue`，支持 steering、follow-up、interrupt；steering 优先于 follow-up，interrupt 会清空待处理工作并由宿主在 `AgentEnd`/`AgentSettled` 之间决定下一步调度。
- 完成：`ConversationRuntime::run_turn_with_queue(...)` 接入队列消费；首个 turn 使用宿主 permission prompter，后续排队 turn 使用已配置的非交互权限策略，并复用同一个 `RunContext`。
- 完成：新增 `SessionTree`、`SessionEntry` 和 `SessionEntryKind` 基础模型，支持 entry ID、parent ID、active branch 和 fork；现有线性 session 格式保持不变，后续可增加持久化和 legacy migration。
- 完成：`SessionTree` 增加 serde JSON round-trip API，支持树状态持久化和恢复；现有 session JSON 不受影响。
- 完成：增加 `SessionTree::from_linear_session(...)`，可将旧线性 session 的消息投影为 root-to-leaf tree，不修改原 session；system/user/assistant/tool 角色和基本内容均保留。
- 完成：`SessionStore` 增加独立的 `.tree.json` 保存、加载和路径 API，采用与 session 相同的临时文件替换策略，避免破坏旧 `.json` session。
- 完成：增加 `fork_session(...)`，可按消息前缀创建带 `parent_id`/`fork_index` 元数据的新 session，并同步清理关联 tree 文件。
- 完成：增加 `load_or_migrate_session_tree(...)`，首次读取旧线性 session 时自动构建并原子保存 `.tree.json`，后续直接读取树文件。
- 完成：增加 `SessionTree::project_active_branch()`，将 active branch 投影为模型可用的 user/assistant/tool/system 消息；compaction 和 model-change marker 保留在树中但不直接作为普通模型消息发送。
- 完成：新增宿主无关 `ResourceLoader`，发现项目 `.toy/skills/*.md` 与 `.toy/extensions/*.md`，先返回 descriptor，调用 `load(...)` 时才读取内容，支持多 root 和路径去重。
- 完成：ResourceLoader 增加 project/user origin 和优先级；同名同类资源由 project 资源覆盖 user 资源，并暴露 `with_user_root(...)`。
- 完成：增加 `load_trusted(...)` project trust 边界；未显式信任时拒绝加载 user 资源，project 资源保持可加载。
- 完成：增加 `render_skills_prompt(...)`，按稳定顺序延迟加载并渲染 Skills；Extensions 不会被隐式注入 system prompt。
- 完成：CLI 与 GUI 的 system prompt 构建流程接入项目 Skills，项目 Skills 在 prompt 构建阶段加载并追加；Extensions 仍不会自动注入。
- 完成：新增 JSON extension manifest 与 `ExtensionRegistry`，发现 `.toy/extensions/*.json`，解析 extension name、tool names、event names 和 entrypoint，提供宿主注册工具/hook 前的结构化清单。
- 完成：ExtensionRegistry 增加 trust 检查、identifier 校验和重复名称拒绝，避免未信任或歧义 manifest 进入运行时。
- 完成：新增基础 JSONL `ProtocolMessage`，统一 run/cancel/event/response 消息、request/run/session ID 和结构化错误，提供 encode/decode 与 round-trip 测试。
- 完成：协议事件增加版本字段和 typed lifecycle events：`agent_start`、`agent_end`、`agent_settled`、`tool_start`、`tool_end`。
- 完成：建立 GitHub Actions Rust 基线：fmt、workspace test 和 runtime `clippy -D warnings`；workspace GUI/CLI clippy 仍单独跟踪，避免用 lint 豁免掩盖既有问题。
- 完成：修复 runtime 当前 clippy 阻断项，runtime `clippy --all-targets -- -D warnings` 通过。
- 完成：使用本机 Ubuntu WSL2 复现并修复 GitHub Linux CI failure：`tools::skill_loads_local_skill_prompt` 依赖不存在的 `/home/bellman/.codex/skills/help/SKILL.md`，改为测试自建临时 CODEX_HOME fixture；同时修复 Linux-only runtime Clippy 的 `assert_is_empty`。Ubuntu WSL2 workspace tests、fmt check、runtime Clippy 均通过。
- 完成：增加 `record_compaction(...)`、`record_model_change(...)` 和 `append_system_event(...)`，为运行时生命周期事件写入 entry 提供统一入口。
- 验证：`cargo test --manifest-path rust/Cargo.toml -p runtime -p toy-gui`（84 + 10 tests）通过。

### 初始差距清单（2026-03-31 历史快照，不代表当前状态）

当前状态以阶段复选框、最新进度记录及“当前切片”为准；下面保留最初审查结果供追溯。

1. **运行控制链路**：API HTTP、bash、MCP、hook、verification 仍未真正响应 deadline/cancellation；当前主要在 runtime 边界 cooperative 检查。
2. **结构化工具协议**：工具结果仍是 `String`，缺少统一的内容块、耗时、取消、超时、权限和诊断字段。
3. **Session Tree**：当前仍是线性 `messages + archived`，缺少 entry id、parent id、active branch、树导航和正式 compaction entry。
4. **Resource/Skills/Extensions**：缺少类似 Pi 的统一资源发现、按需加载、project trust、reload 和扩展生命周期。
5. **JSONL/RPC**：尚未形成严格的 machine-readable event schema、请求 id、错误协议和 `agent_settled` 完成语义。
6. **宿主收敛**：CLI、GUI、Feishu 仍有各自的 provider/tool adapter 和事件处理细节，需要进一步统一。
7. **安全与可观测性**：路径保护、敏感文件防护、sandbox 强制策略、tool timing、cost、`/doctor` 和配置来源诊断仍不完整。
8. **工程基线**：workspace Clippy 仍有 GUI/CLI 既有 lint；CI 和黑盒宿主测试尚未建立。
- Commit：`docs: establish agent runtime optimization plan`（计划文档和首批 runtime 改造已提交）。

## 完成定义

一个阶段只有同时满足以下条件才算完成：

- 代码边界和公开接口有文档。
- 有单元测试或黑盒测试覆盖核心行为。
- CLI、GUI 和其他宿主没有重复实现同一套 Agent Loop。
- session/config/protocol 具备向后兼容或迁移策略。
- `cargo fmt`、`cargo clippy`、`cargo test` 在受支持环境通过。
- 本文的进度记录包含 commit、验证命令和已知限制。

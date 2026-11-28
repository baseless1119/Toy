# 0.2.0 发布收尾与验收

> 当前工作模式：私有仓库、个人自用。以下公开发行验收记录保留为历史／未来分发检查，不是日常开发前置，也不表示必须完成所有平台或取得外部法律审批。当前工作范围以 [收敛计划](OPTIMIZATION_PLAN.md) 为准；不上传候选、不创建 tag／Release。

状态：**功能冻结，尚未发布 RC 或正式版**（2026-11-13）。不以整个长期优化清单完成作为发布条件，也不把本地门禁等同于远端 CI 或真实交互验收。

## 冻结范围

- 本版主交付目标：Windows／Linux 的 `toy` CLI、`toy-gui` 和已有 opt-in JSONL 能力；不宣称 Pi wire／完整 RPC API 等价或 Rust 公共 API 已稳定。
- Feishu 暂为实验性宿主，配置及权限迁移见 [FEISHU.md](FEISHU.md)。legacy `agent` 和根目录分析／兼容代码不是本版正式入口；不为发布前大合并而另开 Agent Loop 重构。
- 历史／游标、新分支管理、动态资源 reload、外部扩展、wire deadline、Web UI、多 writer 和新的存储事务均进入后续 backlog。现有功能如发现数据丢失、越权或终态错误，仍须修复，不以冻结为由豁免。
- 历史 RC 基线未纳入用户当时的 Codex／API／GUI／README 修改。本轮按个人自用目标独立收敛这些改动：CA 配置 fail-closed，Codex 仅同进程确认连续的新会话；不据此追认旧包包含该功能，也不承诺远端恢复／分支同步。

## 已修复／验证

- [x] Feishu 空名单不再允许所有人：启动要求非空白名单，拒绝空白／带首尾空格 ID；接收层精确匹配，失败不能排队普通输入或 `/new`。
- [x] Feishu 无交互批准的全权限工具必须显式确认 `allow_danger_full_access: true`；旧配置缺字段拒绝启动，不能靠 GUI 配置或消息自授权。
- [x] 新增 8 个安全回归：4 个配置单测、1 个三种拒绝场景 loopback、3 个独立 HOME 的真实进程启动拒绝测试。未修改工具权限／Agent Loop／JSONL wire，没有引入 sandbox 承诺。
- [x] 修复本地验证流程的跨 checkout 共享构建缓存问题：工作区与独立候选、Linux 与 Windows 使用各自隔离 target。不能把源代码根已切换但缓存仍复用的旧结果作为干净发行证据。
- [x] 带用户修改的工作区在隔离 target 下通过双平台 workspace tests、strict all-targets Clippy、fmt；Windows `CARGO_BUILD_JOBS=1`，无新增 skip／ignore／allow。
- [x] 全量 OSV 重扫 487 个 registry package versions；仅原有 5 项 unmaintained 信息提示，无新增 dependency／lockfile 修改或 advisory ignore。此结果不是安全担保，详见 [DEPENDENCY_SECURITY.md](DEPENDENCY_SECURITY.md)。

## 本机续办与 native-root 迁移（2026-11-13）

- 用户授权本机测试及开发续办。Feishu WebSocket／native-certificate 栈升级为 0.30.0／0.8.5，真实移除 `rustls-pemfile / RUSTSEC-2025-0134`，未加 ignore、未改 WebPKI-only；显式保留证书加载失败／部分错误／空根集的 fail-closed 行为。5 项 transport 测试含 6 个 exact TLS 子进程，双平台工作区六门禁通过；`3a528d5` 本地干净 candidate／最终 SHA 六门禁、严格双平台包及实际二进制探针通过；首次 [run 43490948861](https://github.com/baseless1119/Toy/actions/runs/43490948861) 总体 failure：Linux／两项安全检查 success，fresh audit 494 依赖、0 漏洞、3 unmaintained、ignore=[]；Windows Feishu 41/41，但旧 runtime PowerShell shell-root fixture ready 10 秒超时（146/147，Clippy 未执行）。不重跑 workflow；独立测试切片改为原生 exact 子进程 ready／release，同期限、保留 root 存活断言，不改生产 shell。
- 剩余维护决策为 bincode、paste、ttf-parser 三项；后文历史审计中的四项／五项数量保持原样。迁移边界见 [依赖安全](DEPENDENCY_SECURITY.md)。
- 基线 `ff52452` 的真实 Windows 归档完成隔离配置／项目／会话下的两次窗口截图退出和恢复；CLI loopback seed 生成 canonical tree，GUI 两次运行后树 SHA 不变，Windows OCR 两次识别合成中文正文。`3a528d5` 的真实最终 ZIP 也独立绑定包／二进制／树／两张截图摘要并完成两次窗口启动退出与恢复，树不变；其 OCR 两种调用均无输出退出（255／4294967295），原因未知，不称新 SHA 中文 OCR／emoji 视觉通过。只关闭绑定 SHA 的真实窗口脚本子项，不是手工键鼠、emoji 视觉质量、干净机器、Linux 窗口或 Feishu 租户验收；后续新 SHA 仍须独立绑定。
- Linux／WSLg 本机启动失败 `NoWaylandLib`（缺 Wayland 客户端库），保留原失败，不安装／提权或以 Rust 门禁替代真实窗口。OCR 初次 PowerShell 脚本编码失败已保留并改为 ASCII Unicode 转义；不是产品失败。
- 仍禁止上传／tag／Release；法律分发批准及历史未知根因不由助手代签。

## 保存 I/O 取证补片（2026-11-13）

- 显式 `TOY_SESSION_TRACE=1` 的 store 失败诊断已实现；默认关闭，仅 stderr 单行 JSON，保留原生 io::Error／OS code，不改变保存／清理／wire。参见 [保存取证](SESSIONS.md#保存-io-故障取证显式启用)。这只补将来故障的观察能力，旧失败未知根因仍未闭合。
- 四项新单测覆盖严格开关、转义／截断／有界记录、坏 writer，以及 exact 子进程中的真实 create_parent／write_temp／rename 失败、成功保存和只读 stderr；对比原生错误，旧 checkpoint 保留，父环境不变。子进程 10 秒截止、异步并行 drain／wait，超时 kill／reap；无新增 sleep／retry／ignore／allow。
- 首轮 Windows 新测试期望错误混用路径分隔符，以及 Clippy naive_bytecount／too_many_lines 的红灯均保留。改为逐段构造路径、单行 JSON 断言及拆分 helper；未放宽原生错误、终态或删除断言。工作区 v2 及最终异步 fixture 版 v3 双平台六门禁通过（runtime 各 147 单测、JSONL 各 40）；后续候选／HEAD 结果绑定实际 SHA 单独取证，不复用旧 SHA 的归档或 CI。
- 未增依赖或更改 lock／许可资料；维护者四项维护风险、法律分发批准、真实交互验收以及旧失败调查均仍待办理，禁止候选上传／tag／Release。

## 未闭合项续办（2026-11-13）

- [x] 关闭 CLI 未使用的 syntect YAML／plist 源文件加载功能，保留内置语法、主题与 Oniguruma 后端；新回归检查 Rust／C#／YAML 内置语法和完整高亮输入。锁文件只移除 `yaml-rust`、`linked-hash-map`、`plist`、`quick-xml`、`time-macros`，无新增／升级 registry 包，已有 checksum 不变。原五项维护提示中的 `yaml-rust / RUSTSEC-2024-0320` 已移出锁文件，不是 advisory ignore。
- [x] 按固定 gitlink 技术检查 Packages 1,219 文件及 74 项候选语法输入，发现并补入 Rust 目录 MIT 原文、C# 内嵌版权／MIT 声明和 YAML 完整 MIT notice；三个原始文件不改字节，均绑定 URL／SHA 并随严格归档复制。详见 `third_party/syntect-review.json` 及 [资产说明](../third_party/README.md)。此修复不冒充维护者法律签核，也不声称重现上游 dump。
- [x] Rust 1.100.0 双平台工作区六门禁通过（Windows singlejob），Python 各 35 测试通过；新增原文 CRLF／空白／`C%23` 来源 URL 的双格式打包回归。JSONL 40 测试含真实 Client 正常／panic 清理分支：失败时 kill／reap 后保留 checkpoint／temp 取证，正常测试仍清理，不改变生产协议。首次新 Rust 测试缺少模块作用域导入，以及后续测试侧 Clippy／fmt 红灯均保留；修正测试引用、加强高亮结果断言、按 lint／格式要求修改后通过，没有降低门禁。
- [x] 独立干净候选 `864832798d2d34b49028cfdd2e33c6713373ef50` 六门禁、各 35 Python 回归及严格原生离线归档通过；Linux 300／Windows 292 包各 564 份许可资料、零缺项，复制 hash／白名单／解压身份核验通过，篡改 published SPDX 拒绝且不留归档。之后只补验证文档；最终交付 SHA 的本地／认证远端状态另核验，不能复用 `2133edd` 的包身份。
- [x] 本片交付 `eac8a0c` 的双平台本地六门禁、35 Python 回归及严格真实归档均通过，但首次认证 [run 43427380354](https://github.com/baseless1119/Toy/actions/runs/43427380354) **failure**：Linux 和两项 audit success，Windows 新 fixture 的正常清理断言失败（JSONL 39/40，Clippy 未运行）。保留原日志；不能以本地绿覆盖远端红。后续测试侧补初始化／正常 EOF drain 和清理 OS 错误诊断，保留原删除断言，工作区 Rust 1.100.0 六门禁已通过；后续交付 SHA 的远端结果另行认证，不预知填绿。
- [x] 该 run 的 fresh 全锁扫描已确认 491 依赖、零漏洞、4 项 unmaintained、ignore=[]；DB `4ef2df8e806a65e2f1ecc14f56f51249062b23d6`。四项维护者风险接受仍未完成，安全审计通过不等于 workflow 通过。
- [x] 将历史失败取证、四项维护风险的逐项决定、许可签核与双平台真实交互细化为 [执行与签核规程](RELEASE_ACCEPTANCE.md)。所有人工字段均为待填，不生成虚构验收；历史保存失败仍未结案，不触发上传 workflow。

## 本轮阻塞修复（2026-11-13）

- [x] 认证 GitHub 核验取代旧 401／404 未知状态：完整历史查询返回 10 项 Dependabot 全部 fixed、零 open／dismissed；没有忽略告警。旧两次远端 run 的 tests／Security audit 成功、双平台 Clippy 失败，日志证实远端 Rust 1.100.0。安装相同工具链后修复 15 处新增 lint；工作区六门禁均通过，不能先行冒称新远端已绿。
- [x] 确定性复现 Windows `.json.previous` 缺陷：旧保存会删除无关同名兄弟文件，该文件被独占打开则保存报 OS 5。改为标准库原生 `rename` 替换，不重试／绕锁；新增兄弟文件保留、独占兄弟不影响保存、锁定真实目标保留旧 checkpoint／原生错误／清理 temp 的回归。三项均随 Windows workspace 测试通过。该证据不能倒推旧 `89d2e98` 无底层错误的失败。
- [x] 首个干净候选 Windows Runtime prompt 测试 cleanup 报 OS 32，已停止该轮 Windows 打包并保留红灯。fixture 全局改 cwd／HOME 存在并行子进程继承风险，改为 10 秒有界的单测子进程，保留原断言并检查确实执行一项／父环境不变；生产 API 不变。修改后工作区六门禁通过，不宣称已捕获旧失败的具体句柄持有者。
- [x] 补齐 22 个精确版本的离线许可资料（含原 20 个缺项及字体代码／syntect 资产资料），绑定 lock checksum、published VCS、固定上游原文／资产 hash；保留原始版权。字体额外复制 Hack 与 emoji 的完整 notice，Windows PE 改用程序生成 T 图标，不再嵌入来源未清 PNG。Linux 305／Windows 297 包各 569 份许可资料，缺项均为零；34 个 Python 回归覆盖正例、篡改／过期／路径越界／AND 字体条款等拒绝。`--require-license-texts` 未移除，法律及逐文件例外审阅仍独立待维护者确认。

## 干净候选验证

- [x] 安全入口前片 `d02e087` 的独立干净候选及最终提交通过双平台六门禁；不含用户 Codex 文件／未提交修改。此前本地验证对象 `671772a4c87d2abcbf933a824b8dbf83b6cff1ea` 与该片执行源文件一致，见忽略的 `release-preflight-*-{clean-final,head-final}.log`。这不是当前 RC 版本变更后的验证证明。
- [x] 打包前片 `89d2e98` 的 `0.2.0-rc.1` 独立干净候选 `9349ac498dcb1d91b36838b19a073bc2ddcb852b`（仅本地验证，不推送）通过双平台六门禁、各 17 个 Python 回归、真实 release／locked／offline 构建、归档及解压后隔离 HOME 的 CLI `--version`。其执行源文件／manifest／lock／资源／打包脚本与该片交付暂存一致，之后仅补验证文档；Windows GUI 文件版本实际读取为 `0.2.0-rc.1`。真实依赖资料也已验证严格上传门禁按预期拒绝，未留下归档／checksum。证据在忽略的 `release-package-*-clean-final.*`，不代表窗口／真实 TTY 或远端验收。

- [x] fixture 补片独立干净候选 `39ba5b9a3188bfa1dc8d2265bae38b9c6b4d36a0`（不推送）及带用户修改的工作区均通过双平台六门禁，JSONL 39 个（新增固定同时间戳的 32 线程隔离回归）；干净候选另通过各 17 个 Python 回归、真实 release 构建、归档／解压版本与实际许可资料拒绝上传验证。执行源文件与补片暂存一致，之后仅补验证文档；证据 `release-package-*-isolation-{worktree,clean}.*`。这不撤销下述底层保存失败阻塞。

- [x] 本轮独立干净候选 `aafa059dc9ee98d4a95adf3918cdb5f5779cbbbf`（仅本地，不推送）通过 Rust 1.100.0 双平台六门禁、各 34 个 Python 回归，以及真实 `--release --locked --offline --require-license-texts` 构建／归档。Linux 305／Windows 297 包各 569 份资料、零缺项；逐份复制 hash、payload 白名单、补充 manifest 摘要与解压后隔离 HOME 的 CLI 身份已审计；实际资料可严格重建，篡改 published SPDX 则拒绝且无归档。Windows 另以系统 API 提取 PE 图标，验证 32px 蓝白 T／透明角，文件／产品版本为 `0.2.0-rc.1`。执行源文件与本片暂存一致，之后仅更新验证文档；证据 `release-package-*-blockers-clean-v2.*`、`release-blockers-gui-resource-clean-v2.log`。这不是窗口、真实 TTY、干净机器或远端 CI 验收。

- [x] 已交付代码提交 `5bf9b9b` 在独立 checkout 再次通过六门禁、各 34 Python 回归、严格离线 release／归档审计及 Windows PE 图标／版本验证；证据 `release-package-*-blockers-head-final.*`。本地审阅包均未上传；后续文档交付仅更新验证状态，不改变该代码基线。

## 发布前仍待验收

- [ ] 闭合末轮 Windows 保存失败：`89d2e98` 的 JSONL 取消回归收到 session_save_failed 而非 cancelled，workspace tests exit 101（其他末轮门禁通过）。日志未含底层保存信息，不能认定已修复。补充 fixture 独占目录及完整错误诊断只消除一个已确认的测试隔离弱点，不证明本次根因；即使后续修改后门禁绿也保留此阻塞项，不能靠重试或旧候选通过放行。

- [x] 修复代码提交 `5bf9b9ba6844fb34cea52fcce7497a73fa222acb` 的 GitHub [run 43390144780](https://github.com/baseless1119/Toy/actions/runs/43390144780) 通过认证核验，首次执行的 Linux／Windows check、advisories 及额外 Security audit check 全部 success；远端日志两平台均为 Rust 1.100.0，audit 零漏洞、ignore=[]、5 项 unmaintained。不能据此改写旧两次 run 的失败。再次完整查询 Dependabot 仍为 10 fixed、零 open／dismissed，见 [DEPENDENCY_SECURITY.md](DEPENDENCY_SECURITY.md)。
- [ ] 剩余 3 项未维护依赖须保持可见并逐项记录维护者风险决策；`yaml-rust` 已通过功能裁剪移除，`rustls-pemfile` 已通过 native-root WebSocket 栈迁移移除。若新发现可利用漏洞／unsoundness，先修复再发版，不能凭技术建议自动认定风险已获接受。
- [x] 新增手动、固定 SHA、read-only contents 的双平台候选 [构建／归档流程](RELEASING.md)，统一 `0.2.0-rc.1`、CLI build 元数据和 GUI prerelease 字符串，附来源、二进制／归档 SHA256 与许可清单；不自动创建 tag／公开 Release。源码及单测实现不等于远端 workflow 已成功。
- [ ] 核验远端候选 workflow 及下载包；完成系统／许可审阅后，按同一源提交打候选 tag 并发布 prerelease。校验和不是签名或可复现保证。
- [ ] 维护者审阅补充许可与资产义务，尤其 sublimehq/Packages 默认授权中的逐文件例外；本片已发现并补齐 Rust／C#／YAML 原文及 74 项输入技术清单，但维护者分发批准仍未提供。原 19／20 个缺原文现已补齐，真实双平台各 569 份资料、零缺项；来源／字体／图标边界见 [third_party/README.md](../third_party/README.md)。闭包含构建依赖，是链接代码超集，不是法律清关。CI 继续强制 `--require-license-texts`，缺原文不生成归档／不上传；审阅未闭合前不触发候选上传 workflow。
- [ ] 真实 Windows／Linux TTY 冒烟：输入、批准 ID、取消／停止、EOF／退出、恢复与保存失败提示；管道／loopback 测试不能替代终端回显验收。
- [ ] GUI 真实窗口冒烟：下载解压后启动、中文显示、项目／会话恢复、工具执行、停止、权限／收据展示、保存失败与退出；单元测试不等于窗口验收。
- [x] 本版明确定位为可信本机／可信项目工具，CLI／GUI 仍有全权限默认路径，不宣传默认 sandbox 或面向不可信项目安全。CLI 可显式使用 `--permission-mode read-only`／`workspace-write`，但权限策略不是文件系统／网络隔离；GUI 和全权限路径只用于可信项目。若未来扩大用户／项目威胁模型，安全默认值与宿主确认必须先落实，本次没有用文档替代新增安全控制。
- [x] 编写 [RC 变更说明](releases/0.2.0-rc.1.md)：能力范围、Feishu 配置不兼容迁移、单 writer、保存失败恢复、未维护依赖与已知限制；[包内说明](RELEASE_PACKAGE.md) 明示权限和系统要求。Feishu 未经真实租户验收不得升级为正式支持，也不随本次两二进制候选分发。

## 发布顺序

1. 修复上述门禁暴露的实际问题，不继续加 history 等新功能。
2. 冻结选定提交，完成构建／人工验收／维护者远端核验，再发布 `v0.2.0-rc.1`。workspace 与 9 个本地 lock 包版本已统一为 `0.2.0-rc.1`，registry 包未变；不能拿脏工作区打包或以构建成功冒充人工验收。
3. RC 阶段只修阻塞问题；通过验收再发 `v0.2.0`。不承诺未验证的发布日期。

## 不在保证内

同一会话禁止多进程／多宿主共写；树／export／Feishu 映射不是跨文件事务，未提供 fsync／断电恢复或重启 exactly-once。Feishu 没有用户取消入口、退出 drain 或持久回复队列。Windows Job Object 是前台工具生命周期管理，不是 sandbox；legacy background／MCP 不继承全部保证。删除／编辑是上下文变化，不是敏感数据擦除。

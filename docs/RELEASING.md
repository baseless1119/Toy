# 候选包构建与来源

本流程只构建 **unsigned RC candidates**，不创建 tag、GitHub Release 或 registry publish。功能范围及仍待验收项见 [RELEASE_READINESS.md](RELEASE_READINESS.md)，包内说明源文件为 [RELEASE_PACKAGE.md](RELEASE_PACKAGE.md)，变更说明见 [0.2.0-rc.1.md](releases/0.2.0-rc.1.md)。

## 手动 CI

在 GitHub Actions 选择 **RC candidate packages**，选择已审阅 ref 后手动运行。workflow checkout 固定的 `github.sha`，以 Ubuntu 22.04／Windows Server 2022 原生 x86_64 构建。仓库内容权限只有 read，没有自动 tag／Release／部署／外部 entrypoint。目标平台不缓存／共用另一 checkout 的 target，Windows 只用一个 Cargo build job。

每个平台先执行 Python 回归、fmt、workspace tests 和 strict all-targets Clippy，再执行 `--release --locked` 构建。脚本仅选择 `toy-cli` 与 `toy-gui` 两个 package 的 bin，先验证源码无 tracked／untracked 改动，构建后再检查，避免把用户工作区当发行基线。`__pycache__` 与 Cargo 输出遵循既有 ignore，不属于源码。

CI 额外启用 `--require-license-texts`：缺依赖许可原文则在生成归档前失败，上传步骤不会执行。原 19／20 项缺原文现由固定上游 commit／Cargo.lock checksum／SHA256 绑定的补充原文闭合，另补字体代码许可、字体特殊 notice 及 syntect 主题／语法 notice；真实双平台资料现均为零缺项。门禁仍保留，不能删参数、改用 always() 或放宽断言。零缺项不等于许可义务已审阅，尤其 Sublime 逐文件例外，见 [资产说明](../third_party/README.md)；在维护者确认这些公开分发前置项前，不触发上传 workflow。没有把 Actions artifact 当“内部私有渠道”：公开仓库的 artifact 也可能被其他用户下载。

全部门禁成功后 Actions artifact 名包含 target 和源 SHA，保留 14 天，内含平台归档及同名 `.sha256`。artifact 上传仍不等于已审核的正式发行；现有 Rust workflow 的 advisory job、Dependabot、人工验收、许可缺项与字体／图标来源仍是公开发布门禁。GitHub artifact 下载外层 ZIP 不等于里面的应用 ZIP／tar.gz，应先解开外层再按摘要验证应用包。

## 本地构建

需要原生 Rust 工具链、对应系统构建库、Python 3.11+、Git 和锁定 crates 的正常获取能力。脚本只接受目标与 `rustc -vV` host 相同的 Linux GNU x64 或 Windows MSVC x64，不做跨编译。用独立、干净 checkout，不要 stash／清理用户工作区来凑干净状态。

```sh
python -m unittest discover -s scripts/tests -v
python scripts/release.py --target x86_64-unknown-linux-gnu
```

Windows PowerShell：

```powershell
$env:CARGO_BUILD_JOBS = '1'
python -m unittest discover -s scripts/tests -v
python scripts/release.py --target x86_64-pc-windows-msvc
```

可以用 `--cargo`／`--rustc`／`--git` 指定本机可执行文件。`--offline` 仅在锁定依赖均已缓存时使用，不是跳过依赖检查。本地默认允许保留显式许可缺项的审阅候选；它们不得公开上传或分发，面向分发必须加 `--require-license-texts`，CI 已强制该参数。网络仅用于获取锁定构建依赖；回归及本地 `--version` 冒烟不需要 provider 凭据、外网服务、飞书租户或窗口。源码根目录须含完整 Git 元数据，不接受没有来源提交的导出副本。

默认输出到忽略的 `rust/target/release-artifacts/<完整源SHA>/`。`--output` 只能选择 `rust/target/` 的子目录，不允许写回源码／用户配置。相同输出目录已存在归档或 checksum 时拒绝覆盖；需要另一个输出子目录，不能悄悄替换同名候选。每个输出目录只运行一个 packager，不保证并发、fsync 或归档／checksum 跨文件事务。

源码范围由 Git clean 状态和 package allowlist 控制；`CARGO_TARGET_DIR` 请对平台／checkout 隔离，特别不要复用含用户 Codex 修改的 target。缓存不可证明来源；构建输入与 `BUILD.json`、最终二进制哈希才是验收依据。

## 版本与元数据

workspace 和 9 个本地 lock 包统一为 `0.2.0-rc.1`，registry 包及校验和不变；此 packager 拒绝普通稳定版版本号。CLI 构建环境显式设置完整 `GIT_SHA`、`TARGET`、UTC `TOY_BUILD_DATE`；`--version` 必须精确匹配版本、SHA、target 与日期，且在临时 HOME／USERPROFILE、null stdin、10 秒上限下执行。普通开发构建未设置这些字段可显示 unknown，不能再把固定 prompt 日期冒充 build date；prompt 日期策略本片不改。

Windows GUI 的 FileVersion／ProductVersion 字符串保留完整 prerelease 版本；Windows 数值版字段不能表达 rc，不能只看数值四段判断发行身份。包内 `BUILD.json` 绑定 GUI 的文件 SHA256 与源提交，不宣称新增 GUI About 交互。

`THIRD_PARTY_NOTICES.json` 是解析依赖闭包的许可资料，不是法律清关或精确 SBOM／链接图；构建／proc-macro 依赖也会列入。除 crates.io 源目录的许可／notice 文件，也离线加载 `third_party/license-supplements.json`：逐包核验锁文件 checksum、已发布 VCS identity、SPDX／repository、固定来源 URL 及每份原文／已审阅资产 SHA256，变更即拒绝。复杂字体 SPDX 的 AND 条款不可被 MIT 选择丢弃。拒绝目录越界、symlink、过大文本及其他来源依赖；缺少原文显式列于 `missing_license_texts`，不得以 SPDX 表达式或候选归档成功冒充许可义务已满足。补充 manifest 摘要记录在 BUILD.json，资产说明以 `ASSET_NOTICES.md` 入包。`rust/LICENSE` 仅补全 Rust workspace 已有 MIT 声明，不为根目录分析源码或第三方资产重新授权。

## 放行顺序

1. 审阅源提交、artifact 内外哈希与版本；核对依赖 advisory、许可／notice 缺项和资产来源。
2. 下载解压候选包，在真实 Windows／Linux TTY／GUI 和目标安装环境完成冒烟；CLI `--version` 通过不等于 GUI 或真实模型已验收。
3. 维护者确认远端 CI／Dependabot 和 [发布清单](RELEASE_READINESS.md)。当前未提供自动公开发布步骤，检查未完成不得发 tag 来绕过。
4. 通过后才为同一源提交创建 `v0.2.0-rc.1`，发布明确标为 prerelease 的产物与说明；RC 阶段只修阻塞问题，正式 `v0.2.0` 需另行统一版本与验收。

校验和不等于签名，artifact 也不是安装器。没有承诺可复现构建、更旧系统兼容、代码签名、自动升级或安全 sandbox。

# Skills：渐进披露与来源／信任诊断

CLI（单次 prompt、REPL、JSONL）与 GUI 使用共享 `ResourceLoader` 的 metadata-only 索引，不再默认注入项目 skill 全文。这不是 Pi 格式兼容层，也不是完整资源 registry。

## 文件与描述

项目文件位于 `<项目>/.toy/skills/*.md`，仅发现该目录直属、小写 `.md` 文件，文件名（不含扩展名）是逻辑名称。例如 `.toy/skills/review.md`：

```markdown
---
description: Review changes for correctness and missing tests
---
先检查实际 diff，再检查边界条件与回归测试。
```

索引只解释文件开头的 frontmatter，消费精确的 `description:` 单行字段；接受 LF／CRLF、单行裸文本、JSON 双引号字符串、单引号字符串（内部单引号写成 `''`）。这是有意限制的子集，**不是完整 YAML**：不支持 multiline、collections、aliases、tags；裸文本不按 YAML 解释 null／注释等语义。重复 description、未闭合 header／引号、控制字符或超限 metadata 会拒绝该项。

没有 frontmatter 或 description 为空的 legacy 文件仍可出现在索引中，但 description 为 null，并给出 `missing_description`；绝不从正文寻找描述。只解释有界 header，不自动全文加载、解码或注入正文；底层有界缓冲读取可能预读正文的部分字节，这不是零正文 I/O 保证。

## 显式授权

默认不授权项目 skill 索引。由启动进程的可信环境设置 `TOY_TRUSTED_SKILL_ROOTS`：

```bash
cd /absolute/path/to/project
export TOY_TRUSTED_SKILL_ROOTS="$(pwd -P)"
toy prompt '审查当前修改'
```

```powershell
Set-Location D:\work\project
$env:TOY_TRUSTED_SKILL_ROOTS = (Get-Location).Path
toy-gui.exe
```

- 多个根使用平台路径列表：Linux 用 `:`，Windows 用 `;`；带分隔符的路径应使用平台的路径列表编码。嵌入方可用 Rust `std::env::join_paths`。
- 每项必须为存在的绝对目录；相对／空项不会解释为当前目录。无效项产生 `invalid_trust_root`，空项直接忽略；超过 32 项拒绝整个索引。
- 授权 canonical **完全匹配**的注册根；根路径别名可匹配，但父目录授权不会递归授权子项目。
- 项目 settings、skill header 或正文不能自授权。GUI 继承启动进程环境，切换到另一个项目不会继承前项目授权；当前没有每项目 trust 按钮。
- 环境列表只授权，不增加发现根。CLI／GUI 本片只注册当前项目，不自动扫描 HOME、Codex 或其他用户目录。
- 嵌入方可用 `ResourceLoader::with_user_root` 显式注册用户资源根，再通过 `skill_index(&[绝对授权根])` 单独授权。用户与项目根都包含自己的 `.toy/skills` 子目录。

撤销环境授权在下次 prompt／Runtime 构建时生效，不热重载运行中的 batch，也不删除已有 canonical 工具结果。GUI 多 owner batch 复用同一 Runtime 与索引快照。

## 按需读取与 canonical 历史

初始 system prompt 仅提供每行 JSON 编码的 name、description、origin（project／user）、canonical path，以及显式调用 `read_file` 的说明。名称、描述与路径都不是已激活正文。

模型需要使用某项时，必须调用现有 `read_file` 读取路径；完整 assistant/tool 交换、真实工具 ID 和实际返回内容按原 Runtime 规则进入 canonical Session Tree。没有额外的 activation 事件、合成 user 消息或持久激活状态；UI／诊断不能据此重建历史。工具结果过大时仍适用原工具的读取／截断规则，不承诺无限正文。

索引不会新增权限、启用被 `allowedTools` 禁用的工具或绕过批准。若 `read_file` 不可用／拒绝，不应声称 skill 已激活，也不自动换用其他工具绕过限制。

**信任控制只决定索引资格，不是文件 ACL 或 sandbox。** 原有工具策略仍可允许显式读取未索引文件；没有把所有文件访问绑定到该环境列表。已授权文本也可能包含不安全指令，仍须审查来源，不把 metadata 编码视为 prompt-injection 防护。

## 冲突、路径和诊断

- project 优先于 user；同来源按路径排序，按逻辑名称去重。先占名称再验证，优先项未授权／损坏／越界时，不偷偷回退同名低优先项。
- 在枚举名称前检查 canonical skills 目录在注册根内；目录链接越界或目录不可读时拒绝整个索引，以免泄漏外部目录名或回退到别的根。缺少目录本身不算错误。
- 验证 canonical 文件仍位于已授权根的 `.toy/skills` 内且为普通文件；文件链接越界拒绝，非 UTF-8 路径不进入模型索引。悬空的 `.md` 链接仍占名称，不因 `is_file()` 为 false 而回退；悬空 skills 目录拒绝整个索引。
- 文件检查、打开和后续工具读取不是原子操作，仍有 TOCTOU；不承诺阻止并发修改、hard link 或已有工具的其他路径能力。

诊断码：`indexed`、`trust_required`、`invalid_trust_root`、`shadowed`、`outside_root`、`unreadable`、`invalid_metadata`、`missing_description`、`limit_exceeded`。诊断不携带正文／description，路径按 JSON 转义，避免终端控制字符直接输出。

CLI 诊断仅写 stderr；JSONL stdout 仍只包含逐行 JSON，不新增 wire 字段或事件。GUI 顶部可折叠“Skills 来源／信任诊断（非会话历史）”保存**最近收到的一份报告**，最多 512 项，仅在对应项目／会话显示，结束后可继续查看；后台会话新报告可替换旧报告，切换会话不恢复历史报告，不持久化、不作为 canonical 来源。没有真实窗口视觉验收保证。

## 上限与兼容边界

| 项目 | 上限／行为 |
| --- | --- |
| 注册根／授权根 | 各 32；超限拒绝整个索引 |
| 目录扫描 | 所有根合计 256 个目录 entry，包括非 skill；超限拒绝整个索引，避免 filesystem 枚举顺序决定入选项 |
| header | 16,384 字节；有界探测最多读取 16,385 字节；超限拒绝该项 |
| description | 512 个 Unicode 字符；控制字符拒绝 |
| system 索引 | 65,536 UTF-8 字节，含说明；按稳定顺序省略放不下的项 |
| 诊断 | 512 项，溢出标记 `limit_exceeded` |

旧 `render_skills_prompt(...)`／`load_trusted(...)` 仍为显式嵌入 API 保留，不自动套用新的环境授权，也不代表完整宿主信任 UI；CLI／GUI 已不使用全文 renderer。既有 `Skill` 工具独立解析本地 `SKILL.md`，不是这个 `.toy/skills/*.md` 索引的统一 registry。

本片不包含 bundled／MCP skill builder、外部 manifest 执行、动态 reload、`/skills`、统一全部资源发现、Feishu 资源生命周期或安全边界扩张。后续规划见 [OPTIMIZATION_PLAN.md](OPTIMIZATION_PLAN.md)，整体边界见 [ARCHITECTURE.md](ARCHITECTURE.md)。

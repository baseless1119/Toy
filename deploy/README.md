# 飞书机器人桥接：Ubuntu 部署说明

本目录用于在另一台 Ubuntu 机器上部署 `feishu-bridge`（飞书机器人 ↔ Toy agent）。

## 1. 准备飞书应用

在飞书开放平台创建企业自建应用，订阅方式选择**长连接**，订阅事件 `im.message.receive_v1`（接收消息 v2.0），
并开通权限：`im:message`、`im:message.group_at_msg:readonly`、`im:message:send_as_bot`、`im:message:update`。

记下 App ID 与 App Secret，填入 `deploy/feishu.json`。

## 2. 准备模型接口

复制 `deploy/gui.example.json` 为 `deploy/gui.json`，填写 `base_url`、`token`、`model`。
使用自签证书的服务时保持 `"accept_invalid_certs": true`，否则 TLS 握手会失败。

> `deploy/feishu.json` 与 `deploy/gui.json` 含凭据，已被 `.gitignore` 忽略，不要强制提交。

## 3. 重要注意事项

1. **同一应用不要多处同时跑长连接**。飞书会把同一条事件随机投递给其中一个连接；若本地端仍在运行 `feishu-bridge`，请先停掉它，否则 Linux 端可能收不到消息。
2. `allow_open_ids` **必须是非空白名单**（空列表或含空白项会在启动时被拒绝，不再允许所有人调用）；同时必须确认仅信任白名单中的发送者，并显式将 `allow_danger_full_access` 设为 `true`（飞书桥接工具具备本机完整读写与命令执行权限，并非沙箱），否则桥接会拒绝启动。
3. `project_root` 是 agent 执行任务的工作目录，安装脚本会按 `PROJECT_ROOT` 自动替换。

## 4. 前置条件

- Ubuntu 20.04+
- 可访问 GitHub（配好 SSH key，或把 `REPO_URL` 换成 HTTPS 地址）
- 已安装 `git`、`curl`、`build-essential`、`pkg-config`、`libssl-dev`（脚本会自动装）

## 5. 一键部署（推荐）

```bash
git clone https://github.com/baseless1119/Toy.git ~/claw-code
cd ~/claw-code/deploy
cp feishu.example.json feishu.json   # 填写 app_id / app_secret / allow_open_ids 并确认 allow_danger_full_access
cp gui.example.json gui.json         # 填写 base_url / token / model
bash install_ubuntu.sh
```

脚本会：安装 Rust 工具链 → 拉取/更新代码 → `cargo build -p feishu-bridge --release` → 把
`deploy/feishu.json`、`deploy/gui.json` 复制到 `~/.toy/` → 创建 `~/toy-work` → 注册并启动 systemd 服务。

缺少配置文件时，脚本会从对应的 `.example.json` 生成并退出，填写后再执行一次即可。

可用环境变量覆盖默认值：

```bash
REPO_DIR=$HOME/claw-code PROJECT_ROOT=$HOME/toy-work bash install_ubuntu.sh
```

已有代码目录时重复执行脚本即为「更新 + 重建 + 重启」。

## 6. 手动部署

```bash
# 1) 构建
cd ~/claw-code/rust
cargo build -p feishu-bridge --release

# 2) 配置
mkdir -p ~/.toy ~/toy-work
cp ~/claw-code/deploy/feishu.json ~/.toy/feishu.json
cp ~/claw-code/deploy/gui.json   ~/.toy/gui.json
# 如工作目录不是 /home/ubuntu/toy-work，请同步修改两个 json 里的 project_root / last_project

# 3) 前台试跑（Ctrl+C 退出）
~/claw-code/rust/target/release/feishu-bridge
```

看到 `飞书机器人桥接启动`、`正在连接飞书长连接…` 且无报错即为正常。

## 7. systemd 常驻

```bash
sudo tee /etc/systemd/system/feishu-bridge.service >/dev/null <<EOF
[Unit]
Description=Toy Feishu Bridge
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
User=$USER
WorkingDirectory=$HOME/toy-work
ExecStart=$HOME/claw-code/rust/target/release/feishu-bridge
Restart=always
RestartSec=5

[Install]
WantedBy=multi-user.target
EOF

sudo systemctl daemon-reload
sudo systemctl enable --now feishu-bridge
```

## 8. 验证

1. 启动后查看日志：`journalctl -u feishu-bridge -f`（或前台运行时的输出）
2. 在飞书里给机器人发一条消息，日志应出现 `收到消息 chat=... open_id=...`
3. 机器人会先回一条占位消息，随后持续更新进度，最终给出结果
4. 如需增删白名单成员：在飞书开放平台或日志中确认其 `open_id`，更新 `~/.toy/feishu.json` 的 `allow_open_ids` 后重启服务

## 9. 配置字段说明

`~/.toy/feishu.json`

| 字段 | 说明 |
| --- | --- |
| `app_id` / `app_secret` | 飞书应用凭据 |
| `allow_open_ids` | 必填，非空发送者 `open_id` 白名单；为空或含首尾空格时启动报错 |
| `allow_danger_full_access` | 必填，显式设为 `true` 确认授予白名单用户本机完整工具权限（默认 `false` 拒绝启动） |
| `project_root` | agent 执行任务的工作目录 |

`~/.toy/gui.json`（只列桥接用到的字段）

| 字段 | 说明 |
| --- | --- |
| `base_url` | 模型 API 地址 |
| `token` / `token_kind` | API 令牌 |
| `model` | 模型名 |
| `max_tokens` | 单次最大输出 |
| `accept_invalid_certs` | 自签证书必须为 `true` |
| `inject_file` | 注入到系统提示的文件，可留空 |
| `auto_compact_tokens` | 上下文压缩阈值 |
| `tool_tier` | `core` 或 `all` |
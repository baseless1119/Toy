#!/usr/bin/env bash
# Toy 飞书机器人桥接的一键部署脚本（Ubuntu）。
# 用法：
#   bash install_ubuntu.sh
# 可覆盖的环境变量：
#   REPO_URL       仓库地址（默认走 SSH）
#   REPO_DIR       代码目录（默认 $HOME/claw-code）
#   PROJECT_ROOT   机器人工作目录（默认 $HOME/toy-work）
#   SERVICE_NAME   systemd 服务名（默认 feishu-bridge）
set -euo pipefail

REPO_URL="${REPO_URL:-https://github.com/baseless1119/Toy.git}"
REPO_DIR="${REPO_DIR:-$HOME/claw-code}"
PROJECT_ROOT="${PROJECT_ROOT:-$HOME/toy-work}"
SERVICE_NAME="${SERVICE_NAME:-feishu-bridge}"

log() { echo "[deploy] $*"; }

# 1. 系统依赖
if ! command -v git >/dev/null 2>&1 || ! command -v cargo >/dev/null 2>&1; then
  log "安装基础依赖"
  sudo apt-get update
  sudo apt-get install -y git curl build-essential pkg-config libssl-dev
fi

# 2. Rust 工具链
if ! command -v cargo >/dev/null 2>&1; then
  if [ -f "$HOME/.cargo/env" ]; then
    # shellcheck disable=SC1091
    . "$HOME/.cargo/env"
  fi
fi
if ! command -v cargo >/dev/null 2>&1; then
  log "安装 Rust 工具链"
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
  # shellcheck disable=SC1091
  . "$HOME/.cargo/env"
fi

# 3. 拉取或更新代码
if [ -d "$REPO_DIR/.git" ]; then
  log "更新代码：$REPO_DIR"
  git -C "$REPO_DIR" pull --ff-only
else
  log "克隆 $REPO_URL -> $REPO_DIR"
  git clone "$REPO_URL" "$REPO_DIR"
fi

# 4. 编译
log "编译 feishu-bridge（release）"
(cd "$REPO_DIR/rust" && cargo build -p feishu-bridge --release)

# 5. 写入配置
log "写入配置到 $HOME/.toy"
mkdir -p "$HOME/.toy" "$PROJECT_ROOT"
for name in feishu.json gui.json; do
  if [ ! -f "$REPO_DIR/deploy/$name" ]; then
    cp "$REPO_DIR/deploy/${name%.json}.example.json" "$REPO_DIR/deploy/$name"
    log "缺少 deploy/$name，已从示例生成。请填写凭据后重新执行本脚本：$REPO_DIR/deploy/$name"
    exit 1
  fi
done
cp "$REPO_DIR/deploy/feishu.json" "$HOME/.toy/feishu.json"
cp "$REPO_DIR/deploy/gui.json" "$HOME/.toy/gui.json"
# 把默认工作目录替换成实际目录
sed -i "s#/home/ubuntu/toy-work#${PROJECT_ROOT}#g" \
  "$HOME/.toy/feishu.json" "$HOME/.toy/gui.json"

# 6. 注册 systemd 服务
log "安装 systemd 服务 $SERVICE_NAME"
sudo tee "/etc/systemd/system/${SERVICE_NAME}.service" >/dev/null <<EOF
[Unit]
Description=Toy Feishu Bridge
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
User=${USER}
WorkingDirectory=${PROJECT_ROOT}
ExecStart=${REPO_DIR}/rust/target/release/feishu-bridge
Restart=always
RestartSec=5

[Install]
WantedBy=multi-user.target
EOF

sudo systemctl daemon-reload
sudo systemctl enable --now "${SERVICE_NAME}"

log "部署完成"
log "查看日志： journalctl -u ${SERVICE_NAME} -f"

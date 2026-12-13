//! 飞书机器人桥接：长连接接收消息，交给 Toy agent 执行后回发结果。

mod agent;
mod bridge;
mod config;
mod logging;
mod session_map;
mod session_owner;
#[cfg(test)]
mod test_support;
mod text;
mod ws;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use open_lark::prelude::{AppType, LarkClient};

use bridge::{Bridge, Job};
use session_map::SessionStore;
use session_owner::SessionOwner;

#[tokio::main]
async fn main() {
    logging::init_logger();
    logging::info("飞书机器人桥接启动");

    let feishu = config::load_feishu_config();
    if let Err(error) = feishu.validate_startup() {
        logging::error(&error);
        std::process::exit(1);
    }

    let settings = config::load_gui_settings();
    if settings.token.trim().is_empty() {
        logging::error("请先在 ~/.toy/gui.json 中填写 token");
        std::process::exit(1);
    }

    let project_root = resolve_project_root(&feishu.project_root);
    if !project_root.is_dir() {
        logging::error(&format!(
            "工作目录不存在：{}（请检查 ~/.toy/feishu.json 的 project_root）",
            project_root.display()
        ));
        std::process::exit(1);
    }

    let project_root = match project_root.canonicalize() {
        Ok(root) => root,
        Err(error) => {
            logging::error(&format!("解析工作目录失败：{error}"));
            std::process::exit(1);
        }
    };
    let routes = match SessionStore::load(config::sessions_path()) {
        Ok(routes) => routes,
        Err(error) => {
            logging::error(&error);
            std::process::exit(1);
        }
    };
    let sessions = SessionOwner::new(project_root.clone(), routes);
    // Fixed project for this process; don't mutate global cwd in message tasks.
    if let Err(error) = std::env::set_current_dir(&project_root) {
        logging::error(&format!("切换工作目录失败：{error}"));
        std::process::exit(1);
    }
    let client = Arc::new(
        LarkClient::builder(&feishu.app_id, &feishu.app_secret)
            .with_app_type(AppType::SelfBuild)
            .with_enable_token_cache(true)
            .build(),
    );
    let (tx, rx) = std::sync::mpsc::channel::<Job>();
    let app_id = feishu.app_id.clone();
    let app_secret = feishu.app_secret.clone();
    let bridge = Arc::new(Bridge::new(
        client.clone(),
        Arc::new(feishu),
        Arc::new(settings),
        project_root.clone(),
        tx,
        tokio::runtime::Handle::current(),
    ));
    bridge::spawn_worker(rx, bridge.clone(), sessions);

    logging::info(&format!("工作目录：{}", project_root.display()));

    let on_message: Arc<dyn Fn(ws::IncomingMessage) + Send + Sync> = {
        let bridge = bridge.clone();
        Arc::new(move |message| {
            let bridge = bridge.clone();
            tokio::spawn(async move { bridge.handle_message(message).await });
        })
    };

    // 长连接客户端本身不带断线重连，这里外层循环负责指数退避重连并响应 Ctrl+C 优雅退出。
    let max_backoff = Duration::from_secs(30);
    let mut backoff = Duration::from_secs(2);
    loop {
        logging::info("正在连接飞书长连接…");
        let started = std::time::Instant::now();
        tokio::select! {
            result = ws::run(&app_id, &app_secret, on_message.clone()) => {
                if let Err(error) = result {
                    logging::error(&format!("飞书长连接异常：{error}"));
                }
            }
            _ = tokio::signal::ctrl_c() => {
                logging::info("收到退出信号，正在停止飞书桥接…");
                break;
            }
        }
        if started.elapsed() >= Duration::from_secs(60) {
            backoff = Duration::from_secs(2);
        }
        logging::info(&format!("{} 秒后重连…", backoff.as_secs()));
        tokio::select! {
            () = tokio::time::sleep(backoff) => {}
            _ = tokio::signal::ctrl_c() => {
                logging::info("收到退出信号，正在停止飞书桥接…");
                break;
            }
        }
        backoff = (backoff * 2).min(max_backoff);
    }
}

/// `project_root` 为空时退回当前目录。
fn resolve_project_root(configured: &str) -> PathBuf {
    let configured = configured.trim();
    if !configured.is_empty() {
        return PathBuf::from(configured);
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

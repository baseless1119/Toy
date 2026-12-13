//! 简单的带时间戳日志，避免为桥接进程引入日志框架。

use time::OffsetDateTime;

/// 把 open-lark 内部的 `log` 记录接到同一个输出上，便于排查事件是否到达。
struct PlainLogger;

impl log::Log for PlainLogger {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= max_level()
    }

    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            eprintln!("[{}] {} {}", timestamp(), record.level(), record.args());
        }
    }

    fn flush(&self) {}
}

/// 日志级别由环境变量 `TOY_LOG` 控制，默认 info，排查时可设为 debug。
fn max_level() -> log::LevelFilter {
    static LEVEL: std::sync::OnceLock<log::LevelFilter> = std::sync::OnceLock::new();
    *LEVEL.get_or_init(|| {
        match std::env::var("TOY_LOG")
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str()
        {
            "trace" => log::LevelFilter::Trace,
            "debug" => log::LevelFilter::Debug,
            "warn" => log::LevelFilter::Warn,
            "error" => log::LevelFilter::Error,
            _ => log::LevelFilter::Info,
        }
    })
}

/// 安装全局日志器；重复调用无副作用。
pub fn init_logger() {
    static LOGGER: PlainLogger = PlainLogger;
    if log::set_logger(&LOGGER).is_ok() {
        log::set_max_level(max_level());
    }
}

/// 打印一条普通日志。
pub fn info(message: &str) {
    println!("[{}] {message}", timestamp());
}

/// 打印一条错误日志。
pub fn error(message: &str) {
    eprintln!("[{}] {message}", timestamp());
}

fn timestamp() -> String {
    let now = OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc());
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        now.year(),
        u8::from(now.month()),
        now.day(),
        now.hour(),
        now.minute(),
        now.second()
    )
}

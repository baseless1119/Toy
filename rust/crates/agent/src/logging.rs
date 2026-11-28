use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::{error::AgentError, message::ChatMessage};

pub const LOG_FILE_NAME: &str = "requests.jsonl";

/// 每次请求前写入的日志记录（JSON lines）。
/// 字段刻意保留多个布尔值，便于直接按 JSON 字段检索。
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Serialize)]
pub struct RequestLogEntry<'a> {
    pub ts_unix_ms: u64,
    pub model: &'a str,
    pub attempt: u32,
    pub fallback: bool,
    pub guidance_enabled: bool,
    pub guidance_appended: bool,
    pub history_normalized: bool,
    pub system_header_inserted: bool,
    pub original_messages: &'a [ChatMessage],
    pub constructed_messages: &'a [ChatMessage],
}

#[derive(Debug, Clone)]
pub struct RequestLogger {
    dir: PathBuf,
}

impl RequestLogger {
    #[must_use]
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// 默认 `./agent_logs/`，可用 `AGENT_LOG_DIR` 覆盖。
    #[must_use]
    pub fn default_dir() -> PathBuf {
        std::env::var_os("AGENT_LOG_DIR")
            .map_or_else(|| PathBuf::from("./agent_logs"), PathBuf::from)
    }

    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn log(&self, entry: &RequestLogEntry<'_>) -> Result<(), AgentError> {
        fs::create_dir_all(&self.dir)?;
        let path = self.dir.join(LOG_FILE_NAME);
        let mut file = OpenOptions::new().create(true).append(true).open(path)?;
        let line = serde_json::to_string(entry)?;
        writeln!(file, "{line}")?;
        Ok(())
    }
}

#[must_use]
pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
        })
}

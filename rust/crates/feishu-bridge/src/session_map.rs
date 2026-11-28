//! `chat_id` → `session_id` 的映射持久化。
//!
//! 文件内容就是 `{ "oc_xxx": "session-id" }`，路径固定为
//! `~/.toy/feishu_sessions.json`。

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct SessionStore {
    #[serde(skip)]
    path: PathBuf,
    #[serde(flatten)]
    entries: BTreeMap<String, String>,
}

impl SessionStore {
    /// Only a missing file starts an empty store; corruption and I/O fail closed.
    pub fn load(path: Option<PathBuf>) -> Result<Self, String> {
        let path = path.ok_or_else(|| "无法确定飞书会话映射路径".to_string())?;
        let mut store = match fs::read_to_string(&path) {
            Ok(contents) => serde_json::from_str::<Self>(&contents)
                .map_err(|error| format!("会话映射格式错误：{error}"))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(error) => return Err(format!("读取会话映射失败：{error}")),
        };
        store.path = path;
        Ok(store)
    }

    #[must_use]
    pub fn get(&self, chat_id: &str) -> Option<&str> {
        self.entries.get(chat_id).map(String::as_str)
    }

    /// Install a candidate only after its mapping write succeeds. This retains
    /// the legacy JSON mapping format, not a transactional/durable input ledger.
    pub fn bind(&mut self, chat_id: &str, session_id: &str) -> Result<(), String> {
        let mut candidate = Self {
            path: self.path.clone(),
            entries: self.entries.clone(),
        };
        candidate.entries.insert(chat_id.into(), session_id.into());
        if let Some(parent) = self
            .path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
        {
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let contents =
            serde_json::to_string_pretty(&candidate).map_err(|error| error.to_string())?;
        fs::write(&self.path, contents).map_err(|error| error.to_string())?;
        *self = candidate;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::SessionStore;

    fn temp_path(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "toy-feishu-sessions-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir.join("feishu_sessions.json")
    }

    #[test]
    fn writes_and_reads_mapping() {
        let path = temp_path("roundtrip");
        let mut store = SessionStore::load(Some(path.clone())).expect("load");
        store.bind("oc_1", "sess-1").expect("bind first");
        store.bind("oc_2", "sess-2").expect("bind second");

        let loaded = SessionStore::load(Some(path.clone())).expect("reload");
        assert_eq!(loaded.get("oc_1"), Some("sess-1"));
        assert_eq!(loaded.get("oc_2"), Some("sess-2"));
        assert_eq!(loaded.get("oc_missing"), None);

        let contents = std::fs::read_to_string(&path).expect("read");
        assert!(contents.contains("oc_1"));
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn missing_file_yields_empty_store() {
        let path = temp_path("missing").with_file_name("not-exists.json");
        let store = SessionStore::load(Some(path)).expect("missing is allowed");
        assert!(store.get("oc_any").is_none());
    }
}

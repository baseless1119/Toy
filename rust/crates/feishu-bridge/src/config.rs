//! 飞书桥接的本地配置。
//!
//! 飞书侧的配置写在 `~/.toy/feishu.json`，模型与 API 配置复用 GUI 的
//! `~/.toy/gui.json`。这里只反序列化用得到的字段，其余字段忽略。

use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::logging;

pub use api::ApiProtocol;

/// `~/.toy/feishu.json` 的结构。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
#[derive(Default)]
pub struct FeishuConfig {
    /// 飞书应用 App ID。
    pub app_id: String,
    /// 飞书应用 App Secret。
    pub app_secret: String,
    /// Explicit sender allowlist. Empty/blank entries are rejected at startup.
    pub allow_open_ids: Vec<String>,
    /// Acknowledge unrestricted local tools; false/missing refuses startup.
    pub allow_danger_full_access: bool,
    /// agent 的工作目录。
    pub project_root: String,
}

impl FeishuConfig {
    pub fn validate_startup(&self) -> Result<(), String> {
        if self.app_id.trim().is_empty() || self.app_secret.trim().is_empty() {
            return Err("请先在 ~/.toy/feishu.json 中填写 app_id/app_secret".into());
        }
        if self.allow_open_ids.is_empty()
            || self
                .allow_open_ids
                .iter()
                .any(|id| id.trim().is_empty() || id.trim() != id)
        {
            return Err(
                "allow_open_ids 必须是非空白名单，ID 不得为空或含首尾空格；空列表不再允许所有人"
                    .into(),
            );
        }
        if !self.allow_danger_full_access {
            return Err("Feishu 工具具有本机完整读写与命令执行权限；仅信任白名单用户时，显式设置 allow_danger_full_access: true 才能启动（不是 sandbox）".into());
        }
        Ok(())
    }

    pub fn allows_sender(&self, open_id: &str) -> bool {
        self.validate_startup().is_ok()
            && self.allow_open_ids.iter().any(|allowed| allowed == open_id)
    }
}

/// gui.json 中与桥接相关的字段，全部带默认值以兼容缺字段的旧配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GuiSettings {
    pub base_url: String,
    pub token: String,
    pub token_kind: TokenKind,
    pub model: String,
    pub max_tokens: u32,
    pub protocol: ApiProtocol,
    pub user_agent: String,
    pub accept_invalid_certs: bool,
    pub ca_cert_path: String,
    pub inject_file: String,
    pub auto_compact_tokens: u32,
    pub tool_tier: ToolTier,
    pub last_project: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum TokenKind {
    ApiKey,
    #[default]
    Bearer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum ToolTier {
    None,
    #[default]
    Core,
    All,
}

impl Default for GuiSettings {
    fn default() -> Self {
        Self {
            base_url: String::new(),
            token: String::new(),
            token_kind: TokenKind::default(),
            model: "claude-sonnet-4-5-20250929".to_string(),
            max_tokens: 8192,
            protocol: ApiProtocol::default(),
            user_agent: String::new(),
            accept_invalid_certs: false,
            ca_cert_path: String::new(),
            inject_file: "~/.toy/inject.md".to_string(),
            auto_compact_tokens: 80_000,
            tool_tier: ToolTier::default(),
            last_project: String::new(),
        }
    }
}

/// `~/.toy/feishu.json` 的路径。
#[must_use]
pub fn feishu_path() -> Option<PathBuf> {
    runtime::home_dir().map(|home| home.join(".toy").join("feishu.json"))
}

/// `~/.toy/gui.json` 的路径。
#[must_use]
pub fn gui_path() -> Option<PathBuf> {
    runtime::home_dir().map(|home| home.join(".toy").join("gui.json"))
}

/// `~/.toy/feishu_sessions.json` 的路径。
#[must_use]
pub fn sessions_path() -> Option<PathBuf> {
    runtime::home_dir().map(|home| home.join(".toy").join("feishu_sessions.json"))
}

/// 读取 GUI 配置；文件缺失或解析失败时退回默认值。
#[must_use]
pub fn load_gui_settings() -> GuiSettings {
    let Some(path) = gui_path() else {
        return GuiSettings::default();
    };
    let Ok(contents) = fs::read_to_string(&path) else {
        logging::error(&format!("读取 {} 失败，使用默认 API 配置", path.display()));
        return GuiSettings::default();
    };
    serde_json::from_str(&contents).unwrap_or_else(|error| {
        logging::error(&format!("解析 {} 失败：{error}", path.display()));
        GuiSettings::default()
    })
}

/// 读取飞书配置；文件不存在时自动写入一份空模板。
#[must_use]
pub fn load_feishu_config() -> FeishuConfig {
    let Some(path) = feishu_path() else {
        logging::error("无法定位用户主目录，飞书配置不可用");
        return FeishuConfig::default();
    };
    if let Ok(contents) = fs::read_to_string(&path) {
        return serde_json::from_str(&contents).unwrap_or_else(|error| {
            logging::error(&format!("解析 {} 失败：{error}", path.display()));
            FeishuConfig::default()
        });
    }

    let config = FeishuConfig {
        project_root: default_project_root(),
        ..FeishuConfig::default()
    };
    write_feishu_config(&path, &config);
    logging::info(&format!(
        "已生成配置模板 {}，请填写 app_id/app_secret 后重新启动",
        path.display()
    ));
    config
}

/// 把配置写回 `~/.toy/feishu.json`。
pub fn write_feishu_config(path: &std::path::Path, config: &FeishuConfig) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    match serde_json::to_string_pretty(config) {
        Ok(contents) => {
            if let Err(error) = fs::write(path, contents) {
                logging::error(&format!("写入 {} 失败：{error}", path.display()));
            }
        }
        Err(error) => logging::error(&format!("序列化飞书配置失败：{error}")),
    }
}

/// 模板里的默认工作目录：优先使用 GUI 最近打开的项目，否则用当前目录。
fn default_project_root() -> String {
    let last_project = load_gui_settings().last_project.trim().to_string();
    if !last_project.is_empty() {
        return last_project;
    }
    std::env::current_dir().map_or_else(|_| String::new(), |path| path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::{FeishuConfig, GuiSettings};

    #[test]
    fn feishu_config_ignores_extra_fields() {
        let config: FeishuConfig = serde_json::from_str(
            r#"{"app_id":"cli_x","app_secret":"secret","allow_open_ids":["ou_1"],"project_root":"C:/work","extra":1}"#,
        )
        .expect("parse");
        assert_eq!(config.app_id, "cli_x");
        assert_eq!(config.allow_open_ids, vec!["ou_1".to_string()]);
        assert_eq!(config.project_root, "C:/work");
    }

    #[test]
    fn legacy_config_requires_explicit_full_access_acknowledgement() {
        let config: FeishuConfig = serde_json::from_str(
            r#"{"app_id":"fixture","app_secret":"fixture","allow_open_ids":["ou_trusted"]}"#,
        )
        .expect("legacy config");
        assert!(!config.allow_danger_full_access);
        assert!(config
            .validate_startup()
            .unwrap_err()
            .contains("allow_danger_full_access"));
        assert!(!config.allows_sender("ou_trusted"));
    }

    fn authorized() -> FeishuConfig {
        FeishuConfig {
            app_id: "fixture".into(),
            app_secret: "fixture".into(),
            allow_open_ids: vec!["ou_trusted".into()],
            allow_danger_full_access: true,
            ..FeishuConfig::default()
        }
    }

    #[test]
    fn empty_blank_or_padded_allowlists_fail_closed_even_with_acknowledgement() {
        for ids in [
            vec![],
            vec![""],
            vec![" "],
            vec![" ou_trusted"],
            vec!["ou_trusted "],
            vec!["ou_trusted", ""],
        ] {
            let config = FeishuConfig {
                allow_open_ids: ids.into_iter().map(str::to_owned).collect(),
                ..authorized()
            };
            assert!(config
                .validate_startup()
                .unwrap_err()
                .contains("allow_open_ids"));
            assert!(!config.allows_sender("ou_trusted"));
            assert!(!config.allows_sender(""));
        }
    }

    #[test]
    fn explicit_valid_configuration_allows_only_exact_listed_senders() {
        let config = authorized();
        assert!(config.validate_startup().is_ok());
        assert!(config.allows_sender("ou_trusted"));
        for sender in ["", "other", "ou_trusted ", "OU_TRUSTED"] {
            assert!(!config.allows_sender(sender));
        }
    }

    #[test]
    fn invalid_credentials_and_non_boolean_acknowledgement_are_not_authorization() {
        let mut config = authorized();
        config.app_secret = " ".into();
        assert!(config
            .validate_startup()
            .unwrap_err()
            .contains("app_id/app_secret"));
        assert!(!config.allows_sender("ou_trusted"));
        assert!(
            serde_json::from_str::<FeishuConfig>(r#"{"allow_danger_full_access":"true"}"#).is_err()
        );
    }

    #[test]
    fn gui_settings_tolerate_missing_fields() {
        let settings: GuiSettings =
            serde_json::from_str(r#"{"token":"t","token_kind":"api_key"}"#).expect("parse");
        assert_eq!(settings.token, "t");
        assert_eq!(settings.max_tokens, 8192);
        assert_eq!(settings.inject_file, "~/.toy/inject.md");
        assert_eq!(settings.auto_compact_tokens, 80_000);
    }
}

use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub use api::ApiProtocol;

const DEFAULT_MODEL: &str = "claude-sonnet-4-5-20250929";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenKind {
    ApiKey,
    Bearer,
}

impl TokenKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::ApiKey => "x-api-key",
            Self::Bearer => "Bearer",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ToolTier {
    None,
    #[default]
    Core,
    All,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
}

impl ThemeMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Dark => "深色",
            Self::Light => "浅色",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum EndpointKind {
    /// 通用 Anthropic／OpenAI 兼容接口。
    #[default]
    Generic,
    /// Trae 反代（本机或云端部署）：请求体会附带稳定的用户与会话标识。
    TraeProxy,
}

impl EndpointKind {
    pub fn is_trae_proxy(self) -> bool {
        self == Self::TraeProxy
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SessionSelection {
    pub preset: Option<(bool, String, String, String)>,
    pub redteam: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelParameters {
    pub display_name: String,
    pub context: u32,
    pub reported_context: u32,
    pub output: u32,
}

pub fn model_key(endpoint: &str, url: &str, model: &str) -> String {
    serde_json::json!([endpoint, url.trim().trim_end_matches('/'), model.trim()]).to_string()
}

/// 用户自定义的服务预设，可以保存多套不同的接口配置。
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomPreset {
    pub additional_models: String,
    pub name: String,
    pub base_url: String,
    pub model: String,
    pub token: String,
    pub token_kind: TokenKind,
    pub accept_invalid_certs: bool,
    pub ca_cert_path: String,
    pub no_proxy: bool,
    pub protocol: ApiProtocol,
    pub user_agent: String,
    /// 接口类型；Trae 反代会额外附加会话标识。
    pub endpoint_kind: EndpointKind,
    /// 反代用于区分客户端的稳定标识，留空时使用系统用户名。
    pub client_id: String,
}

impl std::fmt::Debug for CustomPreset {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CustomPreset")
            .field("name", &self.name)
            .field("base_url", &self.base_url)
            .field("model", &self.model)
            .field(
                "token",
                if self.token.is_empty() {
                    &""
                } else {
                    &"[REDACTED]"
                },
            )
            .field("token_kind", &self.token_kind)
            .field("protocol", &self.protocol)
            .field("endpoint_kind", &self.endpoint_kind)
            .field("accept_invalid_certs", &self.accept_invalid_certs)
            .field("ca_cert_path", &self.ca_cert_path)
            .field("no_proxy", &self.no_proxy)
            .finish_non_exhaustive()
    }
}

impl Default for CustomPreset {
    fn default() -> Self {
        Self {
            name: "自定义".to_string(),
            additional_models: String::new(),
            base_url: String::new(),
            model: String::new(),
            token: String::new(),
            token_kind: TokenKind::Bearer,
            accept_invalid_certs: false,
            ca_cert_path: String::new(),
            no_proxy: false,
            protocol: ApiProtocol::default(),
            user_agent: String::new(),
            endpoint_kind: EndpointKind::default(),
            client_id: String::new(),
        }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[allow(clippy::struct_excessive_bools)] // Independent persisted switches, not mutually exclusive states.
pub struct Settings {
    pub model_parameters: std::collections::BTreeMap<String, ModelParameters>,
    pub active_endpoint: String,
    pub builtin_models: std::collections::BTreeMap<String, String>,
    pub session_selections: std::collections::BTreeMap<String, SessionSelection>,
    pub base_url: String,
    pub token: String,
    pub token_kind: TokenKind,
    pub model: String,
    /// Legacy persisted output cap; GUI turns use the model's automatic budget.
    pub max_tokens: u32,
    /// 接口协议：Anthropic Messages 或 `OpenAI` Chat Completions。
    pub protocol: ApiProtocol,
    /// 自定义 User-Agent，部分中转站会按 UA 白名单放行。
    pub user_agent: String,
    /// 服务端使用自签名证书时，跳过 TLS 证书校验。
    pub accept_invalid_certs: bool,
    /// Explicit local PEM path; empty preserves `TOY_CA_CERT` compatibility.
    pub ca_cert_path: String,
    /// Disable proxies for this model API client only.
    pub no_proxy: bool,
    /// 接口类型；Trae 反代会额外附加会话标识。
    pub endpoint_kind: EndpointKind,
    /// 反代用于区分客户端的稳定标识，留空时使用系统用户名。
    pub client_id: String,
    pub custom_presets: Vec<CustomPreset>,
    /// 已删除的内置预设名称，保存到 gui.json 后不再显示。
    pub hidden_presets: Vec<String>,
    /// Legacy persisted value; GUI turns replace it with automatic discovery.
    #[serde(default = "default_context_window")]
    pub context_window: u32,
    /// Legacy persisted threshold; GUI turns derive this from the model budget.
    #[serde(default = "default_auto_compact_tokens")]
    pub auto_compact_tokens: u32,
    #[serde(default = "default_inject_file")]
    pub inject_file: String,
    /// 每轮快照选择红队指挥稿，旧配置默认关闭。
    pub redteam_enabled: bool,
    pub verify_command: String,
    pub show_thinking: bool,
    pub tool_tier: ToolTier,
    /// 工具权限模式；默认完全放行，切换后会写入 gui.json。
    #[serde(default = "default_permission_mode")]
    pub permission_mode: runtime::PermissionMode,
    pub theme: ThemeMode,
    /// 为 true 时使用 Ctrl+Enter / Cmd+Enter 发送，Enter 换行；默认 false（Enter 发送）。
    pub send_with_ctrl_enter: bool,
    pub recent_projects: Vec<String>,
    /// Persist project-tree folding independently of the selected project.
    pub collapsed_projects: Vec<String>,
    pub last_project: String,
}

fn default_context_window() -> u32 {
    200_000
}

fn default_auto_compact_tokens() -> u32 {
    80_000
}

fn default_permission_mode() -> runtime::PermissionMode {
    runtime::PermissionMode::DangerFullAccess
}

pub(crate) fn default_inject_file() -> String {
    "~/.toy/inject.md".to_string()
}

impl Default for TokenKind {
    fn default() -> Self {
        match std::env::var("ANTHROPIC_AUTH_TOKEN") {
            Ok(value) if !value.is_empty() => Self::Bearer,
            _ => Self::ApiKey,
        }
    }
}

impl std::fmt::Debug for Settings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Settings")
            .field("active_endpoint", &self.active_endpoint)
            .field("base_url", &self.base_url)
            .field("model", &self.model)
            .field(
                "token",
                if self.token.is_empty() {
                    &""
                } else {
                    &"[REDACTED]"
                },
            )
            .field("token_kind", &self.token_kind)
            .field("protocol", &self.protocol)
            .field("endpoint_kind", &self.endpoint_kind)
            .field("permission_mode", &self.permission_mode)
            .field("custom_presets", &self.custom_presets)
            .finish_non_exhaustive()
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self::from_env()
    }
}

impl Settings {
    pub fn parameters(&self) -> ModelParameters {
        self.model_parameters
            .get(&model_key(
                &self.active_endpoint,
                &self.base_url,
                &self.model,
            ))
            .cloned()
            .unwrap_or_default()
    }
    /// Load persisted GUI settings while distinguishing missing files from I/O
    /// or JSON corruption errors. Corrupted files are backed up beside the
    /// config file and fall back to `PermissionMode::Prompt` instead of wide
    /// permissions so user presets and tokens are never silently wiped.
    pub fn load_with_report() -> (Self, Option<String>) {
        let Some(path) = config_path() else {
            return (Self::from_env(), None);
        };
        Self::load_from_path(&path)
    }

    fn safe_fallback() -> Self {
        let mut settings = Self::from_env();
        settings.permission_mode = runtime::PermissionMode::Prompt;
        settings
    }

    fn load_from_path(path: &std::path::Path) -> (Self, Option<String>) {
        let contents = match fs::read_to_string(path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return (Self::from_env(), None);
            }
            Err(error) => {
                return (
                    Self::safe_fallback(),
                    Some(format!(
                        "读取配置文件 {} 失败：{error}；已暂用默认配置（每次确认权限），请检查文件权限或占用状态。",
                        path.display()
                    )),
                );
            }
        };
        match serde_json::from_str::<Self>(&contents) {
            Ok(mut settings) => {
                // 注入文件固定使用默认位置，忽略旧配置里可能存在的自定义路径。
                settings.inject_file = default_inject_file();
                (settings, None)
            }
            Err(error) => {
                let backup_note = backup_corrupt_settings(path).map_or_else(
                    |backup_error| format!("（备份原文件失败：{backup_error}）"),
                    |backup_path| format!("，原文件已备份至 {}", backup_path.display()),
                );
                (
                    Self::safe_fallback(),
                    Some(format!(
                        "配置文件 {} 已损坏（{error}）{backup_note}；已暂用安全默认配置（每次确认权限）。",
                        path.display()
                    )),
                )
            }
        }
    }

    fn from_env() -> Self {
        let token = std::env::var("ANTHROPIC_AUTH_TOKEN")
            .or_else(|_| std::env::var("ANTHROPIC_API_KEY"))
            .unwrap_or_default();
        Self {
            base_url: std::env::var("ANTHROPIC_BASE_URL").unwrap_or_default(),
            token,
            token_kind: TokenKind::default(),
            model: std::env::var("ANTHROPIC_MODEL")
                .ok()
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| DEFAULT_MODEL.to_string()),
            max_tokens: 8192,
            protocol: ApiProtocol::default(),
            user_agent: String::new(),
            accept_invalid_certs: false,
            ca_cert_path: String::new(),
            no_proxy: false,
            endpoint_kind: EndpointKind::default(),
            client_id: String::new(),
            custom_presets: Vec::new(),
            hidden_presets: Vec::new(),
            context_window: 200_000,
            auto_compact_tokens: 80_000,
            inject_file: default_inject_file(),
            session_selections: std::collections::BTreeMap::default(),
            active_endpoint: String::new(),
            builtin_models: std::collections::BTreeMap::default(),
            model_parameters: std::collections::BTreeMap::default(),
            redteam_enabled: false,
            verify_command: String::new(),
            show_thinking: false,
            tool_tier: ToolTier::default(),
            permission_mode: runtime::PermissionMode::DangerFullAccess,
            theme: ThemeMode::default(),
            send_with_ctrl_enter: false,
            recent_projects: Vec::new(),
            collapsed_projects: Vec::new(),
            last_project: String::new(),
        }
    }

    pub fn save(&self) -> Result<(), String> {
        let path = config_path().ok_or_else(|| "无法定位用户主目录".to_string())?;
        self.save_to_path(&path)
    }

    fn save_to_path(&self, path: &std::path::Path) -> Result<(), String> {
        use std::io::Write;
        static SAVE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let parent = path
            .parent()
            .ok_or_else(|| "无法定位配置目录".to_string())?;
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        let contents = serde_json::to_string_pretty(self).map_err(|error| error.to_string())?;
        let seq = SAVE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let temp_path = parent.join(format!(".gui.{}.{seq}.json.tmp", std::process::id()));
        let write_result = (|| -> std::io::Result<()> {
            let mut options = fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&temp_path)?;
            file.write_all(contents.as_bytes())?;
            file.sync_all()?;
            Ok(())
        })();
        if let Err(error) = write_result {
            let _ = fs::remove_file(&temp_path);
            return Err(error.to_string());
        }
        if let Err(error) = fs::rename(&temp_path, path) {
            let _ = fs::remove_file(&temp_path);
            return Err(error.to_string());
        }
        Ok(())
    }

    /// Apply an endpoint preset without forwarding another endpoint's credential.
    pub(crate) fn apply_builtin_preset(&mut self, preset: &Preset) {
        self.active_endpoint = preset.name.to_string();
        if !preset.base_url.is_empty() {
            if self.base_url.trim().trim_end_matches('/')
                != preset.base_url.trim().trim_end_matches('/')
            {
                self.token.clear();
            }
            self.base_url = preset.base_url.to_string();
        }
        if !preset.model.is_empty() {
            self.model = preset.model.to_string();
        }
        self.token_kind = preset.token_kind;
        self.accept_invalid_certs = preset.accept_invalid_certs;
        self.ca_cert_path.clear();
        self.no_proxy = false;
        self.protocol = preset.protocol;
        self.user_agent = preset.user_agent.to_string();
        self.endpoint_kind = preset.endpoint_kind;
        self.client_id.clear();
    }

    /// Credentials and transport settings belong to the selected service.
    pub(crate) fn apply_custom_preset(&mut self, preset: &CustomPreset) {
        self.active_endpoint.clone_from(&preset.name);
        self.base_url.clone_from(&preset.base_url);
        self.model.clone_from(&preset.model);
        self.token.clone_from(&preset.token);
        self.token_kind = preset.token_kind;
        self.accept_invalid_certs = preset.accept_invalid_certs;
        self.ca_cert_path.clone_from(&preset.ca_cert_path);
        self.no_proxy = preset.no_proxy;
        self.protocol = preset.protocol;
        self.user_agent.clone_from(&preset.user_agent);
        self.endpoint_kind = preset.endpoint_kind;
        self.client_id.clone_from(&preset.client_id);
    }

    pub fn remember_project(&mut self, path: &str) {
        self.recent_projects.retain(|entry| entry != path);
        self.recent_projects.insert(0, path.to_string());
        self.last_project = path.to_string();
    }

    /// 内置预设是否已被用户删除。
    pub fn preset_removed(&self, name: &str) -> bool {
        self.hidden_presets.iter().any(|hidden| hidden == name)
    }
}

pub fn config_path() -> Option<PathBuf> {
    runtime::home_dir().map(|home| home.join(".toy").join("gui.json"))
}

fn backup_corrupt_settings(path: &std::path::Path) -> std::io::Result<PathBuf> {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs());
    let file_name = path
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .unwrap_or("gui.json");
    let backup = path.with_file_name(format!("{file_name}.corrupt.{secs}.bak"));
    fs::copy(path, &backup)?;
    Ok(backup)
}

pub struct Preset {
    pub name: &'static str,
    pub base_url: &'static str,
    pub model: &'static str,
    pub token_kind: TokenKind,
    pub accept_invalid_certs: bool,
    pub protocol: ApiProtocol,
    pub user_agent: &'static str,
    pub endpoint_kind: EndpointKind,
}

pub const PRESETS: &[Preset] = &[
    Preset {
        name: "智谱 GLM",
        base_url: "https://open.bigmodel.cn/api/anthropic",
        model: "glm-4.6",
        token_kind: TokenKind::Bearer,
        accept_invalid_certs: false,
        protocol: ApiProtocol::Anthropic,
        user_agent: "",
        endpoint_kind: EndpointKind::Generic,
    },
    Preset {
        name: "Anthropic",
        base_url: "https://api.anthropic.com",
        model: "claude-sonnet-4-5-20250929",
        token_kind: TokenKind::ApiKey,
        accept_invalid_certs: false,
        protocol: ApiProtocol::Anthropic,
        user_agent: "",
        endpoint_kind: EndpointKind::Generic,
    },
    Preset {
        name: "Hiyo 免费",
        base_url: "https://free.hiyo.top/v1",
        model: "glm-5.3-flash",
        token_kind: TokenKind::Bearer,
        accept_invalid_certs: false,
        protocol: ApiProtocol::OpenAi,
        user_agent: "OpenCode/1.0.0",
        endpoint_kind: EndpointKind::Generic,
    },
];

#[cfg(test)]
mod tests {
    #[test]
    fn switching_builtin_services_clears_the_previous_credential() {
        let mut settings = super::Settings {
            base_url: "https://another-service.example".into(),
            token: "previous-service-secret".into(),
            accept_invalid_certs: true,
            ca_cert_path: "previous-ca.pem".into(),
            no_proxy: true,
            ..super::Settings::default()
        };
        settings.apply_builtin_preset(&super::PRESETS[0]);
        assert_eq!(settings.token, "");
        assert_eq!(settings.base_url, super::PRESETS[0].base_url);
        assert!(!settings.accept_invalid_certs);
        assert_eq!(settings.ca_cert_path, "");
        assert!(!settings.no_proxy);

        settings.token = "matching-service-secret".into();
        settings.base_url.push('/');
        settings.apply_builtin_preset(&super::PRESETS[0]);
        assert_eq!(settings.token, "matching-service-secret");
    }

    #[test]
    fn custom_service_switch_copies_credentials_and_all_transport_settings() {
        let preset = super::CustomPreset {
            base_url: "https://new-service.example".into(),
            model: "new-model".into(),
            token: String::new(),
            token_kind: super::TokenKind::ApiKey,
            accept_invalid_certs: false,
            ca_cert_path: "D:/证书/root.pem".into(),
            no_proxy: true,
            protocol: super::ApiProtocol::OpenAi,
            user_agent: "test-agent".into(),
            endpoint_kind: super::EndpointKind::TraeProxy,
            client_id: "client-1".into(),
            ..super::CustomPreset::default()
        };
        let mut settings = super::Settings {
            token: "previous-service-secret".into(),
            accept_invalid_certs: true,
            ..super::Settings::default()
        };
        settings.apply_custom_preset(&preset);
        assert!(
            settings.token.is_empty(),
            "never reuse a different service's token"
        );
        assert_eq!(settings.base_url, preset.base_url);
        assert_eq!(settings.model, preset.model);
        assert_eq!(settings.token_kind, preset.token_kind);
        assert_eq!(settings.accept_invalid_certs, preset.accept_invalid_certs);
        assert_eq!(settings.ca_cert_path, preset.ca_cert_path);
        assert_eq!(settings.no_proxy, preset.no_proxy);
        assert_eq!(settings.protocol, preset.protocol);
        assert_eq!(settings.user_agent, preset.user_agent);
        assert_eq!(settings.endpoint_kind, preset.endpoint_kind);
        assert_eq!(settings.client_id, preset.client_id);

        settings.apply_custom_preset(&super::CustomPreset::default());
        assert_eq!(settings.ca_cert_path, "");
        assert!(!settings.no_proxy);
        assert!(!settings.accept_invalid_certs);
    }
    use super::{ApiProtocol, Settings};

    #[test]
    fn project_list_keeps_all_projects_and_persists_folding() {
        let mut settings: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(settings.collapsed_projects, Vec::<String>::new());
        for index in 0..12 {
            settings.remember_project(&format!("/projects/{index}"));
        }
        settings.remember_project("/projects/3");
        assert_eq!(settings.recent_projects.len(), 12);
        assert_eq!(settings.recent_projects[0], "/projects/3");
        settings.collapsed_projects.push("/projects/3".into());
        let restored: Settings =
            serde_json::from_slice(&serde_json::to_vec(&settings).unwrap()).unwrap();
        assert_eq!(restored.recent_projects, settings.recent_projects);
        assert_eq!(restored.collapsed_projects, settings.collapsed_projects);
    }

    #[test]
    fn redteam_mode_defaults_off_and_round_trips() {
        let mut settings: Settings = serde_json::from_str("{}").unwrap();
        assert!(!settings.redteam_enabled);
        for enabled in [true, false] {
            settings.redteam_enabled = enabled;
            let restored: Settings =
                serde_json::from_slice(&serde_json::to_vec(&settings).unwrap()).unwrap();
            assert_eq!(restored.redteam_enabled, enabled);
        }
    }

    #[test]
    fn old_network_settings_default_to_original_transport_behavior() {
        let settings: Settings =
            serde_json::from_str(r#"{"token":"fixture","custom_presets":[{}]}"#).unwrap();
        assert_eq!(settings.ca_cert_path, "");
        assert!(!settings.no_proxy);
        assert_eq!(settings.custom_presets[0].ca_cert_path, "");
        assert!(!settings.custom_presets[0].no_proxy);
    }

    #[test]
    fn hidden_presets_default_empty_and_round_trip() {
        let settings: Settings = serde_json::from_str(r#"{"token":"fixture"}"#).unwrap();
        assert_eq!(settings.hidden_presets, Vec::<String>::new());
        let settings: Settings =
            serde_json::from_str(r#"{"hidden_presets":["智谱 GLM","Hiyo 免费"]}"#).unwrap();
        let restored: Settings =
            serde_json::from_slice(&serde_json::to_vec(&settings).unwrap()).unwrap();
        assert_eq!(restored.hidden_presets, settings.hidden_presets);
        assert!(restored.preset_removed("智谱 GLM"));
        assert!(!restored.preset_removed("Anthropic"));
    }

    #[test]
    fn network_settings_round_trip_with_unicode_paths_and_service_presets() {
        let settings: Settings = serde_json::from_str(r#"{"token":"fixture","ca_cert_path":"D:/证书/root.pem","no_proxy":true,"custom_presets":[{"name":"LAN","ca_cert_path":"D:/证书/root.pem","no_proxy":true},{}]}"#).unwrap();
        let restored: Settings =
            serde_json::from_slice(&serde_json::to_vec(&settings).unwrap()).unwrap();
        assert_eq!(restored.ca_cert_path, settings.ca_cert_path);
        assert!(restored.no_proxy);
        assert_eq!(
            restored.custom_presets[0].ca_cert_path,
            settings.ca_cert_path
        );
        assert!(restored.custom_presets[0].no_proxy);
        assert_eq!(restored.custom_presets[1].ca_cert_path, "");
        assert!(!restored.custom_presets[1].no_proxy);
    }

    #[test]
    fn parses_openai_preset_and_defaults_missing_protocol() {
        let settings: Settings = serde_json::from_str(
            r#"{"custom_presets":[{"protocol":"open_ai","user_agent":"OpenCode/1.0.0"},{}]}"#,
        )
        .expect("settings should parse");
        assert_eq!(settings.custom_presets[0].protocol, ApiProtocol::OpenAi);
        assert_eq!(settings.custom_presets[0].user_agent, "OpenCode/1.0.0");
        assert_eq!(settings.custom_presets[1].protocol, ApiProtocol::Anthropic);
    }

    #[test]
    fn corrupt_settings_file_is_backed_up_and_falls_back_to_prompt_mode() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gui.json");
        std::fs::write(&path, "{not valid json").unwrap();
        let (loaded, warning) = Settings::load_from_path(&path);
        assert_eq!(loaded.permission_mode, runtime::PermissionMode::Prompt);
        let warning = warning.expect("corrupt config should report warning");
        assert!(warning.contains("已损坏"), "unexpected warning: {warning}");
        let backups = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("gui.json.corrupt.")
            })
            .collect::<Vec<_>>();
        assert_eq!(backups.len(), 1);
        assert_eq!(
            std::fs::read_to_string(backups[0].path()).unwrap(),
            "{not valid json"
        );
    }

    #[test]
    fn debug_output_redacts_tokens_and_save_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gui.json");
        let mut settings = Settings {
            token: "super-secret-token".into(),
            ..Settings::default()
        };
        settings.custom_presets.push(super::CustomPreset {
            name: "Private".into(),
            token: "preset-secret-token".into(),
            ..super::CustomPreset::default()
        });
        let debug = format!("{settings:?}");
        assert!(!debug.contains("super-secret-token"));
        assert!(!debug.contains("preset-secret-token"));
        assert!(debug.contains("[REDACTED]"));

        settings.save_to_path(&path).unwrap();
        let (reloaded, warning) = Settings::load_from_path(&path);
        assert!(warning.is_none());
        assert_eq!(reloaded.token, "super-secret-token");
        assert_eq!(reloaded.custom_presets[0].token, "preset-secret-token");
    }
}

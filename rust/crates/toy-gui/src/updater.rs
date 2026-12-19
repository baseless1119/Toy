//! Check GitHub for a newer Toy release and perform a SHA256-verified,
//! in-place single-binary self-update through China-friendly mirrors.

use std::cmp::Ordering;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use sha2::{Digest, Sha256};

const REPO: &str = "baseless1119/Toy";
const USER_AGENT: &str = "Toy-updater";

/// Public GitHub reverse proxies tried before falling back to GitHub directly.
const MIRRORS: &[&str] = &[
    "https://ghfast.top",
    "https://gh-proxy.com",
    "https://github.moeyy.xyz",
    "https://ghproxy.net",
    "https://gh.llkk.cc",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateAsset {
    pub name: String,
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateInfo {
    pub current: String,
    pub latest: String,
    pub tag: String,
    pub release_url: String,
    pub notes: String,
    pub available: bool,
    pub asset: Option<UpdateAsset>,
}

#[derive(Clone, Debug, Default)]
pub struct UpdateProgress {
    pub busy: bool,
    pub message: String,
    pub downloaded: u64,
    pub total: u64,
}

#[derive(Clone, Debug, Default)]
pub struct UpdateSnapshot {
    pub checking: bool,
    pub progress: UpdateProgress,
    pub info: Option<UpdateInfo>,
    pub error: Option<String>,
    pub updated_binary: Option<PathBuf>,
}

#[derive(Clone, Debug, Default)]
pub struct UpdaterNetConfig {
    pub no_proxy: bool,
    pub ca_cert_path: String,
}

impl UpdaterNetConfig {
    pub fn from_settings(settings: &crate::settings::Settings) -> Self {
        Self {
            no_proxy: settings.no_proxy,
            ca_cert_path: settings.ca_cert_path.clone(),
        }
    }
}

struct UpdaterState {
    snapshot: Mutex<UpdateSnapshot>,
    cancel: Arc<AtomicBool>,
}

impl UpdaterState {
    fn new() -> Self {
        Self {
            snapshot: Mutex::new(UpdateSnapshot::default()),
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }
}

fn state() -> &'static UpdaterState {
    static STATE: OnceLock<UpdaterState> = OnceLock::new();
    STATE.get_or_init(UpdaterState::new)
}

pub fn snapshot() -> UpdateSnapshot {
    state()
        .snapshot
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

pub fn cancel_download() {
    state().cancel.store(true, AtomicOrdering::Relaxed);
}

/// Remove any leftover `*.old` binary renamed aside during a previous Windows
/// in-place update. Failures are ignored because the file may not exist.
pub fn cleanup_old_binary() {
    let Ok(current) = std::env::current_exe() else {
        return;
    };
    let backup = backup_path(&current);
    if backup.is_file() {
        let _ = fs::remove_file(backup);
    }
}

/// Trigger a single silent background update check shortly after startup.
/// Network errors are ignored so offline sessions are never interrupted.
pub fn start_silent_check_if_needed(ctx: eframe::egui::Context, net: UpdaterNetConfig) {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if cfg!(test) {
        return;
    }
    if STARTED.swap(true, AtomicOrdering::AcqRel) {
        return;
    }
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(3));
        if let Ok(info) = check_latest(&net) {
            if info.available {
                let mut guard = state()
                    .snapshot
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if guard.info.is_none() && !guard.checking && !guard.progress.busy {
                    guard.info = Some(info);
                }
                drop(guard);
                ctx.request_repaint();
            }
        }
    });
}

/// Start an asynchronous GitHub release check in a background thread.
pub fn start_check(ctx: eframe::egui::Context, net: UpdaterNetConfig) {
    {
        let mut guard = state()
            .snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.checking || guard.progress.busy {
            return;
        }
        guard.checking = true;
        guard.error = None;
    }
    std::thread::spawn(move || {
        let result = check_latest(&net);
        {
            let mut guard = state()
                .snapshot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.checking = false;
            match result {
                Ok(info) => {
                    guard.info = Some(info);
                    guard.error = None;
                }
                Err(error) => {
                    guard.error = Some(error);
                }
            }
        }
        ctx.request_repaint();
    });
}

/// Start downloading the verified standalone binary and swapping it in place.
pub fn start_apply(ctx: eframe::egui::Context, net: UpdaterNetConfig) {
    let info = {
        let mut guard = state()
            .snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.checking || guard.progress.busy {
            return;
        }
        let Some(info) = guard.info.clone() else {
            guard.error = Some("请先检查更新".to_string());
            return;
        };
        if !info.available {
            guard.error = Some("当前已是最新版本".to_string());
            return;
        }
        let Some(asset) = info.asset.as_ref() else {
            guard.error = Some("该版本未提供单文件直更程序，请打开发布页查看".to_string());
            return;
        };
        state().cancel.store(false, AtomicOrdering::Relaxed);
        guard.error = None;
        guard.updated_binary = None;
        guard.progress = UpdateProgress {
            busy: true,
            message: "正在准备原地更新…".to_string(),
            downloaded: 0,
            total: asset.size,
        };
        info
    };

    std::thread::spawn(move || {
        let cancel = Arc::clone(&state().cancel);
        let result = download_and_swap(&info, &net, &cancel, |message, downloaded, total| {
            let mut guard = state()
                .snapshot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.progress = UpdateProgress {
                busy: true,
                message: message.to_string(),
                downloaded,
                total,
            };
            drop(guard);
            ctx.request_repaint();
        });
        {
            let mut guard = state()
                .snapshot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.progress.busy = false;
            match result {
                Ok(path) => {
                    guard.progress.message = "更新完成，可立即重启生效".to_string();
                    guard.updated_binary = Some(path);
                    guard.error = None;
                }
                Err(error) => {
                    guard.progress.message.clear();
                    guard.error = Some(error);
                }
            }
        }
        ctx.request_repaint();
    });
}

/// Spawn the newly swapped executable so the user restarts directly into the
/// updated version.
pub fn restart_into(exe: &Path) -> Result<(), String> {
    Command::new(exe)
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("无法启动新版本程序：{error}"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ParsedVersion {
    major: u64,
    minor: u64,
    patch: u64,
    /// `None` means stable release (ranks higher than any prerelease of the same core version).
    prerelease: Option<u64>,
}

impl Ord for ParsedVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (self.prerelease, other.prerelease) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => a.cmp(&b),
            })
    }
}

impl PartialOrd for ParsedVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn parse_version(text: &str) -> Option<ParsedVersion> {
    let trimmed = text.trim().trim_start_matches(['v', 'V']);
    let without_build = trimmed.split('+').next()?;
    let (core, pre) = match without_build.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (without_build, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    let prerelease = pre.map(|suffix| {
        suffix
            .rsplit('.')
            .next()
            .and_then(|num| num.parse::<u64>().ok())
            .unwrap_or(0)
    });
    Some(ParsedVersion {
        major,
        minor,
        patch,
        prerelease,
    })
}

fn build_client(
    direct: bool,
    net: &UpdaterNetConfig,
    timeout_secs: u64,
) -> Result<reqwest::blocking::Client, String> {
    let mut builder = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(timeout_secs))
        .user_agent(USER_AGENT);
    if direct || net.no_proxy {
        builder = builder.no_proxy();
    }
    let ca_path = net.ca_cert_path.trim();
    if !ca_path.is_empty() {
        let pem = fs::read(ca_path)
            .map_err(|error| format!("无法读取自定义 CA 证书（{ca_path}）：{error}"))?;
        let cert = reqwest::Certificate::from_pem(&pem)
            .map_err(|error| format!("自定义 CA 证书格式无效（{ca_path}）：{error}"))?;
        builder = builder.add_root_certificate(cert);
    }
    builder.build().map_err(|error| error.to_string())
}

fn fetch_official_github_json(
    url: &str,
    net: &UpdaterNetConfig,
) -> Result<serde_json::Value, String> {
    let attempts: &[bool] = if net.no_proxy {
        &[true]
    } else {
        &[false, true]
    };
    let mut last_error = String::new();
    for &direct in attempts {
        let client = build_client(direct, net, 20)?;
        let response = client
            .get(url)
            .header("Accept", "application/vnd.github+json")
            .send()
            .and_then(reqwest::blocking::Response::error_for_status);
        match response {
            Ok(response) => {
                if response.url().scheme() != "https"
                    || response.url().host_str() != Some("api.github.com")
                {
                    last_error = "官方更新元数据被重定向到非 GitHub 地址".to_string();
                    continue;
                }
                let text = response
                    .text()
                    .map_err(|error| format!("读取响应失败：{error}"))?;
                return serde_json::from_str(&text)
                    .map_err(|error| format!("解析版本信息失败：{error}"));
            }
            Err(error) => last_error = error.to_string(),
        }
    }
    Err(last_error)
}

/// Only GitHub's official HTTPS API may supply release metadata and expected
/// digests. Download mirrors never supply both a binary and its hash.
fn check_latest(net: &UpdaterNetConfig) -> Result<UpdateInfo, String> {
    let current = env!("CARGO_PKG_VERSION");
    let latest_url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let release = match fetch_official_github_json(&latest_url, net) {
        Ok(value) => value,
        Err(latest_err) => {
            // Fall back to the most recent release (including pre-releases such as -rc.N)
            // when the repository has no stable release yet.
            let list_url = format!("https://api.github.com/repos/{REPO}/releases?per_page=1");
            match fetch_official_github_json(&list_url, net) {
                Ok(serde_json::Value::Array(mut items)) if !items.is_empty() => items.remove(0),
                Ok(_) => return Err("仓库暂未发布任何 Release 版本".to_string()),
                Err(_) => return Err(format!("无法从 GitHub 官方 API 检查更新：{latest_err}")),
            }
        }
    };
    parse_release(&release, current)
}

fn validate_asset_url(url: &str) -> Result<(), String> {
    let parsed = reqwest::Url::parse(url).map_err(|_| "更新地址无效".to_string())?;
    let prefix = format!("/{REPO}/releases/download/");
    if parsed.scheme() != "https"
        || parsed.host_str() != Some("github.com")
        || !parsed.path().starts_with(&prefix)
    {
        return Err("更新地址不属于 Toy 官方 Release".to_string());
    }
    Ok(())
}

fn release_digest(asset: &serde_json::Value) -> Option<String> {
    let hash = asset["digest"]
        .as_str()
        .and_then(|value| value.strip_prefix("sha256:"))
        .filter(|hash| hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()))?;
    Some(hash.to_ascii_lowercase())
}

fn has_extension(name: &str, expected: &str) -> bool {
    Path::new(name)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(expected))
}

fn is_matching_platform_binary(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if has_extension(name, "zip")
        || has_extension(name, "gz")
        || has_extension(name, "sha256")
        || has_extension(name, "sig")
        || has_extension(name, "txt")
    {
        return false;
    }
    if cfg!(windows) {
        lower.starts_with("toy-gui") && has_extension(name, "exe")
    } else if cfg!(target_os = "linux") {
        lower == "toy-gui"
            || (lower.starts_with("toy-gui")
                && lower.contains("linux")
                && !has_extension(name, "exe"))
    } else {
        false
    }
}

fn select_asset(assets: &[serde_json::Value]) -> Option<UpdateAsset> {
    let asset = assets.iter().find(|entry| {
        entry["name"]
            .as_str()
            .is_some_and(is_matching_platform_binary)
    })?;
    let name = asset["name"].as_str()?.to_string();
    let url = asset["browser_download_url"].as_str()?.to_string();
    validate_asset_url(&url).ok()?;
    let size = asset["size"].as_u64().filter(|size| *size > 0)?;
    let sha256 = release_digest(asset)?;
    Some(UpdateAsset {
        name,
        url,
        size,
        sha256,
    })
}

fn parse_release(release: &serde_json::Value, current: &str) -> Result<UpdateInfo, String> {
    let tag = release["tag_name"]
        .as_str()
        .ok_or("版本信息缺少 tag_name")?
        .to_string();
    let latest = tag.trim().trim_start_matches(['v', 'V']).to_string();
    let latest_ver = parse_version(&latest).ok_or("远端版本号格式无效")?;
    let current_ver = parse_version(current);
    let available = current_ver.is_none_or(|cur| latest_ver > cur);
    let release_url = release["html_url"]
        .as_str()
        .filter(|url| url.starts_with(&format!("https://github.com/{REPO}/releases/")))
        .map_or_else(
            || format!("https://github.com/{REPO}/releases/tag/{tag}"),
            str::to_string,
        );
    let notes: String = release["body"]
        .as_str()
        .unwrap_or("")
        .trim()
        .chars()
        .take(3000)
        .collect();
    let asset = release["assets"]
        .as_array()
        .and_then(|items| select_asset(items));
    Ok(UpdateInfo {
        current: current.to_string(),
        latest,
        tag,
        release_url,
        notes,
        available,
        asset,
    })
}

fn expected_magic() -> &'static [u8] {
    if cfg!(windows) {
        b"MZ"
    } else {
        b"\x7fELF"
    }
}

fn backup_path(current_exe: &Path) -> PathBuf {
    let mut os = current_exe.as_os_str().to_os_string();
    os.push(".old");
    PathBuf::from(os)
}

fn staging_path(current_exe: &Path) -> PathBuf {
    let mut os = current_exe.as_os_str().to_os_string();
    os.push(".new");
    PathBuf::from(os)
}

fn download_and_swap(
    info: &UpdateInfo,
    net: &UpdaterNetConfig,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(&str, u64, u64),
) -> Result<PathBuf, String> {
    let asset = info
        .asset
        .as_ref()
        .ok_or_else(|| "该版本未提供可直接原地替换的程序文件".to_string())?;
    let current_exe =
        std::env::current_exe().map_err(|error| format!("无法定位当前程序路径：{error}"))?;
    let staged = staging_path(&current_exe);

    let mut routes: Vec<(String, bool, String)> = Vec::new();
    for mirror in MIRRORS {
        let host = mirror.trim_start_matches("https://");
        routes.push((
            format!("{mirror}/{}", asset.url),
            true,
            format!("镜像 {host}"),
        ));
    }
    if !net.no_proxy {
        routes.push((asset.url.clone(), false, "GitHub（系统代理）".to_string()));
    }
    routes.push((asset.url.clone(), true, "GitHub 直连".to_string()));

    let mut last_error = String::new();
    let mut downloaded_ok = false;
    for (url, direct, route) in routes {
        if cancel.load(AtomicOrdering::Relaxed) {
            let _ = fs::remove_file(&staged);
            return Err("已取消更新".to_string());
        }
        let label = format!("正在下载 Toy {} · {route}", info.latest);
        on_progress(&label, 0, asset.size);
        match download_verified_binary(
            &staged,
            &url,
            direct,
            net,
            asset.size,
            &asset.sha256,
            cancel,
            |done, total| on_progress(&label, done, total),
        ) {
            Ok(()) => {
                downloaded_ok = true;
                break;
            }
            Err(error) => {
                let _ = fs::remove_file(&staged);
                if cancel.load(AtomicOrdering::Relaxed) {
                    return Err("已取消更新".to_string());
                }
                last_error = format!("{route}：{error}");
            }
        }
    }
    if !downloaded_ok {
        return Err(format!("所有下载线路均失败：{last_error}"));
    }

    on_progress("正在原地替换程序文件…", asset.size, asset.size);
    swap_executable(&current_exe, &staged)?;
    Ok(current_exe)
}

#[allow(clippy::too_many_arguments)]
fn download_verified_binary(
    target: &Path,
    url: &str,
    direct: bool,
    net: &UpdaterNetConfig,
    expected_size: u64,
    expected_sha256: &str,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(u64, u64),
) -> Result<(), String> {
    let client = build_client(direct, net, 600)?;
    let mut response = client
        .get(url)
        .send()
        .and_then(reqwest::blocking::Response::error_for_status)
        .map_err(|error| format!("连接失败：{error}"))?;
    if let Some(length) = response.content_length() {
        if expected_size > 0 && length != expected_size {
            return Err(format!("文件大小不一致（{length} / {expected_size}）"));
        }
    }
    let mut file =
        File::create(target).map_err(|error| format!("无法写入更新临时文件：{error}"))?;
    let mut digest = Sha256::new();
    let mut magic = Vec::with_capacity(4);
    let mut buffer = vec![0u8; 64 * 1024];
    let mut downloaded = 0u64;
    let needed_magic = expected_magic();

    loop {
        if cancel.load(AtomicOrdering::Relaxed) {
            return Err("已取消更新".to_string());
        }
        let read = response
            .read(&mut buffer)
            .map_err(|error| format!("下载中断：{error}"))?;
        if read == 0 {
            break;
        }
        let chunk = &buffer[..read];
        if magic.len() < needed_magic.len() {
            let take = (needed_magic.len() - magic.len()).min(chunk.len());
            magic.extend_from_slice(&chunk[..take]);
        }
        downloaded = downloaded.saturating_add(read as u64);
        if expected_size > 0 && downloaded > expected_size {
            return Err("下载内容超出预期大小".to_string());
        }
        digest.update(chunk);
        file.write_all(chunk)
            .map_err(|error| format!("写入失败：{error}"))?;
        on_progress(downloaded, expected_size);
    }
    file.flush().map_err(|error| format!("落盘失败：{error}"))?;
    drop(file);

    if expected_size > 0 && downloaded != expected_size {
        return Err("更新文件不完整".to_string());
    }
    if magic.as_slice() != needed_magic {
        return Err("下载内容不是有效的可执行程序".to_string());
    }
    let actual_sha256 = format!("{:x}", digest.finalize());
    if actual_sha256 != expected_sha256 {
        return Err("SHA256 校验失败，已丢弃文件".to_string());
    }
    Ok(())
}

/// Replace `current_exe` in place with `staged_exe`.
///
/// On Windows a running `.exe` cannot be overwritten directly, but it can be
/// renamed aside (`*.old`) so the new binary takes its path immediately.
/// On Unix, `rename` atomically replaces the directory entry while the old
/// inode stays alive until process exit.
fn swap_executable(current_exe: &Path, staged_exe: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(staged_exe, fs::Permissions::from_mode(0o755))
            .map_err(|error| format!("无法设置可执行权限：{error}"))?;
        fs::rename(staged_exe, current_exe).map_err(|error| {
            let _ = fs::remove_file(staged_exe);
            format!("原地替换程序失败（请检查目录写入权限）：{error}")
        })
    }
    #[cfg(windows)]
    {
        let backup = backup_path(current_exe);
        if backup.exists() {
            let _ = fs::remove_file(&backup);
        }
        fs::rename(current_exe, &backup)
            .map_err(|error| format!("无法备份当前程序文件（请检查目录写入权限）：{error}"))?;
        if let Err(error) = fs::rename(staged_exe, current_exe) {
            let _ = fs::rename(&backup, current_exe);
            let _ = fs::remove_file(staged_exe);
            return Err(format!("原地替换程序失败，已自动回滚：{error}"));
        }
        Ok(())
    }
}

pub fn format_bytes(bytes: u64) -> String {
    #[allow(clippy::cast_precision_loss)]
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.0} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn version_comparison_handles_rc_and_stable() {
        assert!(parse_version("0.2.0") > parse_version("0.2.0-rc.2"));
        assert!(parse_version("0.2.0-rc.2") > parse_version("0.2.0-rc.1"));
        assert!(parse_version("v0.2.1") > parse_version("0.2.0"));
        assert!(parse_version("0.2.0-rc.1") > parse_version("0.1.9"));
        assert_eq!(parse_version("v1"), parse_version("1.0.0"));
        assert_eq!(parse_version("invalid"), None);
    }

    #[test]
    fn release_asset_url_must_belong_to_toy_repo() {
        assert!(validate_asset_url(&format!(
            "https://github.com/{REPO}/releases/download/v0.2.0/toy-gui-windows-x86_64.exe"
        ))
        .is_ok());
        for bad in [
            "https://github.com/other/Toy/releases/download/v0.2.0/toy-gui.exe",
            "https://example.com/baseless1119/Toy/releases/download/v0.2.0/toy-gui.exe",
            "http://github.com/baseless1119/Toy/releases/download/v0.2.0/toy-gui.exe",
        ] {
            assert!(validate_asset_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn parse_release_selects_platform_standalone_binary_with_digest() {
        let name = if cfg!(windows) {
            "toy-gui-x86_64-pc-windows-msvc.exe"
        } else {
            "toy-gui-x86_64-unknown-linux-gnu"
        };
        let digest = "a".repeat(64);
        let release = serde_json::json!({
            "tag_name": "v0.2.0",
            "html_url": format!("https://github.com/{REPO}/releases/tag/v0.2.0"),
            "body": "Release notes here",
            "assets": [
                {
                    "name": "toy-0.2.0-x86_64-unknown-linux-gnu.tar.gz",
                    "browser_download_url": format!("https://github.com/{REPO}/releases/download/v0.2.0/toy-0.2.0-x86_64-unknown-linux-gnu.tar.gz"),
                    "size": 12345,
                    "digest": format!("sha256:{digest}")
                },
                {
                    "name": name,
                    "browser_download_url": format!("https://github.com/{REPO}/releases/download/v0.2.0/{name}"),
                    "size": 9876,
                    "digest": format!("sha256:{digest}")
                }
            ]
        });
        let info = parse_release(&release, "0.2.0-rc.1").expect("parse release");
        assert!(info.available);
        assert_eq!(info.latest, "0.2.0");
        let asset = info.asset.expect("standalone binary asset");
        assert_eq!(asset.name, name);
        assert_eq!(asset.sha256, digest);
    }

    #[test]
    fn download_verifies_magic_bytes_and_sha256() {
        let dir = std::env::temp_dir().join(format!("toy-updater-test-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let target = dir.join("toy-gui.new");

        let mut good_bytes = expected_magic().to_vec();
        good_bytes.extend_from_slice(b"valid-toy-binary-payload");
        let good_sha = format!("{:x}", Sha256::digest(&good_bytes));

        let mut wrong_sha_bytes = expected_magic().to_vec();
        wrong_sha_bytes.extend_from_slice(b"tampered-toy-binary-payload");

        let bad_magic_bytes = b"<!DOCTYPE html>not-a-binary!".to_vec();

        for (payload, expected_ok) in [
            (bad_magic_bytes, false),
            (wrong_sha_bytes, false),
            (good_bytes.clone(), true),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
            let addr = listener.local_addr().expect("addr");
            let body = payload.clone();
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().expect("accept");
                let mut req = [0u8; 2048];
                let _ = stream.read(&mut req);
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                stream.write_all(header.as_bytes()).expect("header");
                stream.write_all(&body).expect("body");
            });
            let url = format!("http://{addr}/toy-gui");
            let cancel = AtomicBool::new(false);
            let result = download_verified_binary(
                &target,
                &url,
                true,
                &UpdaterNetConfig::default(),
                good_bytes.len() as u64,
                &good_sha,
                &cancel,
                |_, _| {},
            );
            server.join().expect("server");
            assert_eq!(result.is_ok(), expected_ok, "{result:?}");
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_ca_cert_path_returns_clear_error() {
        let net = UpdaterNetConfig {
            no_proxy: true,
            ca_cert_path: "/nonexistent/toy-test-ca-missing.pem".to_string(),
        };
        let err = build_client(true, &net, 10).expect_err("missing CA should fail");
        assert!(err.contains("无法读取自定义 CA 证书"), "{err}");
    }

    #[test]
    fn in_place_swap_replaces_binary_atomically() {
        let dir = std::env::temp_dir().join(format!("toy-swap-test-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let current = dir.join("toy-gui");
        let staged = staging_path(&current);
        fs::write(&current, b"old-binary").expect("write old");
        fs::write(&staged, b"new-binary").expect("write new");

        swap_executable(&current, &staged).expect("swap");
        assert_eq!(fs::read(&current).expect("read swapped"), b"new-binary");
        assert!(!staged.exists());

        let _ = fs::remove_dir_all(&dir);
    }
}

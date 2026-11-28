//! `toy aoci` — download AOCI, verify its checksum, and register it as an MCP
//! server for the current project.

use std::cmp::Ordering;
use std::error::Error;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use reqwest::blocking::Client;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

const REPO: &str = "aoci-spec/aoci-code";
const USER_AGENT: &str = "toy-aoci-installer";
const SHA256SUMS_ASSET: &str = "SHA256SUMS";

type Result<T> = std::result::Result<T, Box<dyn Error>>;

#[derive(Debug, Default, Clone, Copy)]
struct Options {
    prerelease: bool,
    force: bool,
}

impl Options {
    fn parse(args: &[String]) -> std::result::Result<Self, String> {
        let mut options = Self::default();
        for arg in args {
            match arg.as_str() {
                "--prerelease" | "--pre" => options.prerelease = true,
                "--force" => options.force = true,
                other => return Err(format!("未知参数: {other}")),
            }
        }
        Ok(options)
    }
}

pub fn run(args: &[String]) -> Result<()> {
    let Some(command) = args.first().map(String::as_str) else {
        print_usage();
        return Ok(());
    };
    let options = match Options::parse(&args[1..]) {
        Ok(options) => options,
        Err(error) => {
            print_usage();
            return Err(error.into());
        }
    };
    match command {
        "install" | "update" => install_or_update(options),
        "status" => status(options),
        "-h" | "--help" | "help" => {
            print_usage();
            Ok(())
        }
        other => Err(format!("未知的 aoci 子命令: {other}").into()),
    }
}

fn print_usage() {
    println!("用法: toy aoci <install|update|status> [--prerelease] [--force]");
    println!();
    println!("  install    下载并安装最新版本，然后写入 .toy/settings.json 的 MCP 配置");
    println!("  update     与 install 相同，用于手动检查并升级到最新版本");
    println!("  status     显示本地版本、MCP 配置和远程最新版本");
    println!();
    println!("  --prerelease  选择包含预发布版本的最新 release");
    println!("  --force       即使已安装相同或更高版本也重新下载");
}

fn install_or_update(options: Options) -> Result<()> {
    let project = project_root()?;
    let client = http_client()?;
    println!("检查 AOCI 最新版本…");
    let release = fetch_release(&client, options.prerelease)?;
    let root = install_root()?;
    let installed = installed_binary(&root);

    if !options.force {
        if let Some((version, binary)) = installed.as_ref() {
            if compare_versions(version, &release.version) != Ordering::Less {
                println!(
                    "已安装 AOCI {version}，无需更新（远程最新 {}）",
                    release.tag
                );
                let settings = register_mcp_server(binary, &project)?;
                println!("已确认 MCP 配置: {}", settings.display());
                return Ok(());
            }
        }
    }

    let (zip_name, zip_url) = release
        .zip_asset()
        .map(|(name, url)| (name.clone(), url.clone()))
        .ok_or_else(|| format!("release {} 中没有 windows_amd64 的 zip 包", release.tag))?;
    let sums_url = release
        .asset_url(SHA256SUMS_ASSET)
        .ok_or_else(|| format!("release {} 缺少 {SHA256SUMS_ASSET}，无法校验", release.tag))?
        .to_string();

    println!("下载 {zip_name}…");
    let zip_bytes = download(&client, &zip_url)?;
    println!("下载 {SHA256SUMS_ASSET}…");
    let sums = download_text(&client, &sums_url)?;
    let expected = expected_sha(&sums, &zip_name)
        .ok_or_else(|| format!("{SHA256SUMS_ASSET} 中没有 {zip_name} 的校验值"))?;
    let actual = hex_digest(&zip_bytes);
    if actual != expected {
        return Err(format!("SHA256 校验失败: 期望 {expected}，实际 {actual}").into());
    }

    let destination = root.join(&release.version);
    let temp_zip = std::env::temp_dir().join(format!("toy-aoci-{}.zip", release.version));
    fs::write(&temp_zip, &zip_bytes)?;
    let extract_result = extract_zip(&temp_zip, &destination);
    let _ = fs::remove_file(&temp_zip);
    extract_result?;

    let binary = destination.join(binary_name());
    if !binary.is_file() {
        return Err(format!("解压后未找到 {}", binary.display()).into());
    }
    let settings = register_mcp_server(&binary, &project)?;

    println!("已安装 AOCI {} 到 {}", release.tag, destination.display());
    println!("已写入 MCP 配置: {}", settings.display());
    println!("下次启动 toy 或 toy-gui 时会自动加载 AOCI 工具。");
    Ok(())
}

fn status(options: Options) -> Result<()> {
    let project = project_root()?;
    let root = install_root()?;
    println!("安装目录: {}", root.display());
    let installed = installed_binary(&root);
    match installed.as_ref() {
        Some((version, binary)) => println!("本地版本: {version} ({})", binary.display()),
        None => println!("本地版本: 未安装"),
    }

    let settings_path = project.join(".toy").join("settings.json");
    match read_mcp_registration(&settings_path) {
        Some((command, args)) => println!(
            "MCP 配置: {} -> {} {}",
            settings_path.display(),
            command,
            args.join(" ")
        ),
        None => println!("MCP 配置: {} 中未注册 aoci", settings_path.display()),
    }

    let client = http_client()?;
    match fetch_release(&client, options.prerelease) {
        Ok(release) => {
            let has_update = installed.as_ref().is_none_or(|(version, _)| {
                compare_versions(version, &release.version) == Ordering::Less
            });
            let hint = if has_update {
                "有可用更新，运行 `toy aoci update`"
            } else {
                "已是最新"
            };
            println!("远程最新: {}（{hint}）", release.tag);
        }
        Err(error) => println!("检查远程更新失败: {error}"),
    }
    Ok(())
}

fn project_root() -> Result<PathBuf> {
    Ok(std::env::current_dir()?)
}

fn http_client() -> Result<Client> {
    Ok(Client::builder()
        .user_agent(USER_AGENT)
        .timeout(std::time::Duration::from_secs(300))
        .http1_only()
        .build()?)
}

fn install_root() -> Result<PathBuf> {
    let home = runtime::home_dir().ok_or("无法确定用户主目录")?;
    Ok(home.join(".toy").join("tools").join("aoci"))
}

fn binary_name() -> &'static str {
    if cfg!(windows) {
        "aoci.exe"
    } else {
        "aoci"
    }
}

fn installed_binary(root: &Path) -> Option<(String, PathBuf)> {
    let mut best: Option<(String, PathBuf)> = None;
    for entry in fs::read_dir(root).ok()?.flatten() {
        let version = entry.file_name().to_string_lossy().to_string();
        let binary = entry.path().join(binary_name());
        if !binary.is_file() {
            continue;
        }
        let is_newer = best
            .as_ref()
            .is_none_or(|(current, _)| compare_versions(&version, current) == Ordering::Greater);
        if is_newer {
            best = Some((version, binary));
        }
    }
    best
}

struct Release {
    tag: String,
    version: String,
    assets: Vec<(String, String)>,
}

impl Release {
    fn from_value(value: &Value) -> Result<Self> {
        let tag = value
            .get("tag_name")
            .and_then(Value::as_str)
            .ok_or("release 缺少 tag_name")?
            .to_string();
        let version = tag.trim_start_matches('v').to_string();
        let assets = value
            .get("assets")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|asset| {
                        let name = asset.get("name")?.as_str()?.to_string();
                        let url = asset.get("browser_download_url")?.as_str()?.to_string();
                        Some((name, url))
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(Self {
            tag,
            version,
            assets,
        })
    }

    fn asset_url(&self, name: &str) -> Option<&str> {
        self.assets
            .iter()
            .find(|(asset, _)| asset == name)
            .map(|(_, url)| url.as_str())
    }

    fn zip_asset(&self) -> Option<&(String, String)> {
        let expected = format!("aoci_{}_windows_amd64.zip", self.version);
        self.assets
            .iter()
            .find(|(name, _)| name == &expected)
            .or_else(|| {
                self.assets.iter().find(|(name, _)| {
                    name.to_ascii_lowercase().contains("windows_amd64")
                        && std::path::Path::new(name)
                            .extension()
                            .is_some_and(|extension| extension.eq_ignore_ascii_case("zip"))
                })
            })
    }
}

fn fetch_release(client: &Client, prerelease: bool) -> Result<Release> {
    let value = if prerelease {
        let url = format!("https://api.github.com/repos/{REPO}/releases?per_page=30");
        let list: Value = get_json(client, &url)?;
        let release = list
            .as_array()
            .and_then(|items| {
                items
                    .iter()
                    .find(|item| item.get("draft").and_then(Value::as_bool) != Some(true))
            })
            .ok_or("没有可用的 release")?;
        release.clone()
    } else {
        let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
        get_json(client, &url)?
    };
    Release::from_value(&value)
}

fn get_json(client: &Client, url: &str) -> Result<Value> {
    Ok(client.get(url).send()?.error_for_status()?.json()?)
}

fn download(client: &Client, url: &str) -> Result<Vec<u8>> {
    let response = client.get(url).send()?.error_for_status()?;
    let bytes = response
        .bytes()
        .map_err(|error| format!("下载 {url} 失败: {error}"))?;
    Ok(bytes.to_vec())
}

fn download_text(client: &Client, url: &str) -> Result<String> {
    Ok(client.get(url).send()?.error_for_status()?.text()?)
}

fn expected_sha(sums: &str, asset_name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let name = parts
            .next()?
            .trim_start_matches('*')
            .trim_start_matches("./");
        (name == asset_name && hash.len() == 64).then(|| hash.to_ascii_lowercase())
    })
}

fn hex_digest(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut output = String::with_capacity(64);
    for byte in digest {
        let _ = write!(output, "{byte:02x}");
    }
    output
}

fn extract_zip(zip: &Path, destination: &Path) -> Result<()> {
    fs::create_dir_all(destination)?;
    let status = if cfg!(windows) {
        Command::new("powershell")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Expand-Archive -LiteralPath $env:TOY_AOCI_ZIP -DestinationPath $env:TOY_AOCI_DEST -Force",
            ])
            .env("TOY_AOCI_ZIP", zip)
            .env("TOY_AOCI_DEST", destination)
            .status()?
    } else {
        Command::new("unzip")
            .arg("-o")
            .arg(zip)
            .arg("-d")
            .arg(destination)
            .status()?
    };
    if !status.success() {
        return Err(format!("解压 {} 失败", zip.display()).into());
    }
    Ok(())
}

fn register_mcp_server(binary: &Path, project: &Path) -> Result<PathBuf> {
    let settings_path = project.join(".toy").join("settings.json");
    if let Some(parent) = settings_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut document = match fs::read_to_string(&settings_path) {
        Ok(text) if text.trim().is_empty() => Value::Object(Map::new()),
        Ok(text) => serde_json::from_str(&text)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Value::Object(Map::new()),
        Err(error) => return Err(error.into()),
    };

    let object = document
        .as_object_mut()
        .ok_or(".toy/settings.json 顶层必须是 JSON 对象")?;
    if !object.contains_key("mcpServers") {
        object.insert("mcpServers".to_string(), json!({}));
    }
    let servers = object
        .get_mut("mcpServers")
        .and_then(Value::as_object_mut)
        .ok_or(".toy/settings.json 中的 mcpServers 必须是 JSON 对象")?;
    servers.insert(
        "aoci".to_string(),
        json!({
            "type": "stdio",
            "command": binary.display().to_string(),
            "args": ["--repo", project.display().to_string(), "mcp"],
        }),
    );

    fs::write(
        &settings_path,
        format!("{}\n", serde_json::to_string_pretty(&document)?),
    )?;
    Ok(settings_path)
}

fn read_mcp_registration(path: &Path) -> Option<(String, Vec<String>)> {
    let text = fs::read_to_string(path).ok()?;
    let document: Value = serde_json::from_str(&text).ok()?;
    let server = document.get("mcpServers")?.get("aoci")?;
    let command = server.get("command")?.as_str()?.to_string();
    let args = server
        .get("args")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    Some((command, args))
}

fn compare_versions(left: &str, right: &str) -> Ordering {
    let (left_parts, left_suffix) = parse_version(left);
    let (right_parts, right_suffix) = parse_version(right);
    let length = left_parts.len().max(right_parts.len());
    for index in 0..length {
        let left_part = left_parts.get(index).copied().unwrap_or(0);
        let right_part = right_parts.get(index).copied().unwrap_or(0);
        match left_part.cmp(&right_part) {
            Ordering::Equal => {}
            other => return other,
        }
    }
    compare_prerelease(left_suffix.as_deref(), right_suffix.as_deref())
}

fn compare_prerelease(left: Option<&str>, right: Option<&str>) -> Ordering {
    match (left, right) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(left), Some(right)) => {
            let left_parts = left.split('.').collect::<Vec<_>>();
            let right_parts = right.split('.').collect::<Vec<_>>();
            let length = left_parts.len().max(right_parts.len());
            for index in 0..length {
                match (left_parts.get(index), right_parts.get(index)) {
                    (Some(left), Some(right)) => match compare_identifier(left, right) {
                        Ordering::Equal => {}
                        other => return other,
                    },
                    (Some(_), None) => return Ordering::Greater,
                    (None, Some(_)) => return Ordering::Less,
                    (None, None) => break,
                }
            }
            Ordering::Equal
        }
    }
}

fn compare_identifier(left: &str, right: &str) -> Ordering {
    match (left.parse::<u64>(), right.parse::<u64>()) {
        (Ok(left), Ok(right)) => left.cmp(&right),
        (Ok(_), Err(_)) => Ordering::Less,
        (Err(_), Ok(_)) => Ordering::Greater,
        (Err(_), Err(_)) => left.cmp(right),
    }
}

fn parse_version(value: &str) -> (Vec<u64>, Option<String>) {
    let trimmed = value.trim().trim_start_matches('v');
    let (core, suffix) = trimmed
        .split_once('-')
        .map_or((trimmed, None), |(core, suffix)| (core, Some(suffix)));
    let parts = core
        .split('.')
        .filter_map(|part| part.parse::<u64>().ok())
        .collect();
    (parts, suffix.map(ToString::to_string))
}

#[cfg(test)]
mod tests {
    use super::{compare_versions, expected_sha, parse_version};
    use std::cmp::Ordering;

    #[test]
    fn compares_release_versions() {
        assert_eq!(compare_versions("0.1.1", "0.1.1"), Ordering::Equal);
        assert_eq!(compare_versions("0.1.1", "0.2.0"), Ordering::Less);
        assert_eq!(compare_versions("v0.10.0", "0.9.9"), Ordering::Greater);
        assert_eq!(compare_versions("0.2.0", "0.2.0-rc2"), Ordering::Greater);
        assert_eq!(
            compare_versions("0.2.0-rc3", "0.2.0-rc2"),
            Ordering::Greater
        );
    }

    #[test]
    fn parses_prerelease_suffix() {
        let (parts, suffix) = parse_version("v0.2.0-rc2");
        assert_eq!(parts, vec![0, 2, 0]);
        assert_eq!(suffix.as_deref(), Some("rc2"));
    }

    #[test]
    fn finds_checksum_for_asset() {
        let sums = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa  aoci_0.1.1_windows_amd64.zip\n";
        assert_eq!(
            expected_sha(sums, "aoci_0.1.1_windows_amd64.zip").as_deref(),
            Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        );
        assert!(expected_sha(sums, "other.zip").is_none());
    }
}

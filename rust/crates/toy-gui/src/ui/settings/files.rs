use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Color32, Layout, RichText, Vec2};

use super::{card, heading, help, label};
use crate::app::ToyApp;
use crate::theme::{self, Tokens};

/// 项目内可编辑的助手设定文件，顺序与 runtime 的读取顺序一致。
const INSTRUCTION_FILES: &[(&str, &str)] = &[
    (
        "TOY.md",
        "项目级助手设定：写项目背景、编码规范和协作要求，可随项目提交共享。",
    ),
    (
        "TOY.local.md",
        "本地个人设定：只对自己生效的偏好，建议不提交到仓库。",
    ),
    (
        ".toy/TOY.md",
        "与 TOY.md 作用相同，放在 .toy 目录里，避免根目录杂乱。",
    ),
    (
        ".toy/instructions.md",
        "补充说明文件，内容同样会作为助手设定提供给模型。",
    ),
];

/// 注入词与助手设定：直接编辑那几个 md 文件，路径保持现有规则不变。
pub(super) fn files_section(app: &mut ToyApp, ui: &mut egui::Ui, t: &Tokens) {
    heading(
        ui,
        "设定",
        "编辑注入词与项目助手设定，保存后会在下一轮对话中生效。",
        t,
    );
    card(ui, t, |ui| {
        label(ui, "红队小猫", t);
        ui.add_space(5.0);
        ui.label("红队小猫默认关闭，可在会话输入框的「更多」中单独开启。");
    });
    ui.add_space(14.0);
    card(ui, t, |ui| {
        label(ui, "注入词", t);
        ui.add_space(5.0);
        help(
            ui,
            "每轮对话都会读取这个文件，用来设定助手的身份、语气与行为偏好。\
             <!-- persona --> 标记人格段：置顶注入并剥离内置身份句；\
             <!-- core --> 或不加标记的正文作为核心设定常驻注入；\
             <!-- redteam --> 只在红队模式开启时加载，留空使用内置指挥稿；\
             <!-- guard --> 标记收尾守则：排在系统提示最后，避免被后续内容稀释；\
             <!-- detail --> 之后的内容由模型按需读取。\
             点击「编辑注入词」会用系统默认程序打开。",
            t,
        );
        let inject_file = crate::settings::default_inject_file();
        if let Some(path) = crate::worker::injection_path(app.project_root.as_deref(), &inject_file)
        {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("文件位置：{}", path.display()))
                        .size(theme::TEXT_SMALL)
                        .monospace()
                        .color(t.text_faint),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if crate::ui::filled_button(ui, "编辑注入词", Vec2::new(0.0, 30.0), t).clicked()
                    {
                        app.open_inject_file();
                    }
                });
            });
            ui.add_space(4.0);
            let (text, color) = injection_file_status(&path, t);
            ui.label(RichText::new(text).size(theme::TEXT_SMALL).color(color));
        }
    });

    ui.add_space(14.0);
    card(ui, t, |ui| {
        label(ui, "助手设定", t);
        ui.add_space(5.0);
        help(
            ui,
            "这些文件的内容会加入系统提示，用来告诉模型项目背景、规范和你的偏好；越靠近项目目录的文件优先级越高。\
             点击「编辑 / 新建」会用系统默认程序打开对应文件。",
            t,
        );
        let Some(root) = app.project_root.clone() else {
            ui.add_space(8.0);
            ui.label(
                RichText::new("请先打开项目，再编辑项目内的设定文件。")
                    .size(theme::TEXT_SMALL)
                    .color(t.warning),
            );
            return;
        };
        for (relative, description) in INSTRUCTION_FILES {
            instruction_row(app, ui, &root, relative, description, t);
        }
    });
}

const FILE_STATUS_CACHE_TTL: Duration = Duration::from_secs(1);

#[derive(Clone, Copy)]
enum StatusTone {
    Success,
    Warning,
    Danger,
    Faint,
}

impl StatusTone {
    fn color(self, t: &Tokens) -> Color32 {
        match self {
            Self::Success => t.success,
            Self::Warning => t.warning,
            Self::Danger => t.danger,
            Self::Faint => t.text_faint,
        }
    }
}

struct CachedFileStatus {
    checked_at: Instant,
    exists: bool,
    text: String,
    tone: StatusTone,
}

fn file_status_cache() -> &'static Mutex<HashMap<(bool, PathBuf), CachedFileStatus>> {
    static CACHE: OnceLock<Mutex<HashMap<(bool, PathBuf), CachedFileStatus>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn invalidate_file_status_cache(path: &Path) {
    if let Ok(mut cache) = file_status_cache().lock() {
        cache.remove(&(true, path.to_path_buf()));
        cache.remove(&(false, path.to_path_buf()));
    }
}

fn injection_file_status(path: &Path, t: &Tokens) -> (String, Color32) {
    let key = (true, path.to_path_buf());
    if let Ok(cache) = file_status_cache().lock() {
        if let Some(entry) = cache.get(&key) {
            if entry.checked_at.elapsed() < FILE_STATUS_CACHE_TTL {
                return (entry.text.clone(), entry.tone.color(t));
            }
        }
    }
    let (exists, text, tone) = match std::fs::read_to_string(path) {
        Ok(content) => {
            let sections = runtime::parse_injection(&content);
            let head_len = sections
                .head
                .as_ref()
                .map_or(0, |value| value.chars().count());
            let core_len = sections.core.chars().count();
            let guard_len = sections
                .guard
                .as_ref()
                .map_or(0, |value| value.chars().count());
            let detail_len = sections.detail.as_ref().map(|value| value.chars().count());
            let redteam_len = sections
                .redteam
                .as_ref()
                .map_or(0, |value| value.chars().count());
            if head_len == 0
                && core_len == 0
                && guard_len == 0
                && redteam_len == 0
                && detail_len.is_none()
            {
                (
                    true,
                    "该文件为空，不会注入".to_string(),
                    StatusTone::Warning,
                )
            } else {
                let mut parts = Vec::new();
                if head_len > 0 {
                    parts.push(format!("人格 {head_len} 字"));
                }
                if core_len > 0 {
                    parts.push(format!("核心 {core_len} 字"));
                }
                if guard_len > 0 {
                    parts.push(format!("守则 {guard_len} 字"));
                }
                parts.push(if redteam_len > 0 {
                    format!("红队 {redteam_len} 字（仅开启时）")
                } else {
                    "红队使用内置指挥稿".to_string()
                });
                if let Some(detail_len) = detail_len {
                    parts.push(format!("详细 {detail_len} 字（按需读取）"));
                }
                (
                    true,
                    format!("已就绪：{}", parts.join(" · ")),
                    StatusTone::Success,
                )
            }
        }
        Err(_) => (
            false,
            format!("未找到：{}", path.display()),
            StatusTone::Danger,
        ),
    };
    if let Ok(mut cache) = file_status_cache().lock() {
        if cache.len() > 64 {
            cache.clear();
        }
        cache.insert(
            key,
            CachedFileStatus {
                checked_at: Instant::now(),
                exists,
                text: text.clone(),
                tone,
            },
        );
    }
    (text, tone.color(t))
}

fn instruction_file_status(path: &Path, t: &Tokens) -> (bool, String, Color32) {
    let key = (false, path.to_path_buf());
    if let Ok(cache) = file_status_cache().lock() {
        if let Some(entry) = cache.get(&key) {
            if entry.checked_at.elapsed() < FILE_STATUS_CACHE_TTL {
                return (entry.exists, entry.text.clone(), entry.tone.color(t));
            }
        }
    }
    let (exists, text, tone) = match std::fs::read_to_string(path) {
        Ok(content) => (
            true,
            format!("已存在 · {} 字", content.chars().count()),
            StatusTone::Success,
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            (false, "未创建".to_string(), StatusTone::Faint)
        }
        Err(_) => (path.exists(), "无法读取".to_string(), StatusTone::Danger),
    };
    if let Ok(mut cache) = file_status_cache().lock() {
        if cache.len() > 64 {
            cache.clear();
        }
        cache.insert(
            key,
            CachedFileStatus {
                checked_at: Instant::now(),
                exists,
                text: text.clone(),
                tone,
            },
        );
    }
    (exists, text, tone.color(t))
}

fn instruction_row(
    app: &mut ToyApp,
    ui: &mut egui::Ui,
    root: &Path,
    relative: &str,
    description: &str,
    t: &Tokens,
) {
    let path = root.join(relative);
    let (exists, status, color) = instruction_file_status(&path, t);
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(relative)
                .size(theme::TEXT_SMALL)
                .monospace()
                .color(t.text),
        )
        .on_hover_text(path.display().to_string());
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let action = if exists { "编辑" } else { "新建" };
            if crate::ui::filled_button(ui, action, Vec2::new(0.0, 30.0), t).clicked() {
                invalidate_file_status_cache(&path);
                app.open_instruction_file(&path);
            }
            ui.label(RichText::new(status).size(theme::TEXT_SMALL).color(color));
        });
    });
    help(ui, description, t);
}

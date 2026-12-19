use std::collections::BTreeSet;
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Color32, FontId, Layout, RichText, Sense, TextEdit, Vec2};

use super::{card, heading, help, label};
use crate::app::ToyApp;
use crate::theme::{self, Tokens};
use crate::ui::icons::{self, Icon};

pub(super) fn mcp_section(app: &mut ToyApp, ui: &mut egui::Ui, t: &Tokens) {
    heading(ui, "MCP 服务", "本地 MCP 服务与工具", t);
    let Some(root) = app.project_root.clone() else {
        card(ui, t, |ui| {
            help(ui, "请先打开项目，以加载该项目可用的 MCP 服务。", t);
            if ui.button("打开项目").clicked() {
                app.open_project_dialog();
            }
        });
        return;
    };

    let (entries, snapshot, busy, prerelease, needs_start, top_output) = {
        let Ok(mut state) = mcp_ui().lock() else {
            return;
        };
        let mut needs_start = false;
        let root_changed = state.last_root.as_ref() != Some(&root);
        if root_changed {
            state.editor = None;
            state.last_root = Some(root.clone());
            state.output.clear();
            state.output_for = None;
            state.cached_entries = None;
            state.cached_snapshot = None;
        }
        let entries_fresh = state
            .cached_entries
            .as_ref()
            .is_some_and(|(at, _)| at.elapsed() < Duration::from_millis(1500));
        if !entries_fresh {
            state.cached_entries = Some((Instant::now(), scan_mcp_servers(&root)));
        }
        let snapshot_fresh = state
            .cached_snapshot
            .as_ref()
            .is_some_and(|(at, _)| at.elapsed() < Duration::from_millis(500));
        if !snapshot_fresh {
            state.cached_snapshot = Some((Instant::now(), tools::mcp_host::snapshot(&root)));
        }
        let entries = state
            .cached_entries
            .as_ref()
            .map_or_else(Vec::new, |(_, list)| list.clone());
        let snapshot = state
            .cached_snapshot
            .as_ref()
            .and_then(|(_, snap)| snap.clone());
        if root_changed && snapshot.is_none() {
            needs_start = true;
        }
        let top_output = if state.output_for.is_none() && !state.output.is_empty() {
            Some(state.output.clone())
        } else {
            None
        };
        (
            entries,
            snapshot,
            state.busy,
            state.prerelease,
            needs_start,
            top_output,
        )
    };
    if needs_start && !busy {
        start_mcp_task(
            root.clone(),
            prerelease,
            McpAction::Reload,
            None,
            ui.ctx().clone(),
        );
    }

    card(ui, t, |ui| {
        mcp_config_editor(ui, &root, busy, t);
        if let Some(output) = top_output {
            ui.label(output);
        }
        if entries.is_empty() {
            card(ui, t, |ui| {
                help(ui, "尚无 MCP 服务。点击右上角「＋ 添加」手动配置。", t);
            });
            return;
        }

        for entry in &entries {
            ui.separator();
            mcp_server_card(ui, t, &root, entry, snapshot.as_ref());
        }
    });

    if busy {
        ui.ctx().request_repaint_after(Duration::from_millis(250));
    }
}

fn mcp_server_menu(
    ui: &mut egui::Ui,
    root: &Path,
    entry: &McpEntry,
    busy: bool,
    prerelease: bool,
    t: &Tokens,
) {
    ui.menu_button("⚙", |ui| {
        if ui.button("编辑配置").clicked() {
            if let Some(source) = runtime::ConfigLoader::default_for(root)
                .discover()
                .into_iter()
                .find(|s| s.path == entry.file)
            {
                if let Ok(mut state) = mcp_ui().lock() {
                    match McpEditor::open(source) {
                        Ok(mut editor) => {
                            editor.draft = serde_json::to_string_pretty(
                                &serde_json::json!({ entry.name.clone(): editor.original[&entry.name] }),
                            )
                            .unwrap_or_default();
                            editor.target = Some(entry.name.clone());
                            state.editor = Some(editor);
                        }
                        Err(e) => {
                            state.output_for = None;
                            state.output = e;
                        }
                    }
                }
            }
            ui.close();
        }
        if ui
            .add_enabled(!busy, egui::Button::new("重新加载工具"))
            .clicked()
        {
            start_mcp_task(
                root.to_owned(),
                prerelease,
                McpAction::Reload,
                Some(entry.name.clone()),
                ui.ctx().clone(),
            );
            ui.close();
        }
        ui.menu_button(RichText::new("删除").color(t.danger), |ui| {
            if ui.button("确认移除此配置").clicked() {
                let result = runtime::ConfigLoader::default_for(root)
                    .discover()
                    .into_iter()
                    .find(|s| s.path == entry.file)
                    .ok_or_else(|| "找不到配置文件".to_string())
                    .and_then(McpEditor::open)
                    .and_then(|mut e| {
                        e.target = Some(entry.name.clone());
                        e.draft = "{}".into();
                        e.save()
                    });
                match result {
                    Ok(()) => {
                        invalidate_mcp_cache();
                        start_mcp_task(
                            root.to_owned(),
                            prerelease,
                            McpAction::Reload,
                            None,
                            ui.ctx().clone(),
                        );
                    }
                    Err(e) => {
                        if let Ok(mut state) = mcp_ui().lock() {
                            state.output_for = None;
                            state.output = e;
                        }
                    }
                }
                ui.close();
            }
        });
    })
    .response
    .on_hover_text(format!("管理{}配置", entry.scope));
}

#[allow(clippy::too_many_lines)]
fn mcp_server_card(
    ui: &mut egui::Ui,
    t: &Tokens,
    root: &Path,
    entry: &McpEntry,
    snapshot: Option<&tools::mcp_host::McpSnapshot>,
) {
    let prefix = format!("mcp__{}__", entry.name);
    let server_tools = snapshot.map_or_else(Vec::new, |snapshot| {
        snapshot
            .tools
            .iter()
            .filter(|name| name.starts_with(&prefix))
            .map(|name| name[prefix.len()..].to_string())
            .collect::<Vec<_>>()
    });
    let (initial_expanded, busy, prerelease, output) = {
        let Ok(state) = mcp_ui().lock() else {
            return;
        };
        (
            state.expanded.contains(&entry.name),
            state.busy,
            state.prerelease,
            if state.output_for.as_deref() == Some(entry.name.as_str()) {
                state.output.clone()
            } else {
                String::new()
            },
        )
    };
    let mut expanded = initial_expanded;
    let mut enabled = !entry.disabled;
    let mut toggle = None;
    let mut use_prerelease = prerelease;

    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            if crate::ui::icon_button(
                ui,
                if expanded {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronRight
                },
                false,
                t,
            )
            .clicked()
            {
                expanded = !expanded;
            }
            let colors = [
                Color32::from_rgb(127, 185, 251),
                Color32::from_rgb(229, 179, 94),
                Color32::from_rgb(208, 154, 228),
            ];
            let badge = colors[entry.name.bytes().map(usize::from).sum::<usize>() % colors.len()];
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::hover());
            ui.painter().rect_filled(rect, 5, badge);
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                entry
                    .name
                    .chars()
                    .next()
                    .unwrap_or('?')
                    .to_uppercase()
                    .to_string(),
                FontId::proportional(17.0),
                Color32::from_gray(25),
            );
            let status_color = if entry.disabled {
                t.text_faint
            } else if server_tools.is_empty() {
                t.warning
            } else {
                t.success
            };
            let (dot_rect, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
            ui.painter()
                .circle_filled(dot_rect.center(), 3.5, status_color);
            ui.label(
                RichText::new(&entry.name)
                    .strong()
                    .size(theme::TEXT_UI)
                    .color(t.text),
            );
            if !entry.disabled && !server_tools.is_empty() {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                icons::paint(ui.painter(), rect, Icon::Check, t.success, 1.5);
            } else if !entry.disabled && snapshot.is_some() {
                ui.label(RichText::new("未发现工具").small().color(t.warning));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if switch(ui, &mut enabled).changed() {
                    toggle = Some(enabled);
                }
                mcp_server_menu(ui, root, entry, busy, prerelease, t);
            });
        });

        if expanded {
            ui.add_space(8.0);
            ui.separator();
            ui.add_space(6.0);
            if entry.disabled {
                help(ui, "此服务已停用。打开开关后重新加载即可恢复。", t);
            } else if server_tools.is_empty() {
                help(ui, "尚未连接或未发现工具，可点击“重新加载”重试。", t);
            } else {
                label(ui, &format!("工具（{}）", server_tools.len()), t);
                for name in &server_tools {
                    ui.label(
                        RichText::new(name)
                            .monospace()
                            .size(theme::TEXT_SMALL)
                            .color(t.text_dim),
                    );
                }
            }
            ui.add_space(6.0);
            ui.label(
                RichText::new(format!("命令：{}", entry.detail))
                    .monospace()
                    .size(theme::TEXT_SMALL)
                    .color(t.text_faint),
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if crate::ui::ghost_button(ui, "重新加载", !busy, t).clicked() && !busy {
                    start_mcp_task(
                        root.to_path_buf(),
                        prerelease,
                        McpAction::Reload,
                        Some(entry.name.clone()),
                        ui.ctx().clone(),
                    );
                }
                if entry.name == "aoci" {
                    if crate::ui::ghost_button(ui, "检查更新", !busy, t).clicked() && !busy {
                        start_mcp_task(
                            root.to_path_buf(),
                            prerelease,
                            McpAction::Status,
                            Some(entry.name.clone()),
                            ui.ctx().clone(),
                        );
                    }
                    if crate::ui::filled_button(ui, "更新 AOCI", Vec2::new(96.0, 28.0), t).clicked()
                        && !busy
                    {
                        start_mcp_task(
                            root.to_path_buf(),
                            prerelease,
                            McpAction::Update,
                            Some(entry.name.clone()),
                            ui.ctx().clone(),
                        );
                    }
                }
            });
            if entry.name == "aoci" {
                if ui.checkbox(&mut use_prerelease, "使用预发布版").changed() {
                    if let Ok(mut state) = mcp_ui().lock() {
                        state.prerelease = use_prerelease;
                    }
                }
                help(
                    ui,
                    "更新会下载官方 release、校验 SHA256，并写入项目的 .toy/settings.json。首次使用前需在项目根目录执行 aoci init。",
                    t,
                );
            }
            if busy {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    crate::ui::activity_indicator(ui, 13.0, t.accent);
                    ui.label(
                        RichText::new("正在处理…")
                            .size(theme::TEXT_SMALL)
                            .color(t.text_dim),
                    );
                });
            }
            if !output.trim().is_empty() {
                ui.add_space(6.0);
                egui::ScrollArea::vertical()
                    .id_salt(("mcp_output", entry.name.as_str()))
                    .max_height(160.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(output.trim_end())
                                .monospace()
                                .size(theme::TEXT_SMALL)
                                .color(t.text_dim),
                        );
                    });
            }
        }
    });

    if expanded != initial_expanded {
        if let Ok(mut state) = mcp_ui().lock() {
            if expanded {
                state.expanded.insert(entry.name.clone());
            } else {
                state.expanded.remove(&entry.name);
            }
        }
    }
    if let Some(enabled) = toggle {
        match set_server_disabled(&entry.file, &entry.name, !enabled) {
            Ok(()) => {
                invalidate_mcp_cache();
                start_mcp_task(
                    root.to_path_buf(),
                    prerelease,
                    McpAction::Reload,
                    Some(entry.name.clone()),
                    ui.ctx().clone(),
                );
            }
            Err(error) => {
                if let Ok(mut state) = mcp_ui().lock() {
                    state.output = error;
                    state.output_for = Some(entry.name.clone());
                }
            }
        }
    }
}

fn switch(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let (rect, mut response) = ui.allocate_exact_size(Vec2::new(34.0, 18.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let amount = ui.ctx().animate_bool(response.id, *on);
    let radius = rect.height() / 2.0;
    let background = if *on {
        Color32::from_rgb(35, 166, 122)
    } else {
        ui.visuals().widgets.inactive.bg_fill
    };
    ui.painter().rect_filled(rect, radius, background);
    let center_x = rect.left() + radius + (rect.width() - radius * 2.0) * amount;
    ui.painter().circle_filled(
        egui::pos2(center_x, rect.center().y),
        radius - 2.0,
        Color32::WHITE,
    );
    response
}

#[derive(Default)]
struct McpUiState {
    busy: bool,
    prerelease: bool,
    output: String,
    output_for: Option<String>,
    expanded: BTreeSet<String>,
    last_root: Option<PathBuf>,
    editor: Option<McpEditor>,
    cached_entries: Option<(Instant, Vec<McpEntry>)>,
    cached_snapshot: Option<(Instant, Option<tools::mcp_host::McpSnapshot>)>,
}

fn invalidate_mcp_cache() {
    if let Ok(mut state) = mcp_ui().lock() {
        state.cached_entries = None;
        state.cached_snapshot = None;
    }
}

fn mcp_ui() -> &'static Mutex<McpUiState> {
    static STATE: OnceLock<Mutex<McpUiState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(McpUiState::default()))
}

struct McpEditor {
    target: Option<String>,
    source: runtime::ConfigEntry,
    original: serde_json::Value,
    draft: String,
}

fn scope_label(source: runtime::ConfigSource) -> &'static str {
    match source {
        runtime::ConfigSource::User => "用户",
        runtime::ConfigSource::Project => "项目",
        runtime::ConfigSource::Local => "本地",
    }
}

fn read_settings(path: &Path) -> Result<serde_json::Value, String> {
    match std::fs::read_to_string(path) {
        Ok(s) if !s.trim().is_empty() => serde_json::from_str::<serde_json::Value>(&s)
            .map_err(|e| e.to_string())
            .and_then(|v| {
                if v.is_object() {
                    Ok(v)
                } else {
                    Err("配置文件顶层必须是对象".into())
                }
            }),
        Ok(_) => Ok(serde_json::json!({})),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(serde_json::json!({})),
        Err(e) => Err(e.to_string()),
    }
}

impl McpEditor {
    fn open(source: runtime::ConfigEntry) -> Result<Self, String> {
        let settings = read_settings(&source.path)?;
        let original = settings
            .get("mcpServers")
            .cloned()
            .unwrap_or_else(|| serde_json::json!({}));
        let draft = serde_json::to_string_pretty(&original).map_err(|e| e.to_string())?;
        Ok(Self {
            target: None,
            source,
            original,
            draft,
        })
    }

    fn save(&self) -> Result<(), String> {
        use std::io::Write as _;
        let servers: serde_json::Value =
            serde_json::from_str(&self.draft).map_err(|e| e.to_string())?;
        let path = &self.source.path;
        let mut settings = read_settings(path)?;
        if settings
            .get("mcpServers")
            .cloned()
            .unwrap_or_else(|| serde_json::json!({}))
            != self.original
        {
            return Err("MCP 配置已变化，请重新打开后编辑".into());
        }
        let incoming = servers
            .get("mcpServers")
            .unwrap_or(&servers)
            .as_object()
            .ok_or("服务配置必须为 JSON 对象")?;
        let mut merged = self
            .original
            .as_object()
            .ok_or("已有 mcpServers 配置无效")?
            .clone();
        if let Some(name) = &self.target {
            merged.remove(name);
        }
        for (name, config) in incoming {
            merged.insert(name.clone(), config.clone());
        }
        settings["mcpServers"] = merged.into();
        let json = serde_json::to_string_pretty(&settings).map_err(|e| e.to_string())?;
        runtime::ConfigLoader::validate_mcp_settings(&json, &self.source)
            .map_err(|e| e.to_string())?;
        let dir = path.parent().ok_or("配置路径无效")?;
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let mut temp = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
        writeln!(temp, "{json}").map_err(|e| e.to_string())?;
        temp.persist(path).map_err(|e| e.to_string())?;
        Ok(())
    }
}

#[allow(clippy::too_many_lines)]
fn mcp_config_editor(ui: &mut egui::Ui, root: &Path, busy: bool, t: &Tokens) {
    let mut reload = false;
    let mut opened_editor: Option<McpEditor> = None;
    let mut open_error: Option<String> = None;
    ui.horizontal(|ui| {
        ui.strong("MCP Servers 管理");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.menu_button("＋ 添加", |ui| {
                for source in runtime::ConfigLoader::default_for(root).discover() {
                    if ui
                        .button(format!("手动配置 · {}", scope_label(source.source)))
                        .clicked()
                    {
                        match McpEditor::open(source) {
                            Ok(mut e) => {
                                e.draft = "{}".into();
                                opened_editor = Some(e);
                            }
                            Err(e) => {
                                open_error = Some(e);
                            }
                        }
                        ui.close();
                    }
                }
            });
            reload = crate::ui::icon_button(ui, Icon::Refresh, false, t)
                .on_hover_text("重新加载工具")
                .clicked()
                && !busy;
        });
    });

    let (mut editor, prerelease) = {
        let Ok(mut state) = mcp_ui().lock() else {
            return;
        };
        if let Some(e) = opened_editor {
            state.editor = Some(e);
        }
        if let Some(err) = open_error {
            state.output_for = None;
            state.output = err;
        }
        (state.editor.take(), state.prerelease)
    };

    let mut save_error: Option<String> = None;
    if let Some(mut active_editor) = editor.take() {
        let mut save = false;
        let mut close = false;
        egui::Modal::new(egui::Id::new("manual_mcp_config")).show(ui.ctx(), |ui| {
            ui.set_width(
                560.0_f32
                    .min(ui.ctx().content_rect().width() - 48.0)
                    .max(160.0),
            );
            ui.heading("手动配置");
            ui.label(active_editor.source.path.display().to_string());
            ui.label("粘贴服务配置 JSON，可包含 mcpServers 外层字段。");
            ui.add(
                TextEdit::multiline(&mut active_editor.draft)
                    .code_editor()
                    .desired_rows(7)
                    .desired_width(f32::INFINITY),
            );
            ui.horizontal(|ui| {
                if ui.button("插入 stdio 示例").clicked() {
                    if let Ok(mut value) = serde_json::from_str::<
                        serde_json::Map<String, serde_json::Value>,
                    >(&active_editor.draft)
                    {
                        let mut name = "my-server".to_owned();
                        while value.contains_key(&name) {
                            name.push('_');
                        }
                        value.insert(name, serde_json::json!({"command":"mcp-server","args":[]}));
                        active_editor.draft =
                            serde_json::to_string_pretty(&value).unwrap_or_default();
                    }
                }
                save = ui
                    .add_enabled(!busy, egui::Button::new("保存并加载"))
                    .clicked();
                close = ui.button("取消编辑").clicked();
            });
        });
        if save {
            match active_editor.save() {
                Ok(()) => {
                    invalidate_mcp_cache();
                    close = true;
                    reload = true;
                }
                Err(e) => {
                    save_error = Some(format!("保存失败：{e}"));
                }
            }
        }
        if !close {
            editor = Some(active_editor);
        }
    }

    if editor.is_some() || save_error.is_some() {
        if let Ok(mut state) = mcp_ui().lock() {
            if let Some(active_editor) = editor {
                state.editor = Some(active_editor);
            }
            if let Some(err) = save_error {
                state.output_for = None;
                state.output = err;
            }
        }
    }
    if reload {
        start_mcp_task(
            root.to_owned(),
            prerelease,
            McpAction::Reload,
            None,
            ui.ctx().clone(),
        );
    }
}

#[cfg(test)]
#[test]
fn project_mcp_editor_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let loader = runtime::ConfigLoader::default_for(dir.path());
    let entry = loader
        .discover()
        .into_iter()
        .find(|e| e.source == runtime::ConfigSource::Project)
        .unwrap();
    std::fs::create_dir_all(entry.path.parent().unwrap()).unwrap();
    std::fs::write(&entry.path, r#"{"unrelated":42}"#).unwrap();
    let mut editor = McpEditor::open(entry.clone()).unwrap();
    editor.draft = r#"{"sample":{"command":"fixture","args":["--stdio"]}}"#.into();
    editor.save().unwrap();
    let saved = read_settings(&entry.path).unwrap();
    assert_eq!(saved["unrelated"], 42);
    assert_eq!(saved["mcpServers"]["sample"]["command"], "fixture");
    let path = entry.path.clone();
    let mut editor = McpEditor::open(entry).unwrap();
    editor.draft = r#"{"sample":{"command":false}}"#.into();
    assert!(editor.save().is_err());
    assert_eq!(read_settings(&path).unwrap(), saved);
}

#[derive(Clone)]
struct McpEntry {
    name: String,
    detail: String,
    disabled: bool,
    file: PathBuf,
    scope: &'static str,
}

fn scan_mcp_servers(root: &Path) -> Vec<McpEntry> {
    let mut entries: Vec<McpEntry> = Vec::new();
    for source in runtime::ConfigLoader::default_for(root).discover() {
        let scope = scope_label(source.source);
        let path = source.path;
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
            continue;
        };
        let Some(servers) = value.get("mcpServers").and_then(|value| value.as_object()) else {
            continue;
        };
        for (name, config) in servers {
            let entry = McpEntry {
                name: name.clone(),
                detail: describe_mcp_config(config),
                disabled: config
                    .get("disabled")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false),
                file: path.clone(),
                scope,
            };
            if let Some(existing) = entries.iter_mut().find(|existing| &existing.name == name) {
                *existing = entry;
            } else {
                entries.push(entry);
            }
        }
    }
    entries
}

fn describe_mcp_config(config: &serde_json::Value) -> String {
    if let Some(url) = config.get("url").and_then(|value| value.as_str()) {
        return url.to_string();
    }
    let command = config
        .get("command")
        .and_then(|value| value.as_str())
        .unwrap_or("?");
    let args = config
        .get("args")
        .and_then(|value| value.as_array())
        .map_or_else(String::new, |args| {
            args.iter()
                .filter_map(|arg| arg.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        });
    if args.is_empty() {
        command.to_string()
    } else {
        format!("{command} {args}")
    }
}

fn set_server_disabled(file: &Path, name: &str, disabled: bool) -> Result<(), String> {
    let text = std::fs::read_to_string(file)
        .map_err(|error| format!("读取 {} 失败: {error}", file.display()))?;
    let mut value = serde_json::from_str::<serde_json::Value>(&text)
        .map_err(|error| format!("解析 {} 失败: {error}", file.display()))?;
    let server = value
        .get_mut("mcpServers")
        .and_then(|value| value.as_object_mut())
        .and_then(|servers| servers.get_mut(name))
        .ok_or_else(|| format!("{} 中未找到 MCP 服务 {name}", file.display()))?;
    let object = server
        .as_object_mut()
        .ok_or_else(|| "MCP 配置格式无效".to_string())?;
    if disabled {
        object.insert("disabled".to_string(), serde_json::Value::Bool(true));
    } else {
        object.remove("disabled");
    }
    let pretty = serde_json::to_string_pretty(&value).map_err(|error| error.to_string())?;
    let parent = file
        .parent()
        .ok_or_else(|| format!("无法定位 {} 的目录", file.display()))?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)
        .map_err(|error| format!("写入 {} 失败: {error}", file.display()))?;
    std::io::Write::write_all(&mut temp, format!("{pretty}\n").as_bytes())
        .map_err(|error| format!("写入 {} 失败: {error}", file.display()))?;
    temp.as_file()
        .sync_all()
        .map_err(|error| format!("落盘 {} 失败: {error}", file.display()))?;
    temp.persist(file)
        .map_err(|error| format!("保存 {} 失败: {error}", file.display()))?;
    Ok(())
}

fn toy_cli() -> PathBuf {
    let name = if cfg!(windows) { "toy.exe" } else { "toy" };
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(name)))
        .filter(|path| path.is_file())
        .unwrap_or_else(|| PathBuf::from(name))
}

#[derive(Clone, Copy)]
enum McpAction {
    Reload,
    Status,
    Update,
}

fn start_mcp_task(
    root: PathBuf,
    prerelease: bool,
    action: McpAction,
    output_for: Option<String>,
    repaint: egui::Context,
) {
    {
        let Ok(mut state) = mcp_ui().lock() else {
            return;
        };
        if state.busy {
            return;
        }
        state.busy = true;
        state.output_for = output_for;
        state.output = match action {
            McpAction::Reload => "正在重新加载 MCP 工具…".to_string(),
            McpAction::Status => "正在检查 AOCI 状态…".to_string(),
            McpAction::Update => "正在下载并更新 AOCI…".to_string(),
        };
    }

    std::thread::spawn(move || {
        let mut text = String::new();
        if !matches!(action, McpAction::Reload) {
            let mut args = vec![
                "aoci".to_string(),
                if matches!(action, McpAction::Update) {
                    "update"
                } else {
                    "status"
                }
                .to_string(),
            ];
            if prerelease {
                args.push("--prerelease".to_string());
            }
            let mut command = Command::new(toy_cli());
            command.args(&args).current_dir(&root);
            runtime::hide_console_window(&mut command);
            text = match command.output() {
                Ok(result) => {
                    let mut text = String::from_utf8_lossy(&result.stdout).into_owned();
                    text.push_str(&String::from_utf8_lossy(&result.stderr));
                    if text.trim().is_empty() {
                        format!("toy aoci 退出码: {:?}", result.status.code())
                    } else {
                        text
                    }
                }
                Err(error) => format!("无法运行 toy aoci: {error}"),
            };
        }
        match tools::mcp_host::refresh(&root) {
            Ok(count) => {
                let _ = writeln!(text, "\n已重新加载 {count} 个 MCP 工具");
            }
            Err(error) => {
                let _ = write!(text, "\n重新加载 MCP 失败: {error}");
            }
        }
        if let Ok(mut state) = mcp_ui().lock() {
            state.busy = false;
            state.output = text;
            state.cached_entries = None;
            state.cached_snapshot = None;
        }
        repaint.request_repaint();
    });
}

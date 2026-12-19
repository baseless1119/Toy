use eframe::egui::{
    self, Align, Color32, CornerRadius, CursorIcon, FontId, Layout, Margin, Rect, RichText, Sense,
    Stroke, StrokeKind, TextEdit, Vec2,
};

use std::collections::{BTreeSet, HashMap};
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::app::ToyApp;
use crate::settings::{ApiProtocol, EndpointKind, ThemeMode, TokenKind, ToolTier, PRESETS};
use crate::theme::{self, Tokens};
use crate::ui::icon_button;
use crate::ui::icons::{self, Icon};

const SECTIONS: &[(&str, Icon)] = &[
    ("接口", Icon::Plug),
    ("上下文与回复", Icon::Sparkle),
    ("设定", Icon::Edit),
    ("外观", Icon::Sun),
    ("工具", Icon::Wrench),
    ("MCP", Icon::Branch),
    ("关于", Icon::Info),
];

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

#[allow(clippy::too_many_lines)]
pub fn show(app: &mut ToyApp, ui: &mut egui::Ui) {
    let ctx = &ui.ctx().clone();
    let t = theme::tokens(app.draft.theme);
    let mut save = false;
    let mut cancel = false;

    egui::Panel::top("settings_header")
        .frame(egui::Frame::new().fill(t.bg_app).inner_margin(Margin {
            left: 18,
            right: 18,
            top: 10,
            bottom: 10,
        }))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                if icon_button(ui, Icon::ArrowLeft, false, &t)
                    .on_hover_text("返回")
                    .clicked()
                {
                    cancel = true;
                }
                ui.add_space(4.0);
                ui.label(RichText::new("设置").size(17.0).color(t.text));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if crate::ui::filled_button(ui, "保存", Vec2::new(72.0, 30.0), &t).clicked() {
                        save = true;
                    }
                    if crate::ui::ghost_button(ui, "取消", true, &t).clicked() {
                        cancel = true;
                    }
                });
            });
            let rect = ui.max_rect();
            ui.painter().hline(
                (rect.left() - 18.0)..=(rect.right() + 18.0),
                rect.bottom() + 9.5,
                Stroke::new(1.0_f32, t.border),
            );
        });

    egui::Panel::left("settings_nav")
        .exact_size(214.0)
        .resizable(false)
        .frame(egui::Frame::new().fill(t.bg_sidebar).inner_margin(Margin {
            left: 12,
            right: 12,
            top: 14,
            bottom: 12,
        }))
        .show(ui, |ui| {
            ui.add_space(4.0);
            ui.label(
                RichText::new("偏好设置")
                    .size(theme::TEXT_SMALL)
                    .color(t.text_faint),
            );
            ui.add_space(8.0);
            for (index, (label, icon)) in SECTIONS.iter().enumerate() {
                if nav_item(app, ui, index, label, *icon, &t) {
                    app.settings_section = index;
                }
            }
            let rect = ui.max_rect();
            ui.painter().vline(
                rect.right() + 11.5,
                rect.y_range(),
                Stroke::new(1.0_f32, t.border),
            );
        });

    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(t.bg_app))
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("settings_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    egui::Frame::new()
                        .inner_margin(Margin::symmetric(24, 0))
                        .show(ui, |ui| {
                            ui.set_max_width(ui.available_width().min(1200.0));
                            ui.add_space(26.0);
                            if let Some(error) = app.settings_error.clone() {
                                egui::Frame::new()
                                    .fill(t.danger_soft)
                                    .stroke(Stroke::new(1.0_f32, t.danger))
                                    .corner_radius(CornerRadius::same(8))
                                    .inner_margin(Margin::symmetric(10, 7))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new(error)
                                                .size(theme::TEXT_SMALL)
                                                .color(t.danger),
                                        );
                                    });
                                ui.add_space(12.0);
                            }
                            section(app, ui, &t);
                            ui.add_space(40.0);
                        });
                });
        });

    if cancel {
        app.leave_settings(ctx);
    }
    if app.confirm_leave_settings {
        egui::Modal::new(egui::Id::new("unsaved_settings")).show(ctx, |ui| {
            ui.heading("设置尚未保存");
            ui.label("是否保存修改后返回？");
            ui.horizontal(|ui| {
                if ui.button("继续编辑").clicked() {
                    app.confirm_leave_settings = false;
                }
                if ui.button("放弃修改").clicked() {
                    app.discard_settings(ctx);
                }
                if ui.button("保存并返回").clicked() {
                    app.confirm_leave_settings = false;
                    save = true;
                }
            });
        });
    }
    if save {
        let validate_api =
            app.settings_section == 0 || api_fields_changed(&app.settings, &app.draft);
        let transport_err = if validate_api {
            crate::client::validate_transport(&app.draft).err()
        } else {
            None
        };
        if validate_api && app.draft.token.trim().is_empty() {
            app.settings_error = Some("Token 不能为空".to_string());
        } else if validate_api && app.draft.model.trim().is_empty() {
            app.settings_error = Some("模型不能为空".to_string());
        } else if let Some(error) = transport_err {
            app.settings_error = Some(error);
        } else {
            sync_selected_preset(app);
            match app.draft.save() {
                Ok(()) => {
                    app.settings = app.draft.clone();
                    theme::apply(ctx, app.settings.theme);
                    app.settings_open = false;
                    app.settings_error = None;
                    app.status = "设置已保存".to_string();
                    app.error = None;
                }
                Err(error) => app.settings_error = Some(format!("保存失败: {error}")),
            }
        }
    }
}

fn api_fields_changed(a: &crate::settings::Settings, b: &crate::settings::Settings) -> bool {
    a.base_url != b.base_url
        || a.token != b.token
        || a.token_kind != b.token_kind
        || a.model != b.model
        || a.protocol != b.protocol
        || a.user_agent != b.user_agent
        || a.accept_invalid_certs != b.accept_invalid_certs
        || a.ca_cert_path != b.ca_cert_path
        || a.no_proxy != b.no_proxy
        || a.endpoint_kind != b.endpoint_kind
        || a.client_id != b.client_id
        || a.custom_presets != b.custom_presets
        || a.hidden_presets != b.hidden_presets
        || a.active_endpoint != b.active_endpoint
}

fn nav_item(
    app: &ToyApp,
    ui: &mut egui::Ui,
    index: usize,
    label: &str,
    icon: Icon,
    t: &Tokens,
) -> bool {
    let selected = app.settings_section == index;
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 38.0), Sense::click());
    if selected {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(8), t.accent);
    } else if response.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(8), t.bg_elevated);
    }
    let color = if selected {
        Color32::WHITE
    } else if response.hovered() {
        t.text
    } else {
        t.text_dim
    };
    icons::paint(
        ui.painter(),
        Rect::from_center_size(
            egui::pos2(rect.left() + 22.0, rect.center().y),
            Vec2::splat(15.0),
        ),
        icon,
        color,
        1.5,
    );
    ui.painter().text(
        egui::pos2(rect.left() + 42.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        FontId::proportional(theme::TEXT_UI),
        color,
    );
    response.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

fn section(app: &mut ToyApp, ui: &mut egui::Ui, t: &Tokens) {
    match app.settings_section {
        0 => api_section(app, ui, t),
        1 => model_section(app, ui, t),
        2 => files_section(app, ui, t),
        3 => appearance_section(app, ui, t),
        4 => tools_section(app, ui, t),
        5 => mcp_section(app, ui, t),
        _ => about_section(app, ui, t),
    }
}

fn heading(ui: &mut egui::Ui, title: &str, subtitle: &str, t: &Tokens) {
    ui.label(RichText::new(title).size(20.0).color(t.text));
    ui.add_space(6.0);
    ui.label(
        RichText::new(subtitle)
            .size(theme::TEXT_UI)
            .color(t.text_dim),
    );
    ui.add_space(18.0);
}

fn card(ui: &mut egui::Ui, t: &Tokens, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(t.bg_panel)
        .stroke(Stroke::new(1.0_f32, t.border))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(18, 16))
        .show(ui, add);
}

fn label(ui: &mut egui::Ui, text: &str, t: &Tokens) {
    ui.label(
        RichText::new(text)
            .size(theme::TEXT_SMALL)
            .color(t.text_dim),
    );
}

fn help(ui: &mut egui::Ui, text: &str, t: &Tokens) {
    ui.label(
        RichText::new(text)
            .size(theme::TEXT_SMALL)
            .color(t.text_faint),
    );
}

/// 把当前接口参数写回选中的自定义预设，切换预设或保存前调用。
fn sync_selected_preset(app: &mut ToyApp) {
    let base_url = app.draft.base_url.clone();
    let model = app.draft.model.clone();
    let token = app.draft.token.clone();
    let token_kind = app.draft.token_kind;
    let accept_invalid_certs = app.draft.accept_invalid_certs;
    let protocol = app.draft.protocol;
    let user_agent = app.draft.user_agent.clone();
    let ca_cert_path = app.draft.ca_cert_path.clone();
    let no_proxy = app.draft.no_proxy;
    let endpoint_kind = app.draft.endpoint_kind;
    let client_id = app.draft.client_id.clone();
    if let Some(preset) = PRESETS.get(app.preset_index) {
        app.draft.active_endpoint = preset.name.into();
        if model != preset.model && !model.trim().is_empty() {
            let ids = app
                .draft
                .builtin_models
                .entry(preset.name.into())
                .or_default();
            if !ids.lines().any(|id| id.trim() == model.trim()) {
                if !ids.is_empty() {
                    ids.push('\n');
                }
                ids.push_str(model.trim());
            }
        }
    }
    if let Some(index) = app.preset_index.checked_sub(PRESETS.len()) {
        if let Some(preset) = app.draft.custom_presets.get_mut(index) {
            app.draft.active_endpoint = preset.name.clone();
            preset.base_url = base_url;
            preset.model = model;
            preset.token = token;
            preset.token_kind = token_kind;
            preset.accept_invalid_certs = accept_invalid_certs;
            preset.protocol = protocol;
            preset.user_agent = user_agent;
            preset.ca_cert_path = ca_cert_path;
            preset.no_proxy = no_proxy;
            preset.endpoint_kind = endpoint_kind;
            preset.client_id = client_id;
        }
    }
}

fn preset_chip(ui: &mut egui::Ui, label: &str, selected: bool, t: &Tokens) -> bool {
    ui.add(
        egui::Button::new(
            RichText::new(label)
                .size(theme::TEXT_SMALL)
                .color(if selected { t.accent } else { t.text_dim }),
        )
        .fill(if selected {
            t.accent_soft
        } else {
            t.bg_elevated
        })
        .stroke(Stroke::new(
            1.0_f32,
            if selected { t.accent } else { t.border },
        ))
        .corner_radius(CornerRadius::same(8))
        .min_size(Vec2::new(0.0, 30.0)),
    )
    .clicked()
}

fn text_input(ui: &mut egui::Ui, value: &mut String, hint: &str, t: &Tokens) {
    text_input_width(ui, value, hint, f32::INFINITY, t);
}

/// 接口字段统一宽度：右侧预留按钮位置，保证几个输入框等宽。
fn field_width(ui: &egui::Ui) -> f32 {
    (ui.available_width() - 38.0).max(120.0)
}

fn text_input_width(ui: &mut egui::Ui, value: &mut String, hint: &str, width: f32, t: &Tokens) {
    ui.add(
        TextEdit::singleline(value)
            .desired_width(width)
            .margin(Margin::symmetric(10, 7))
            .hint_text(
                RichText::new(hint)
                    .size(theme::TEXT_SMALL)
                    .color(t.text_faint),
            ),
    );
}

#[allow(clippy::too_many_lines)]
fn api_section(app: &mut ToyApp, ui: &mut egui::Ui, t: &Tokens) {
    heading(
        ui,
        "接口",
        "配置 OpenAI / Anthropic 兼容接口。选择预设可以快速填入常用服务，自定义预设可命名保存多套配置。",
        t,
    );
    if ui.available_width() >= 760.0 {
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(200.0);
                label(ui, "服务预设", t);
                preset_list(app, ui, t);
            });
            ui.add_space(12.0);
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                preset_details(app, ui, t);
            });
        });
    } else {
        let selected = PRESETS
            .get(app.preset_index)
            .map(|p| p.name.to_string())
            .or_else(|| {
                app.preset_index
                    .checked_sub(PRESETS.len())
                    .and_then(|i| app.draft.custom_presets.get(i))
                    .map(|p| p.name.clone())
            })
            .unwrap_or_else(|| "选择服务预设".into());
        egui::ComboBox::from_id_salt("api_preset")
            .selected_text(selected)
            .show_ui(ui, |ui| preset_list(app, ui, t));
        preset_details(app, ui, t);
    }
}

enum PresetListAction {
    Builtin(usize),
    Custom(usize),
    CreateNew,
    RestoreHidden,
}

fn preset_list(app: &mut ToyApp, ui: &mut egui::Ui, t: &Tokens) {
    let mut action = None;
    for (index, preset) in PRESETS.iter().enumerate() {
        if app.draft.preset_removed(preset.name) {
            continue;
        }
        if preset_chip(ui, preset.name, app.preset_index == index, t) {
            action = Some(PresetListAction::Builtin(index));
        }
    }
    for (offset, preset) in app.draft.custom_presets.iter().enumerate() {
        let index = PRESETS.len() + offset;
        let name = if preset.name.trim().is_empty() {
            "未命名"
        } else {
            preset.name.trim()
        };
        if preset_chip(ui, name, app.preset_index == index, t) {
            action = Some(PresetListAction::Custom(offset));
        }
    }
    if preset_chip(ui, "＋ 新建预设", false, t) {
        action = Some(PresetListAction::CreateNew);
    }
    if !app.draft.hidden_presets.is_empty() {
        ui.add_space(6.0);
        if crate::ui::ghost_button(ui, "恢复已隐藏的内置预设", true, t).clicked() {
            action = Some(PresetListAction::RestoreHidden);
        }
    }
    match action {
        Some(PresetListAction::Builtin(index)) => {
            sync_selected_preset(app);
            app.preset_index = index;
            app.draft.apply_builtin_preset(&PRESETS[index]);
        }
        Some(PresetListAction::Custom(offset)) => {
            sync_selected_preset(app);
            app.preset_index = PRESETS.len() + offset;
            if let Some(preset) = app.draft.custom_presets.get(offset).cloned() {
                app.draft.apply_custom_preset(&preset);
            }
        }
        Some(PresetListAction::CreateNew) => {
            sync_selected_preset(app);
            let count = app.draft.custom_presets.len() + 1;
            app.draft
                .custom_presets
                .push(crate::settings::CustomPreset {
                    name: format!("自定义 {count}"),
                    additional_models: String::new(),
                    base_url: app.draft.base_url.clone(),
                    model: app.draft.model.clone(),
                    token: app.draft.token.clone(),
                    token_kind: app.draft.token_kind,
                    accept_invalid_certs: app.draft.accept_invalid_certs,
                    protocol: app.draft.protocol,
                    user_agent: app.draft.user_agent.clone(),
                    ca_cert_path: app.draft.ca_cert_path.clone(),
                    no_proxy: app.draft.no_proxy,
                    endpoint_kind: app.draft.endpoint_kind,
                    client_id: app.draft.client_id.clone(),
                });
            app.preset_index = PRESETS.len() + count - 1;
        }
        Some(PresetListAction::RestoreHidden) => {
            app.draft.hidden_presets.clear();
        }
        None => {}
    }
}

#[derive(Clone)]
enum ConnectionTestState {
    Running(std::sync::Arc<Mutex<Option<Result<String, String>>>>),
    Done(Result<String, String>),
}

fn connection_test_bar(app: &ToyApp, ui: &mut egui::Ui, t: &Tokens) {
    let id = egui::Id::new("api_connection_test_state");
    let mut state = ui.ctx().data(|d| d.get_temp::<ConnectionTestState>(id));
    let completed = match &state {
        Some(ConnectionTestState::Running(slot)) => {
            slot.lock().ok().and_then(|guard| guard.clone())
        }
        _ => None,
    };
    if let Some(result) = completed {
        let done = ConnectionTestState::Done(result);
        ui.ctx().data_mut(|d| d.insert_temp(id, done.clone()));
        state = Some(done);
    }
    ui.horizontal_wrapped(|ui| {
        let running = matches!(state, Some(ConnectionTestState::Running(_)));
        if ui
            .add_enabled(
                !running,
                egui::Button::new(
                    RichText::new(if running {
                        "测试中…"
                    } else {
                        "测试连接"
                    })
                    .size(theme::TEXT_SMALL)
                    .color(t.text),
                )
                .fill(t.bg_elevated)
                .stroke(Stroke::new(1.0, t.border))
                .corner_radius(CornerRadius::same(7))
                .min_size(Vec2::new(76.0, 26.0)),
            )
            .on_hover_text("使用当前填写的接口地址、Token 和模型发起只读元数据探测")
            .clicked()
        {
            if app.draft.token.trim().is_empty() {
                let err = ConnectionTestState::Done(Err("请先填写 Token".into()));
                ui.ctx().data_mut(|d| d.insert_temp(id, err.clone()));
                state = Some(err);
            } else if let Err(error) = crate::client::validate_transport(&app.draft) {
                let err = ConnectionTestState::Done(Err(error));
                ui.ctx().data_mut(|d| d.insert_temp(id, err.clone()));
                state = Some(err);
            } else {
                let slot: std::sync::Arc<Mutex<Option<Result<String, String>>>> =
                    std::sync::Arc::new(Mutex::new(None));
                let slot_bg = std::sync::Arc::clone(&slot);
                let draft = app.draft.clone();
                let repaint = ui.ctx().clone();
                std::thread::spawn(move || {
                    let result = run_connection_test(&draft);
                    if let Ok(mut guard) = slot_bg.lock() {
                        *guard = Some(result);
                    }
                    repaint.request_repaint();
                });
                let next = ConnectionTestState::Running(slot);
                ui.ctx().data_mut(|d| d.insert_temp(id, next.clone()));
                state = Some(next);
            }
        }
        match &state {
            Some(ConnectionTestState::Running(_)) => {
                ui.add(egui::Spinner::new().size(13.0).color(t.accent));
                ui.ctx().request_repaint_after(Duration::from_millis(80));
            }
            Some(ConnectionTestState::Done(Ok(message))) => {
                ui.label(
                    RichText::new(message)
                        .size(theme::TEXT_SMALL)
                        .color(t.success),
                );
            }
            Some(ConnectionTestState::Done(Err(message))) => {
                ui.label(
                    RichText::new(message)
                        .size(theme::TEXT_SMALL)
                        .color(t.danger),
                );
            }
            None => {}
        }
    });
}

fn run_connection_test(settings: &crate::settings::Settings) -> Result<String, String> {
    let client = crate::client::metadata_client(settings).map_err(|e| format!("配置无效：{e}"))?;
    let runtime =
        crate::client::shared_tokio_runtime().map_err(|e| format!("无法创建运行时：{e}"))?;
    let model = settings.model.trim();
    match runtime.block_on(client.probe_model_limits(model)) {
        Ok(api::ModelProbe::Limits(limits)) => {
            match (limits.context_window, limits.max_output_tokens) {
                (Some(ctx), Some(out)) => {
                    Ok(format!("连接成功 · 窗口 {ctx} / 回复上限 {out} tokens"))
                }
                (Some(ctx), None) => Ok(format!("连接成功 · 已识别上下文窗口 {ctx} tokens")),
                (None, Some(out)) => Ok(format!("连接成功 · 已识别回复上限 {out} tokens")),
                (None, None) => Ok(
                    "接口可达（该服务未在 /models 返回容量字段，将使用内置规格或保守预算）".into(),
                ),
            }
        }
        Ok(api::ModelProbe::UnsupportedEndpoint(status)) => Ok(format!(
            "网络与证书正常，但服务端未开放 /models 查询（HTTP {status}），暂无法验证模型与 Token"
        )),
        Err(api::ApiError::Api { status, .. }) if matches!(status.as_u16(), 401 | 403) => {
            Err(format!(
                "鉴权失败（HTTP {}），请检查 API Token 或认证方式",
                status.as_u16()
            ))
        }
        Err(error) => Err(format!("连接失败：{error}")),
    }
}

#[allow(clippy::too_many_lines)]
fn preset_details(app: &mut ToyApp, ui: &mut egui::Ui, t: &Tokens) {
    card(ui, t, |ui| {
        let width = field_width(ui);
        connection_test_bar(app, ui, t);
        if app.preset_index < PRESETS.len() {
            let name = PRESETS[app.preset_index].name;
            ui.add_space(14.0);
            let mut delete = false;
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("内置预设「{name}」"))
                        .size(theme::TEXT_SMALL)
                        .color(t.text_dim),
                );
                if crate::ui::icon_button(ui, Icon::Trash, false, t)
                    .on_hover_text("删除这个预设")
                    .clicked()
                {
                    delete = true;
                }
            });
            if delete {
                // 内置预设来自代码常量，删除即记入 gui.json 的隐藏列表，不再显示。
                app.draft.hidden_presets.push(name.to_string());
                app.preset_index = usize::MAX;
            }
        }
        if let Some(offset) = app.preset_index.checked_sub(PRESETS.len()) {
            if offset < app.draft.custom_presets.len() {
                ui.add_space(18.0);
                label(ui, "预设名称（仅用于显示）", t);
                ui.add_space(3.0);
                let mut delete = false;
                ui.horizontal(|ui| {
                    text_input_width(
                        ui,
                        &mut app.draft.custom_presets[offset].name,
                        "给这个预设起个名字",
                        width,
                        t,
                    );
                    if crate::ui::icon_button(ui, Icon::Trash, false, t)
                        .on_hover_text("删除这个预设")
                        .clicked()
                    {
                        delete = true;
                    }
                });
                help(
                    ui,
                    "名称会显示在上方预设中；Base URL、模型和 Token 会一起保存到这个预设。",
                    t,
                );
                if delete {
                    app.draft.custom_presets.remove(offset);
                    app.preset_index = usize::MAX;
                }
            }
        }
        ui.add_space(18.0);
        label(ui, "Base URL", t);
        ui.add_space(3.0);
        text_input_width(
            ui,
            &mut app.draft.base_url,
            "https://open.bigmodel.cn/api/anthropic",
            width,
            t,
        );
        ui.add_space(18.0);
        label(ui, "模型名称（请求使用的模型 ID）", t);
        text_input_width(
            ui,
            &mut app.draft.model,
            "填写服务商提供的完整模型 ID",
            width,
            t,
        );
        ui.add_space(18.0);
        let extra = if let Some(p) = PRESETS.get(app.preset_index) {
            Some(app.draft.builtin_models.entry(p.name.into()).or_default())
        } else {
            app.draft
                .custom_presets
                .get_mut(app.preset_index.saturating_sub(PRESETS.len()))
                .map(|p| &mut p.additional_models)
        };
        let mut ids = vec![app.draft.model.clone()];
        if let Some(models) = extra {
            label(ui, "其他模型 ID（每行一个）", t);
            ui.add(
                TextEdit::multiline(models)
                    .desired_width(width)
                    .desired_rows(2),
            );
            ids.extend(models.lines().map(|s| s.trim().to_owned()));
            ui.add_space(12.0);
        }
        let endpoint = PRESETS
            .get(app.preset_index)
            .map(|p| p.name.to_owned())
            .or_else(|| {
                app.draft
                    .custom_presets
                    .get(app.preset_index.saturating_sub(PRESETS.len()))
                    .map(|p| p.name.clone())
            })
            .unwrap_or_default();
        let mut seen = BTreeSet::new();
        for id in ids
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty() && seen.insert(*s))
        {
            let key = crate::settings::model_key(&endpoint, &app.draft.base_url, id);
            egui::CollapsingHeader::new(format!("{id} · 模型参数"))
                .id_salt((&key, "capacity_fields"))
                .default_open(true)
                .show(ui, |ui| {
                    let mut params = app
                        .draft
                        .model_parameters
                        .get(&key)
                        .cloned()
                        .unwrap_or_default();
                    label(ui, "展示名称", t);
                    text_input_width(ui, &mut params.display_name, id, width, t);
                    if app.draft.protocol != ApiProtocol::CodexAppServer {
                        for (title, n) in [
                            ("上下文窗口", &mut params.context),
                            ("最大输出", &mut params.output),
                        ] {
                            ui.horizontal(|ui| {
                                ui.label(title);
                                let mut value = if *n == 0 {
                                    String::new()
                                } else {
                                    n.to_string()
                                };
                                if ui
                                    .add(
                                        TextEdit::singleline(&mut value)
                                            .hint_text("自动")
                                            .desired_width(120.0),
                                    )
                                    .changed()
                                {
                                    if value.trim().is_empty() {
                                        *n = 0;
                                    } else if let Ok(tokens) = value.trim().parse::<u32>() {
                                        *n = tokens.min(100_000_000);
                                    }
                                }
                            });
                        }
                        if params.reported_context > 0 {
                            ui.label(format!(
                                "上游报错确认的上限：{} tokens",
                                params.reported_context
                            ));
                        }
                        help(ui, "单位为 token，留空使用自动预算。", t);
                    }
                    if params == crate::settings::ModelParameters::default() {
                        app.draft.model_parameters.remove(&key);
                    } else {
                        app.draft.model_parameters.insert(key.clone(), params);
                    }
                });
        }
        app.draft
            .builtin_models
            .retain(|_, models| !models.is_empty());
        label(ui, "Token", t);
        ui.add_space(3.0);
        ui.horizontal(|ui| {
            ui.add(
                TextEdit::singleline(&mut app.draft.token)
                    .password(!app.token_visible)
                    .desired_width(width)
                    .margin(Margin::symmetric(10, 7))
                    .hint_text(
                        RichText::new("API Key 或 Bearer Token")
                            .size(theme::TEXT_SMALL)
                            .color(t.text_faint),
                    ),
            );
            let (icon, hint) = if app.token_visible {
                (Icon::EyeOff, "隐藏 Token")
            } else {
                (Icon::Eye, "显示 Token")
            };
            if crate::ui::icon_button(ui, icon, false, t)
                .on_hover_text(hint)
                .clicked()
            {
                app.token_visible = !app.token_visible;
            }
        });
        ui.add_space(5.0);
        help(ui, "Token 以明文保存在 ~/.toy/gui.json。切换到其他服务时请填写对应 Token，避免将配置文件分享给他人。", t);
        ui.add_space(18.0);
        label(ui, "鉴权方式", t);
        ui.add_space(3.0);
        ui.horizontal(|ui| {
            for kind in [TokenKind::Bearer, TokenKind::ApiKey] {
                if preset_chip(ui, kind.label(), app.draft.token_kind == kind, t) {
                    app.draft.token_kind = kind;
                }
            }
        });
        ui.add_space(18.0);
        label(ui, "接口协议", t);
        ui.add_space(3.0);
        ui.horizontal(|ui| {
            for protocol in [
                ApiProtocol::Anthropic,
                ApiProtocol::OpenAi,
                ApiProtocol::CodexAppServer,
            ] {
                let name = match protocol {
                    ApiProtocol::Anthropic => "Anthropic Messages",
                    ApiProtocol::OpenAi => "OpenAI Chat",
                    ApiProtocol::CodexAppServer => "Codex 网关（实验性）",
                };
                if preset_chip(ui, name, app.draft.protocol == protocol, t) {
                    app.draft.protocol = protocol;
                }
            }
        });
        ui.add_space(5.0);
        help(
            ui,
            "Base URL 填接口根地址：Anthropic 为 {base}/v1/messages，OpenAI 为 {base}/chat/completions；实验性 Codex 为 {base}/v2/context 与 {base}/v2/turn。每轮提交整段对话指纹，网关负责增量续接、历史编辑、分支与压缩重放。",
            t,
        );
        ui.add_space(14.0);
        let mut trae_proxy = app.draft.endpoint_kind.is_trae_proxy();
        if ui
            .checkbox(
                &mut trae_proxy,
                RichText::new("Trae 反代：自动携带客户端与会话标识").size(theme::TEXT_UI),
            )
            .changed()
        {
            app.draft.endpoint_kind = if trae_proxy {
                EndpointKind::TraeProxy
            } else {
                EndpointKind::Generic
            };
        }
        help(
            ui,
            "本机或云端 Trae 反代会按 metadata 中的用户与会话标识隔离记忆；其它接口保持原样，不发送 metadata。",
            t,
        );
        if trae_proxy {
            ui.add_space(10.0);
            label(ui, "客户端标识", t);
            ui.add_space(3.0);
            text_input_width(ui, &mut app.draft.client_id, "留空使用系统用户名", width, t);
            help(
                ui,
                "同一标识共用一份记忆；不同设备或客户端填写不同值即可隔离。",
                t,
            );
        }
        ui.add_space(14.0);
        ui.collapsing("网络与高级设置", |ui| {
            label(ui, "User-Agent", t);
            ui.add_space(3.0);
            text_input_width(
                ui,
                &mut app.draft.user_agent,
                "留空使用默认；部分中转站需要填 OpenCode/1.0.0 之类的客户端标识",
                width,
                t,
            );
            ui.add_space(4.0);
            help(
                ui,
                "OpenAI／Codex 网关协议生效；服务端按 UA 白名单拦截时可在此指定。",
                t,
            );
            network_settings(app, ui, width, t);
        });
    });
}

fn network_settings(app: &mut ToyApp, ui: &mut egui::Ui, width: f32, t: &Tokens) {
    ui.add_space(14.0);
    label(ui, "CA 证书文件路径", t);
    ui.add_space(3.0);
    text_input_width(
        ui,
        &mut app.draft.ca_cert_path,
        "本机 PEM 文件的绝对路径；留空兼容 TOY_CA_CERT",
        width,
        t,
    );
    help(
        ui,
        "信任自签名网关时填写 CA 文件，不需要安装系统证书；文件错误会阻止保存和连接，不会降级。",
        t,
    );
    ui.add_space(10.0);
    ui.checkbox(
        &mut app.draft.no_proxy,
        RichText::new("此接口直连（不使用代理）").size(theme::TEXT_UI),
    );
    help(
        ui,
        "局域网网关可开启；只影响模型 API，不修改系统或工具代理。关闭则沿用原有环境／系统代理。",
        t,
    );
    ui.add_space(10.0);
    ui.checkbox(
        &mut app.draft.accept_invalid_certs,
        RichText::new("跳过 TLS 证书校验（不安全，不推荐）").size(theme::TEXT_UI),
    );
    help(ui, "使用 CA 时必须关闭此项，保留证书链和主机名校验。显式 CA 路径优先于环境变量；这些设置随自定义预设保存。", t);
    ui.add_space(4.0);
}

fn model_section(app: &mut ToyApp, ui: &mut egui::Ui, t: &Tokens) {
    heading(ui, "上下文与回复", "查看当前模型的容量和回复预算。", t);
    card(ui, t, |ui| {
        label(ui, &app.draft.model, t);
        ui.add_space(12.0);
        label(ui, "上下文容量 · 自动识别", t);
        ui.add_space(5.0);
        let capacity = app.context_discovery.capacity(&app.draft);
        if app.context_discovery.is_querying(&app.draft) {
            help(ui, "正在后台查询当前接口…", t);
        }
        ui.label(
            RichText::new(capacity.description())
                .size(theme::TEXT_UI)
                .color(t.text),
        );
        help(
            ui,
            "保存接口或切换模型后自动查询；接口未提供容量时匹配公开规格，无需填写。",
            t,
        );
        ui.add_space(12.0);
        if app.draft.protocol == crate::settings::ApiProtocol::CodexAppServer {
            label(ui, "上下文与回复预算由 Codex 管理", t);
            help(ui, "Toy 不按本地估算阈值提前压缩；实际模型、推理配置与自动压缩由远端 Codex 决定。接口未返回容量时保持未知。", t);
        } else {
            label(ui, "回复预算与压缩阈值 · 自动", t);
            ui.add_space(5.0);
            ui.label(
                RichText::new(format!(
                    "单次回复最多 {} tokens · 历史约 {} tokens 时压缩",
                    app.context_discovery.output_tokens(&app.draft),
                    app.context_discovery.compact_tokens(&app.draft),
                ))
                .size(theme::TEXT_UI)
                .color(t.text),
            );
            help(ui, "优先采用接口限制，其次采用已知模型规格；预留回复、系统提示词和工具空间后保留 15% 余量。旧配置中的固定 token 数不再生效；未知模型使用保守预算。", t);
        }
        ui.add_space(12.0);
        if ui
            .checkbox(
                &mut app.draft.show_thinking,
                RichText::new("显示思考过程").size(theme::TEXT_UI),
            )
            .changed()
        {
            app.settings.show_thinking = app.draft.show_thinking;
            let _ = app.settings.save();
        }
        help(
            ui,
            "开启后，模型返回的思考内容会以折叠面板展示（即时生效）。",
            t,
        );
    });
}

/// 注入词与助手设定：直接编辑那几个 md 文件，路径保持现有规则不变。
fn files_section(app: &mut ToyApp, ui: &mut egui::Ui, t: &Tokens) {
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
    root: &std::path::Path,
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

fn appearance_section(app: &mut ToyApp, ui: &mut egui::Ui, t: &Tokens) {
    heading(ui, "外观", "选择界面主题，修改会立即预览。", t);
    card(ui, t, |ui| {
        ui.horizontal(|ui| {
            let mut chosen = None;
            if theme_card(ui, ThemeMode::Dark, app.draft.theme, t) {
                chosen = Some(ThemeMode::Dark);
            }
            ui.add_space(10.0);
            if theme_card(ui, ThemeMode::Light, app.draft.theme, t) {
                chosen = Some(ThemeMode::Light);
            }
            if let Some(mode) = chosen {
                app.draft.theme = mode;
                app.settings.theme = mode;
                theme::apply(ui.ctx(), mode);
                let _ = app.settings.save();
            }
        });
        ui.add_space(14.0);
        label(ui, "主题", t);
        ui.add_space(3.0);
        help(
            ui,
            "深色主题适合长时间对话，浅色主题在强光环境下更清晰。切换后立即生效并自动保存。",
            t,
        );
        ui.add_space(14.0);
        label(ui, "发送快捷键", t);
        ui.add_space(5.0);
        ui.horizontal(|ui| {
            let mut changed = false;
            if ui
                .selectable_label(
                    !app.draft.send_with_ctrl_enter,
                    "Enter 发送 · Shift+Enter 换行",
                )
                .clicked()
            {
                app.draft.send_with_ctrl_enter = false;
                changed = true;
            }
            if ui
                .selectable_label(
                    app.draft.send_with_ctrl_enter,
                    "Ctrl+Enter 发送 · Enter 换行",
                )
                .clicked()
            {
                app.draft.send_with_ctrl_enter = true;
                changed = true;
            }
            if changed {
                app.settings.send_with_ctrl_enter = app.draft.send_with_ctrl_enter;
                let _ = app.settings.save();
            }
        });
        help(
            ui,
            "经常输入多行代码或长段中文时，推荐切换到 Ctrl+Enter 发送以避免误触（即时生效）。",
            t,
        );
        if let Some(path) = app.font_path.clone() {
            ui.add_space(10.0);
            label(ui, "中文字体", t);
            ui.add_space(3.0);
            help(ui, &path, t);
        } else if let Some(warning) = &app.font_warning {
            ui.add_space(10.0);
            ui.label(
                RichText::new(warning)
                    .size(theme::TEXT_SMALL)
                    .color(t.warning),
            );
        }
    });
}

#[allow(clippy::too_many_lines, clippy::cast_precision_loss)]
fn theme_card(ui: &mut egui::Ui, mode: ThemeMode, current: ThemeMode, layout: &Tokens) -> bool {
    let preview = theme::tokens(mode);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(228.0, 128.0), Sense::click());
    let selected = mode == current;
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(10), preview.bg_app);
    painter.rect_stroke(
        rect,
        CornerRadius::same(10),
        Stroke::new(
            if selected { 2.0_f32 } else { 1.0_f32 },
            if selected {
                layout.accent
            } else {
                layout.border
            },
        ),
        StrokeKind::Inside,
    );

    let sidebar = Rect::from_min_max(
        rect.min + Vec2::splat(2.0),
        egui::pos2(rect.left() + 46.0, rect.bottom() - 2.0),
    );
    painter.rect_filled(sidebar, CornerRadius::same(8), preview.bg_sidebar);
    painter.rect_filled(
        Rect::from_min_size(
            egui::pos2(sidebar.left() + 8.0, sidebar.top() + 10.0),
            Vec2::new(20.0, 8.0),
        ),
        CornerRadius::same(3),
        preview.accent,
    );
    for index in 0..4 {
        painter.rect_filled(
            Rect::from_min_size(
                egui::pos2(
                    sidebar.left() + 8.0,
                    sidebar.top() + 28.0 + index as f32 * 12.0,
                ),
                Vec2::new(26.0, 5.0),
            ),
            CornerRadius::same(2),
            preview.border_strong,
        );
    }

    let content = Rect::from_min_max(
        egui::pos2(rect.left() + 54.0, rect.top() + 10.0),
        egui::pos2(rect.right() - 10.0, rect.top() + 34.0),
    );
    painter.rect_filled(content, CornerRadius::same(5), preview.user_bubble);
    painter.rect_filled(
        Rect::from_min_size(
            egui::pos2(rect.left() + 54.0, rect.top() + 42.0),
            Vec2::new(120.0, 5.0),
        ),
        CornerRadius::same(2),
        preview.text_dim,
    );
    painter.rect_filled(
        Rect::from_min_size(
            egui::pos2(rect.left() + 54.0, rect.top() + 52.0),
            Vec2::new(150.0, 5.0),
        ),
        CornerRadius::same(2),
        preview.border_strong,
    );
    painter.rect_filled(
        Rect::from_min_size(
            egui::pos2(rect.left() + 54.0, rect.top() + 62.0),
            Vec2::new(90.0, 5.0),
        ),
        CornerRadius::same(2),
        preview.border_strong,
    );

    let input = Rect::from_min_max(
        egui::pos2(rect.left() + 54.0, rect.bottom() - 38.0),
        egui::pos2(rect.right() - 10.0, rect.bottom() - 12.0),
    );
    painter.rect_filled(input, CornerRadius::same(6), preview.bg_panel);
    painter.rect_stroke(
        input,
        CornerRadius::same(6),
        Stroke::new(1.0_f32, preview.border),
        StrokeKind::Inside,
    );

    if selected {
        let badge = Rect::from_center_size(
            egui::pos2(rect.right() - 16.0, rect.top() + 16.0),
            Vec2::splat(18.0),
        );
        painter.circle_filled(badge.center(), 9.0, layout.accent);
        icons::paint(
            painter,
            Rect::from_center_size(badge.center(), Vec2::splat(11.0)),
            Icon::Check,
            Color32::WHITE,
            1.6,
        );
    }

    ui.add_space(6.0);
    ui.label(
        RichText::new(mode.label())
            .size(theme::TEXT_SMALL)
            .color(if selected {
                layout.accent
            } else {
                layout.text_dim
            }),
    );
    response.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

fn tools_section(app: &mut ToyApp, ui: &mut egui::Ui, t: &Tokens) {
    heading(ui, "工具", "控制模型可调用的工具范围与验证命令。", t);
    card(ui, t, |ui| {
        ui.horizontal(|ui| {
            if tier_card(
                ui,
                "核心工具",
                "读写文件、搜索、执行命令与计划；红队模式加入子任务委派",
                app.draft.tool_tier == ToolTier::Core,
                t,
            ) {
                app.draft.tool_tier = ToolTier::Core;
            }
            ui.add_space(10.0);
            if tier_card(
                ui,
                "全部工具",
                &format!(
                    "{} 个工具，包含计划与子任务等",
                    tools::mvp_tool_specs().len()
                ),
                app.draft.tool_tier == ToolTier::All,
                t,
            ) {
                app.draft.tool_tier = ToolTier::All;
            }
        });
        ui.add_space(16.0);
        if tier_card(
            ui,
            "无工具",
            "仅对话，适用于不接受工具参数的模型",
            app.draft.tool_tier == ToolTier::None,
            t,
        ) {
            app.draft.tool_tier = ToolTier::None;
        }
        ui.add_space(16.0);
        label(ui, "验证命令", t);
        ui.add_space(5.0);
        text_input(ui, &mut app.draft.verify_command, "例如 cargo check", t);
        ui.add_space(5.0);
        help(ui, "设置后，模型完成修改时会自动运行该命令检查结果。", t);
    });
}

fn mcp_section(app: &mut ToyApp, ui: &mut egui::Ui, t: &Tokens) {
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
            let colors=[Color32::from_rgb(127,185,251),Color32::from_rgb(229,179,94),Color32::from_rgb(208,154,228)];
            let badge=colors[entry.name.bytes().map(usize::from).sum::<usize>()%colors.len()];
            let (rect,_)=ui.allocate_exact_size(Vec2::splat(30.0),Sense::hover());
            ui.painter().rect_filled(rect,5,badge);
            ui.painter().text(rect.center(),egui::Align2::CENTER_CENTER,entry.name.chars().next().unwrap_or('?').to_uppercase().to_string(),FontId::proportional(17.0),Color32::from_gray(25));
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
            if !entry.disabled && !server_tools.is_empty(){let (rect,_)=ui.allocate_exact_size(Vec2::splat(14.0),Sense::hover());icons::paint(ui.painter(),rect,Icon::Check,t.success,1.5);}
            else if !entry.disabled && snapshot.is_some(){ui.label(RichText::new("未发现工具").small().color(t.warning));}
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if switch(ui, &mut enabled).changed() {
                    toggle = Some(enabled);
                }
                ui.menu_button("⚙",|ui|{
                    if ui.button("编辑配置").clicked(){
                        if let Some(source)=runtime::ConfigLoader::default_for(root).discover().into_iter().find(|s|s.path==entry.file){
                            if let Ok(mut state)=mcp_ui().lock(){match McpEditor::open(source){
                                Ok(mut editor)=>{editor.draft=serde_json::to_string_pretty(&serde_json::json!({entry.name.clone():editor.original[&entry.name]})).unwrap_or_default();editor.target=Some(entry.name.clone());state.editor=Some(editor);}
                                Err(e)=>{state.output_for=None;state.output=e;}
                            }}
                        }
                        ui.close();
                    }
                    if ui.add_enabled(!busy,egui::Button::new("重新加载工具")).clicked(){start_mcp_task(root.to_owned(),prerelease,McpAction::Reload,Some(entry.name.clone()),ui.ctx().clone());ui.close();}
                    ui.menu_button(RichText::new("删除").color(t.danger),|ui|{
                        if ui.button("确认移除此配置").clicked(){
                            let result=runtime::ConfigLoader::default_for(root).discover().into_iter().find(|s|s.path==entry.file).ok_or_else(||"找不到配置文件".to_string()).and_then(McpEditor::open).and_then(|mut e|{e.target=Some(entry.name.clone());e.draft="{}".into();e.save()});
                            match result {Ok(())=>{invalidate_mcp_cache();start_mcp_task(root.to_owned(),prerelease,McpAction::Reload,None,ui.ctx().clone());},Err(e)=>if let Ok(mut state)=mcp_ui().lock(){state.output_for=None;state.output=e;}}
                            ui.close();
                        }
                    });
                }).response.on_hover_text(format!("管理{}配置",entry.scope));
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
        use std::io::Write;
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
    let mut editor = McpEditor::open(entry.clone()).unwrap();
    editor.draft = r#"{"sample":{"command":false}}"#.into();
    assert!(editor.save().is_err());
    assert_eq!(read_settings(&entry.path).unwrap(), saved);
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
        .map_err(|error| format!("写入 {} 失败: {error}", file.display()))?;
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
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                command.creation_flags(0x0800_0000);
            }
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

fn tier_card(
    ui: &mut egui::Ui,
    title: &str,
    description: &str,
    selected: bool,
    t: &Tokens,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(228.0, 82.0), Sense::click());
    ui.painter().rect_filled(
        rect,
        CornerRadius::same(10),
        if selected {
            t.accent_soft
        } else {
            t.bg_elevated
        },
    );
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(10),
        Stroke::new(
            if selected { 1.5_f32 } else { 1.0_f32 },
            if selected { t.accent } else { t.border },
        ),
        StrokeKind::Inside,
    );
    ui.painter().text(
        egui::pos2(rect.left() + 14.0, rect.top() + 14.0),
        egui::Align2::LEFT_TOP,
        title,
        FontId::proportional(13.0),
        if selected { t.accent } else { t.text },
    );
    let mut job = egui::text::LayoutJob::simple(
        description.to_owned(),
        FontId::proportional(10.5),
        t.text_dim,
        rect.width() - 28.0,
    );
    job.wrap.max_width = rect.width() - 28.0;
    ui.painter().galley(
        egui::pos2(rect.left() + 14.0, rect.top() + 38.0),
        ui.fonts_mut(|fonts| fonts.layout_job(job)),
        t.text_dim,
    );
    response.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

#[allow(clippy::too_many_lines)]
fn about_section(app: &mut ToyApp, ui: &mut egui::Ui, t: &Tokens) {
    heading(ui, "关于", "Toy 是一个本地优先的个人 AI 编程助手。", t);
    card(ui, t, |ui| {
        let snap = crate::updater::snapshot();
        let busy = snap.checking || snap.progress.busy;
        ui.horizontal(|ui| {
            ui.add_sized(
                [110.0, 20.0],
                egui::Label::new(RichText::new("版本").size(11.5).color(t.text_dim)),
            );
            ui.label(
                RichText::new(env!("CARGO_PKG_VERSION"))
                    .size(11.5)
                    .monospace()
                    .color(t.text),
            );
            ui.add_space(12.0);
            if busy {
                crate::ui::activity_indicator(ui, 13.0, t.accent);
                ui.label(
                    RichText::new(if snap.checking {
                        "正在检查更新…"
                    } else {
                        "正在更新…"
                    })
                    .size(theme::TEXT_SMALL)
                    .color(t.text_dim),
                );
            } else if crate::ui::ghost_button(ui, "检查更新", true, t).clicked() {
                crate::updater::start_check(
                    ui.ctx().clone(),
                    crate::updater::UpdaterNetConfig::from_settings(&app.settings),
                );
            }
        });
        ui.add_space(6.0);
        render_updater_status(app, ui, &snap, t);
        info_row(
            ui,
            "配置文件",
            &crate::settings::config_path()
                .map_or_else(|| "-".to_string(), |path| path.display().to_string()),
            t,
        );
        info_row(
            ui,
            "当前项目",
            &app.project_root.as_ref().map_or_else(
                || "未打开".to_string(),
                |path| crate::projects::display_path(path),
            ),
            t,
        );
        info_row(ui, "会话存储", "项目目录下的 .toy/sessions/", t);
        ui.add_space(16.0);
        label(ui, "快捷键", t);
        ui.add_space(6.0);
        for (keys, description) in [
            ("Enter", "发送消息"),
            ("Shift + Enter", "输入换行"),
            ("Ctrl + K", "打开命令面板"),
            ("Ctrl + N", "新建对话"),
            ("Ctrl + F", "聚焦会话搜索"),
            ("Ctrl + P", "引用项目文件"),
            ("Ctrl + ,", "打开设置"),
            ("Esc", "关闭弹窗 / 面板"),
        ] {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(keys)
                        .size(10.5)
                        .monospace()
                        .color(t.text_dim)
                        .background_color(t.bg_elevated),
                );
                ui.add_space(8.0);
                ui.label(RichText::new(description).size(11.0).color(t.text_faint));
            });
            ui.add_space(3.0);
        }
    });
}

#[allow(clippy::too_many_lines)]
fn render_updater_status(
    app: &mut ToyApp,
    ui: &mut egui::Ui,
    snap: &crate::updater::UpdateSnapshot,
    t: &Tokens,
) {
    if snap.progress.busy {
        egui::Frame::new()
            .fill(t.bg_elevated)
            .stroke(Stroke::new(1.0_f32, t.border))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(12, 9))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(&snap.progress.message)
                            .size(theme::TEXT_SMALL)
                            .color(t.text),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if crate::ui::ghost_button(ui, "取消", true, t).clicked() {
                            crate::updater::cancel_download();
                        }
                        if snap.progress.total > 0 {
                            ui.label(
                                RichText::new(format!(
                                    "{} / {}",
                                    crate::updater::format_bytes(snap.progress.downloaded),
                                    crate::updater::format_bytes(snap.progress.total)
                                ))
                                .size(theme::TEXT_SMALL)
                                .monospace()
                                .color(t.text_dim),
                            );
                        }
                    });
                });
                if snap.progress.total > 0 {
                    ui.add_space(6.0);
                    #[allow(clippy::cast_precision_loss)]
                    let ratio = (snap.progress.downloaded as f32 / snap.progress.total as f32)
                        .clamp(0.0, 1.0);
                    let (bar_rect, _) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 6.0), Sense::hover());
                    ui.painter()
                        .rect_filled(bar_rect, CornerRadius::same(3), t.bg_panel);
                    let fill_rect = Rect::from_min_size(
                        bar_rect.min,
                        Vec2::new(bar_rect.width() * ratio, bar_rect.height()),
                    );
                    ui.painter()
                        .rect_filled(fill_rect, CornerRadius::same(3), t.accent);
                }
            });
        ui.add_space(10.0);
        return;
    }

    if let Some(path) = snap.updated_binary.as_ref() {
        egui::Frame::new()
            .fill(t.accent_soft)
            .stroke(Stroke::new(1.0_f32, t.accent))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(12, 9))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("新版本已完成原地替换，重启后立即生效。")
                            .size(theme::TEXT_SMALL)
                            .color(t.text),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if crate::ui::filled_button(ui, "立即重启", Vec2::new(82.0, 28.0), t)
                            .clicked()
                        {
                            match crate::updater::restart_into(path) {
                                Ok(()) => {
                                    app.quit_from_tray = true;
                                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                                }
                                Err(error) => {
                                    app.settings_error = Some(error);
                                }
                            }
                        }
                    });
                });
            });
        ui.add_space(10.0);
        return;
    }

    if let Some(error) = snap.error.as_deref() {
        ui.label(RichText::new(error).size(theme::TEXT_SMALL).color(t.danger));
        ui.add_space(8.0);
        return;
    }

    if let Some(info) = snap.info.as_ref() {
        if !info.available {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                let (check_rect, _) = ui.allocate_exact_size(Vec2::splat(13.0), Sense::hover());
                icons::paint(ui.painter(), check_rect, Icon::Check, t.success, 1.7);
                ui.label(
                    RichText::new(format!("当前已是最新版本（{}）", info.current))
                        .size(theme::TEXT_SMALL)
                        .color(t.success),
                );
            });
            ui.add_space(8.0);
            return;
        }
        egui::Frame::new()
            .fill(t.bg_elevated)
            .stroke(Stroke::new(1.0_f32, t.border))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("发现新版本 v{}", info.latest))
                            .size(theme::TEXT_UI)
                            .strong()
                            .color(t.text),
                    );
                    if let Some(asset) = info.asset.as_ref() {
                        ui.label(
                            RichText::new(format!(
                                "单文件原地更新 · {}",
                                crate::updater::format_bytes(asset.size)
                            ))
                            .size(theme::TEXT_SMALL)
                            .color(t.text_dim),
                        );
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if info.asset.is_some()
                            && crate::ui::filled_button(ui, "立即更新", Vec2::new(82.0, 28.0), t)
                                .clicked()
                        {
                            crate::updater::start_apply(
                                ui.ctx().clone(),
                                crate::updater::UpdaterNetConfig::from_settings(&app.settings),
                            );
                        }
                        if crate::ui::ghost_button(ui, "打开发布页", true, t).clicked() {
                            ui.ctx()
                                .open_url(egui::OpenUrl::new_tab(info.release_url.clone()));
                        }
                    });
                });
                if !info.notes.is_empty() {
                    ui.add_space(6.0);
                    egui::ScrollArea::vertical()
                        .id_salt("toy_update_notes")
                        .max_height(120.0)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(&info.notes)
                                    .size(theme::TEXT_SMALL)
                                    .color(t.text_dim),
                            );
                        });
                }
            });
        ui.add_space(10.0);
    }
}

fn info_row(ui: &mut egui::Ui, key: &str, value: &str, t: &Tokens) {
    ui.horizontal(|ui| {
        ui.add_sized(
            [110.0, 20.0],
            egui::Label::new(RichText::new(key).size(11.5).color(t.text_dim)),
        );
        ui.label(RichText::new(value).size(11.5).monospace().color(t.text));
    });
    ui.add_space(8.0);
}

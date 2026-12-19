use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui::{self, CornerRadius, Margin, RichText, Stroke, TextEdit, Vec2};

use super::{card, field_width, heading, help, label, text_input_width};
use crate::app::ToyApp;
use crate::settings::{ApiProtocol, EndpointKind, TokenKind, PRESETS};
use crate::theme::{self, Tokens};
use crate::ui::icons::Icon;

/// 把当前接口参数写回选中的自定义预设，切换预设或保存前调用。
pub(super) fn sync_selected_preset(app: &mut ToyApp) {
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

fn preset_chip(ui: &mut egui::Ui, text: &str, selected: bool, t: &Tokens) -> bool {
    ui.add(
        egui::Button::new(
            RichText::new(text)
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

pub(super) fn api_section(app: &mut ToyApp, ui: &mut egui::Ui, t: &Tokens) {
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
    Running(Arc<Mutex<Option<Result<String, String>>>>),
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
                let slot: Arc<Mutex<Option<Result<String, String>>>> = Arc::new(Mutex::new(None));
                let slot_bg = Arc::clone(&slot);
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
        model_parameter_editors(app, ui, width, t);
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

fn model_parameter_editors(app: &mut ToyApp, ui: &mut egui::Ui, width: f32, t: &Tokens) {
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

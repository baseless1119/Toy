mod about;
mod api;
mod files;
mod mcp;

use eframe::egui::{
    self, Align, Color32, CornerRadius, CursorIcon, FontId, Layout, Margin, Rect, RichText, Sense,
    Stroke, StrokeKind, TextEdit, Vec2,
};

use crate::app::ToyApp;
use crate::settings::{ThemeMode, ToolTier};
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
        save_settings(app, ctx);
    }
}

fn save_settings(app: &mut ToyApp, ctx: &egui::Context) {
    let validate_api = app.settings_section == 0 || api_fields_changed(&app.settings, &app.draft);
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
        api::sync_selected_preset(app);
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
    label_text: &str,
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
        label_text,
        FontId::proportional(theme::TEXT_UI),
        color,
    );
    response.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

fn section(app: &mut ToyApp, ui: &mut egui::Ui, t: &Tokens) {
    match app.settings_section {
        0 => api::api_section(app, ui, t),
        1 => model_section(app, ui, t),
        2 => files::files_section(app, ui, t),
        3 => appearance_section(app, ui, t),
        4 => tools_section(app, ui, t),
        5 => mcp::mcp_section(app, ui, t),
        _ => about::about_section(app, ui, t),
    }
}

pub(super) fn heading(ui: &mut egui::Ui, title: &str, subtitle: &str, t: &Tokens) {
    ui.label(RichText::new(title).size(20.0).color(t.text));
    ui.add_space(6.0);
    ui.label(
        RichText::new(subtitle)
            .size(theme::TEXT_UI)
            .color(t.text_dim),
    );
    ui.add_space(18.0);
}

pub(super) fn card(ui: &mut egui::Ui, t: &Tokens, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(t.bg_panel)
        .stroke(Stroke::new(1.0_f32, t.border))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(18, 16))
        .show(ui, add);
}

pub(super) fn label(ui: &mut egui::Ui, text: &str, t: &Tokens) {
    ui.label(
        RichText::new(text)
            .size(theme::TEXT_SMALL)
            .color(t.text_dim),
    );
}

pub(super) fn help(ui: &mut egui::Ui, text: &str, t: &Tokens) {
    ui.label(
        RichText::new(text)
            .size(theme::TEXT_SMALL)
            .color(t.text_faint),
    );
}

fn text_input(ui: &mut egui::Ui, value: &mut String, hint: &str, t: &Tokens) {
    text_input_width(ui, value, hint, f32::INFINITY, t);
}

/// 接口字段统一宽度：右侧预留按钮位置，保证几个输入框等宽。
pub(super) fn field_width(ui: &egui::Ui) -> f32 {
    (ui.available_width() - 38.0).max(120.0)
}

pub(super) fn text_input_width(
    ui: &mut egui::Ui,
    value: &mut String,
    hint: &str,
    width: f32,
    t: &Tokens,
) {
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

pub(super) fn info_row(ui: &mut egui::Ui, key: &str, value: &str, t: &Tokens) {
    ui.horizontal(|ui| {
        ui.add_sized(
            [110.0, 20.0],
            egui::Label::new(RichText::new(key).size(11.5).color(t.text_dim)),
        );
        ui.label(RichText::new(value).size(11.5).monospace().color(t.text));
    });
    ui.add_space(8.0);
}

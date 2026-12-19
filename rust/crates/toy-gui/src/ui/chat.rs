mod diff_preview;
mod tools;

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use eframe::egui::{
    self, Align, Color32, CornerRadius, CursorIcon, Layout, Margin, Rect, RichText, Sense, Stroke,
    Vec2,
};
use runtime::MessageRole;

use diff_preview::{cached_memory_body, compact_preview_chars, CachedMemoryBody};
pub use tools::show_output_viewer;
use tools::{card_scroll, tools_card, ToolView};

use crate::app::{DisplayMessage, SessionPlan, ToyApp};
use crate::theme::{self, Tokens};
use crate::ui::icons::{self, Icon};
use crate::ui::{centered, CHAT_MAX_WIDTH};
use crate::worker::PlanStepStatus;

const MAX_MESSAGE_HEIGHT_CACHE_ENTRIES: usize = 2048;
const CHAT_VIEWPORT_BUFFER_PX: f32 = 600.0;

thread_local! {
    static MESSAGE_HEIGHT_CACHE: std::cell::RefCell<HashMap<u64, f32>> =
        std::cell::RefCell::new(HashMap::new());
}

fn hash_text_sample(text: &str, hasher: &mut DefaultHasher) {
    let bytes = text.as_bytes();
    bytes.len().hash(hasher);
    if bytes.len() <= 4096 {
        bytes.hash(hasher);
    } else {
        let mid = bytes.len() / 2;
        bytes[..64].hash(hasher);
        bytes[mid.saturating_sub(32)..mid.saturating_add(32).min(bytes.len())].hash(hasher);
        bytes[bytes.len() - 64..].hash(hasher);
    }
}

fn message_height_key(
    session_hash: u64,
    message: &DisplayMessage,
    width_bucket: u32,
    last_assistant: bool,
    show_header: bool,
) -> u64 {
    let mut hasher = DefaultHasher::new();
    session_hash.hash(&mut hasher);
    message.source_index.hash(&mut hasher);
    std::mem::discriminant(&message.role).hash(&mut hasher);
    hash_text_sample(&message.text, &mut hasher);
    match &message.thinking {
        Some(thinking) => {
            true.hash(&mut hasher);
            hash_text_sample(thinking, &mut hasher);
        }
        None => false.hash(&mut hasher),
    }
    message.tools.len().hash(&mut hasher);
    for tool in &message.tools {
        tool.name.hash(&mut hasher);
        hash_text_sample(&tool.input, &mut hasher);
        match &tool.output {
            Some((out, err)) => {
                err.hash(&mut hasher);
                hash_text_sample(out, &mut hasher);
            }
            None => 0u8.hash(&mut hasher),
        }
    }
    message.reply_time.is_some().hash(&mut hasher);
    width_bucket.hash(&mut hasher);
    last_assistant.hash(&mut hasher);
    show_header.hash(&mut hasher);
    hasher.finish()
}

fn show_plan_card(app: &mut ToyApp, ui: &mut egui::Ui, t: &Tokens) {
    let running = app.running;
    if let Some(plan) = app.current_plan() {
        let plan = plan.clone();
        if centered(ui, CHAT_MAX_WIDTH, |ui| {
            ui.push_id((&app.project_root, &app.current_id), |ui| {
                plan_card(ui, &plan, running, t)
            })
            .inner
        }) {
            app.clear_current_plan();
        }
        ui.add_space(4.0);
    }
}

#[allow(clippy::too_many_lines)]
fn plan_card(ui: &mut egui::Ui, plan: &SessionPlan, running: bool, t: &Tokens) -> bool {
    let completed = plan
        .steps
        .iter()
        .filter(|step| step.status == PlanStepStatus::Completed)
        .count();
    let total = plan.steps.len().max(1);
    let mut clear = false;
    egui::Frame::new()
        .fill(t.bg_panel)
        .stroke(Stroke::new(1.0, t.border))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let id = ui.make_persistent_id(("fold_plan", completed == plan.steps.len()));
            let mut folded = ui
                .data_mut(|d| d.get_persisted::<bool>(id))
                .unwrap_or(completed == plan.steps.len());
            let mut close_clicked = false;
            let header = ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (chev_rect, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                icons::paint(
                    ui.painter(),
                    chev_rect,
                    if folded {
                        Icon::ChevronRight
                    } else {
                        Icon::ChevronDown
                    },
                    t.text_faint,
                    1.5,
                );
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                icons::paint(ui.painter(), rect, Icon::Sparkle, t.accent, 1.3);
                ui.label(
                    RichText::new("执行计划")
                        .size(theme::TEXT_UI)
                        .strong()
                        .color(t.text),
                );
                ui.label(
                    RichText::new(format!("{completed}/{}", plan.steps.len()))
                        .size(theme::TEXT_SMALL)
                        .color(t.text_dim),
                );
                // 迷你进度条
                let (bar_rect, _) = ui.allocate_exact_size(Vec2::new(56.0, 5.0), Sense::hover());
                ui.painter()
                    .rect_filled(bar_rect, CornerRadius::same(3), t.bg_elevated);
                #[allow(clippy::cast_precision_loss)]
                let ratio = (completed as f32 / total as f32).clamp(0.0, 1.0);
                if ratio > 0.0 {
                    let fill_rect = Rect::from_min_size(
                        bar_rect.min,
                        Vec2::new(bar_rect.width() * ratio, bar_rect.height()),
                    );
                    ui.painter().rect_filled(
                        fill_rect,
                        CornerRadius::same(3),
                        if completed == plan.steps.len() {
                            t.success
                        } else {
                            t.accent
                        },
                    );
                }
                if plan.auto_continue {
                    ui.label(
                        RichText::new("自动推进")
                            .size(theme::TEXT_SMALL)
                            .color(t.accent),
                    );
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if crate::ui::icon_button_sized(ui, Icon::Close, 24.0, t)
                        .on_hover_text("清除计划")
                        .clicked()
                    {
                        close_clicked = true;
                    }
                });
            });
            let toggle = ui.interact(header.response.rect, id.with("toggle"), Sense::click());
            if close_clicked {
                clear = true;
            } else if toggle.clicked() {
                folded = !folded;
                ui.data_mut(|d| d.insert_persisted(id, folded));
            }
            toggle
                .on_hover_cursor(CursorIcon::PointingHand)
                .on_hover_text("折叠或展开执行计划");
            if folded {
                return;
            }
            ui.add_space(6.0);
            egui::ScrollArea::vertical()
                .id_salt("plan_steps")
                .max_height(150.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 5.0;
                    for (index, step) in plan.steps.iter().enumerate() {
                        ui.horizontal(|ui| {
                            let (rect, _) =
                                ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                            match step.status {
                                PlanStepStatus::Completed => {
                                    icons::paint(ui.painter(), rect, Icon::Check, t.success, 1.6);
                                }
                                PlanStepStatus::InProgress => {
                                    if running {
                                        crate::ui::paint_activity_indicator(ui, rect, t.accent);
                                    } else {
                                        ui.painter().circle_stroke(
                                            rect.center(),
                                            4.6,
                                            Stroke::new(1.5, t.accent),
                                        );
                                    }
                                }
                                PlanStepStatus::Pending => {
                                    ui.painter().circle_stroke(
                                        rect.center(),
                                        4.6,
                                        Stroke::new(1.0, t.text_faint),
                                    );
                                }
                            }
                            let color = if step.status == PlanStepStatus::Completed {
                                t.text_dim
                            } else {
                                t.text
                            };
                            ui.label(
                                RichText::new(format!("{}. {}", index + 1, step.title))
                                    .size(theme::TEXT_UI)
                                    .color(color),
                            );
                        });
                    }
                });
        });
    clear
}

fn permission_dialog(app: &mut ToyApp, ctx: &egui::Context, t: &Tokens) {
    let Some(pending) = &app.pending_permission else {
        return;
    };
    let request = pending.request.clone();
    let (project_root, session_id) = pending.key.clone();
    let mut input = request.input.clone();
    let mut decision = None;
    egui::Window::new("需要权限确认")
        .collapsible(false)
        .resizable(true)
        .default_width(560.0)
        .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
        .show(ctx, |ui| {
            ui.label(format!(
                "项目：{}\n会话：{session_id}",
                project_root.display()
            ));
            ui.label(
                RichText::new(format!(
                    "工具：{} · 当前模式：{} · 所需权限：{}。",
                    request.tool_name,
                    request.current_mode.as_str(),
                    request.required_mode.as_str()
                ))
                .color(t.text),
            );
            ui.add_space(8.0);
            ui.label("下面是工具参数，请确认目标和影响范围：");
            egui::ScrollArea::vertical()
                .max_height(180.0)
                .show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut input)
                            .desired_width(f32::INFINITY)
                            .interactive(false),
                    );
                });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if crate::ui::filled_button(ui, "允许本次", Vec2::new(100.0, 30.0), t).clicked()
                {
                    decision = Some(runtime::PermissionPromptDecision::Allow);
                }
                if crate::ui::filled_button(ui, "允许本会话", Vec2::new(120.0, 30.0), t).clicked()
                {
                    decision = Some(runtime::PermissionPromptDecision::AllowForSession);
                }
                if crate::ui::danger_button(ui, "拒绝", Vec2::new(80.0, 30.0), t).clicked() {
                    decision = Some(runtime::PermissionPromptDecision::Deny {
                        reason: "用户拒绝了此次权限请求".to_string(),
                    });
                }
            });
        });
    if let Some(decision) = decision {
        app.resolve_permission(decision);
    }
}

#[derive(Clone, Copy)]
enum Action {
    Branch(usize),
    Delete(usize),
    Edit(usize),
    Regenerate,
}

fn user_scrolled_up(ui: &egui::Ui) -> bool {
    ui.input(|input| {
        input
            .events
            .iter()
            .any(|event| matches!(event, egui::Event::MouseWheel { delta, .. } if delta.y < -0.5))
    })
}

#[allow(clippy::too_many_lines)]
pub fn show(app: &mut ToyApp, ui: &mut egui::Ui) {
    let t = theme::tokens(app.settings.theme);
    permission_dialog(app, ui.ctx(), &t);
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(t.bg_app).inner_margin(Margin {
            left: 0,
            right: 0,
            top: 8,
            bottom: 0,
        }))
        .show(ui, |ui| {
            if app.session.is_none() {
                empty_state(app, ui, &t);
                return;
            }
            show_plan_card(app, ui, &t);
            if app.display_messages.is_empty() && !app.running {
                greeting(app, ui, &t);
                return;
            }

            let scroll_up = user_scrolled_up(ui);
            if app.running && scroll_up {
                // 用户主动向上翻看时暂停跟随，避免输入内容把视线拽回底部。
                app.auto_scroll = false;
            }
            let stick = app.running && app.auto_scroll;
            let output = egui::ScrollArea::vertical()
                .id_salt("messages")
                .stick_to_bottom(stick)
                .auto_shrink([false, false])
                .show_viewport(ui, |ui, viewport| {
                    centered(ui, CHAT_MAX_WIDTH, |ui| {
                        let content_top = ui.cursor().top();
                        ui.add_space(8.0);
                        let mut action = None;
                        let archived = app.session.as_ref().is_some_and(|s| !s.archived.is_empty());
                        if archived {
                            egui::CollapsingHeader::new("历史与压缩记忆")
                                .id_salt((&app.project_root, &app.current_id))
                                .show(ui, |ui| {
                                    archived_bar(app, ui, &t);
                                    for message in &app.display_messages {
                                        if message.role == MessageRole::System {
                                            memory_card(ui, message, &t, &mut action);
                                        }
                                    }
                                });
                        }
                        let mut session_hasher = DefaultHasher::new();
                        app.project_root.hash(&mut session_hasher);
                        app.current_id.hash(&mut session_hasher);
                        let session_hash = session_hasher.finish();
                        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                        let width_bucket = (ui.available_width().max(0.0) / 8.0).round() as u32;
                        let spacing_y = ui.spacing().item_spacing.y;
                        let last_index = app.display_messages.len().saturating_sub(1);
                        let mut previous_assistant = false;
                        for (index, message) in app.display_messages.iter().enumerate() {
                            if archived && message.role == MessageRole::System {
                                continue;
                            }
                            let last_assistant =
                                index == last_index && message.role == MessageRole::Assistant;
                            // 同一轮里连续的 AI 输出只保留第一个头像标题，其余紧跟着排列。
                            let show_header =
                                !(previous_assistant && message.role == MessageRole::Assistant);
                            let height_key = message_height_key(
                                session_hash,
                                message,
                                width_bucket,
                                last_assistant,
                                show_header,
                            );
                            let cached_height = MESSAGE_HEIGHT_CACHE
                                .with(|cache| cache.borrow().get(&height_key).copied());
                            let item_top = ui.cursor().top() - content_top;
                            let skip_render = cached_height.is_some_and(|height| {
                                item_top + height < viewport.min.y - CHAT_VIEWPORT_BUFFER_PX
                                    || item_top > viewport.max.y + CHAT_VIEWPORT_BUFFER_PX
                            });
                            if let (true, Some(height)) = (skip_render, cached_height) {
                                ui.allocate_space(Vec2::new(
                                    ui.available_width(),
                                    (height - spacing_y).max(0.0),
                                ));
                            } else {
                                let start_y = ui.cursor().top();
                                ui.push_id(("message", message.source_index), |ui| {
                                    render_message(
                                        ui,
                                        message,
                                        &t,
                                        &mut action,
                                        last_assistant,
                                        show_header,
                                    );
                                });
                                let actual_height = (ui.cursor().top() - start_y).max(0.0);
                                MESSAGE_HEIGHT_CACHE.with(|cache| {
                                    let mut cache = cache.borrow_mut();
                                    if cache.len() >= MAX_MESSAGE_HEIGHT_CACHE_ENTRIES {
                                        cache.clear();
                                    }
                                    cache.insert(height_key, actual_height);
                                });
                            }
                            previous_assistant = message.role == MessageRole::Assistant;
                        }
                        if app.running {
                            render_live(app, ui, &t);
                        }
                        if let Some(action) = action {
                            apply_message_action(app, action);
                        }
                        ui.add_space(20.0);
                        if app.jump_to_latest {
                            // stick_to_bottom 只在本来就贴底时才生效，点击按钮时手动滚到内容底部。
                            ui.scroll_to_rect(ui.min_rect(), Some(Align::BOTTOM));
                        }
                    });
                });

            let at_bottom =
                output.state.offset.y + output.inner_rect.height() >= output.content_size.y - 12.0;
            if at_bottom {
                app.auto_scroll = true;
                app.jump_to_latest = false;
            } else {
                let panel = ui.max_rect();
                let button_rect = Rect::from_center_size(
                    egui::pos2(panel.center().x, panel.bottom() - 26.0),
                    Vec2::new(108.0, 30.0),
                );
                let response = ui.interact(
                    button_rect,
                    ui.make_persistent_id("jump_to_latest_pill"),
                    Sense::click(),
                );
                let hovered = response.hovered();
                ui.painter().rect_filled(
                    button_rect,
                    CornerRadius::same(15),
                    if hovered { t.bg_elevated } else { t.bg_panel },
                );
                ui.painter().rect_stroke(
                    button_rect,
                    CornerRadius::same(15),
                    Stroke::new(1.0_f32, t.border_strong),
                    egui::StrokeKind::Inside,
                );
                icons::paint(
                    ui.painter(),
                    Rect::from_center_size(
                        egui::pos2(button_rect.left() + 20.0, button_rect.center().y),
                        Vec2::splat(13.0),
                    ),
                    Icon::ArrowDown,
                    t.text,
                    1.6,
                );
                ui.painter().text(
                    egui::pos2(button_rect.left() + 32.0, button_rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    "跳到最新",
                    egui::FontId::proportional(theme::TEXT_SMALL),
                    t.text,
                );
                if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    app.auto_scroll = true;
                    app.jump_to_latest = true;
                }
            }
        });
}

fn apply_message_action(app: &mut ToyApp, action: Action) {
    match action {
        Action::Branch(index) => app.branch_from(index),
        Action::Delete(index) => {
            let session_id = app.current_id.clone().unwrap_or_default();
            app.pending_delete_message = Some((session_id, index));
        }
        Action::Edit(index) => app.begin_edit_message(index),
        Action::Regenerate => app.regenerate_last(),
    }
}

fn thinking_card(ui: &mut egui::Ui, id: egui::Id, note: &str, t: &Tokens) {
    let mut open = ui.data_mut(|d| *d.get_persisted_mut_or_default::<bool>(id));
    egui::Frame::new()
        .fill(t.bg_panel)
        .stroke(Stroke::new(1.0_f32, t.border))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(10, 7))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let header = ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (chev_rect, _) = ui.allocate_exact_size(Vec2::splat(13.0), Sense::hover());
                icons::paint(
                    ui.painter(),
                    chev_rect,
                    if open {
                        Icon::ChevronDown
                    } else {
                        Icon::ChevronRight
                    },
                    t.text_faint,
                    1.5,
                );
                let (spark_rect, _) = ui.allocate_exact_size(Vec2::splat(13.0), Sense::hover());
                icons::paint(ui.painter(), spark_rect, Icon::Sparkle, t.accent, 1.4);
                ui.label(
                    RichText::new("思考过程")
                        .size(theme::TEXT_SMALL)
                        .strong()
                        .color(t.text_dim),
                );
                if !open {
                    let preview = compact_preview_chars(note, 64);
                    if !preview.is_empty() {
                        ui.label(
                            RichText::new(format!("·  {preview}"))
                                .size(theme::TEXT_SMALL)
                                .color(t.text_faint),
                        );
                    }
                }
            });
            let toggle = ui.interact(header.response.rect, id.with("toggle"), Sense::click());
            if toggle.clicked() {
                open = !open;
                ui.data_mut(|d| d.insert_persisted(id, open));
            }
            toggle.on_hover_cursor(CursorIcon::PointingHand);
            if open {
                ui.add_space(6.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(note)
                            .size(theme::TEXT_SMALL)
                            .color(t.text_dim),
                    )
                    .wrap()
                    .selectable(true),
                );
            }
        });
    ui.add_space(6.0);
}

#[allow(clippy::too_many_lines)]
fn render_message(
    ui: &mut egui::Ui,
    message: &DisplayMessage,
    t: &Tokens,
    action: &mut Option<Action>,
    last_assistant: bool,
    show_header: bool,
) {
    match message.role {
        MessageRole::User => {
            user_card(ui, &message.text, t);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                message_actions(ui, message, t, action, false);
            });
            ui.add_space(10.0);
        }
        MessageRole::Assistant => {
            egui::Frame::new()
                .inner_margin(Margin::symmetric(0, 6))
                .show(ui, |ui| {
                    if show_header {
                        assistant_header(ui, t);
                    }
                    ui.add_space(4.0);
                    if let Some(note) = &message.thinking {
                        thinking_card(
                            ui,
                            ui.make_persistent_id(("thinking", message.source_index)),
                            note,
                            t,
                        );
                    }
                    if !message.text.trim().is_empty() {
                        crate::markdown::render_with_trailing_space(
                            ui,
                            &message.text,
                            t,
                            if message.tools.is_empty() { 3.0 } else { 0.0 },
                        );
                    }
                    if !message.tools.is_empty() {
                        // 工具卡与正文贴紧，避免正文和工具卡之间留出一大段空白。
                        let previous_spacing = ui.spacing().item_spacing.y;
                        ui.spacing_mut().item_spacing.y = 2.0;
                        let views = message
                            .tools
                            .iter()
                            .map(|tool| ToolView {
                                name: &tool.name,
                                input: &tool.input,
                                output: tool.output.as_ref(),
                            })
                            .collect::<Vec<_>>();
                        tools_card(ui, &views, (message.source_index as u64) * 128, t);
                        ui.spacing_mut().item_spacing.y = previous_spacing;
                    }
                    if let Some(at) = message.reply_time {
                        ui.add_space(5.0);
                        ui.label(
                            RichText::new(crate::ui::humanize_time(at))
                                .size(theme::TEXT_SMALL)
                                .color(t.text_faint),
                        );
                    }
                });
            message_actions(ui, message, t, action, last_assistant);
            ui.add_space(14.0);
        }
        MessageRole::System => memory_card(ui, message, t, action),
        MessageRole::Tool => {}
    }
}

fn message_actions(
    ui: &mut egui::Ui,
    message: &DisplayMessage,
    t: &Tokens,
    action: &mut Option<Action>,
    last_assistant: bool,
) {
    ui.horizontal(|ui| {
        if crate::ui::icon_button_sized(ui, Icon::Copy, 24.0, t)
            .on_hover_text("复制")
            .clicked()
        {
            ui.ctx().copy_text(message.text.clone());
        }
        if last_assistant
            && crate::ui::icon_button_sized(ui, Icon::Refresh, 24.0, t)
                .on_hover_text("重新生成")
                .clicked()
        {
            *action = Some(Action::Regenerate);
        }
        egui::menu::MenuButton::from_button(
            egui::Button::new(
                RichText::new("更多")
                    .size(theme::TEXT_SMALL)
                    .color(t.text_faint),
            )
            .frame(false),
        )
        .ui(ui, |ui| {
            let edit = if message.role == MessageRole::User {
                "编辑并重发"
            } else {
                "编辑"
            };
            if ui.button(edit).clicked() {
                *action = Some(Action::Edit(message.source_index));
                ui.close();
            }
            if ui.button("从这里分支").clicked() {
                *action = Some(Action::Branch(message.source_index));
                ui.close();
            }
            if message.role == MessageRole::Assistant
                && ui
                    .button(RichText::new("删除这条回答").color(t.danger))
                    .clicked()
            {
                *action = Some(Action::Delete(message.source_index));
                ui.close();
            }
        });
    });
}

/// 压缩后的记忆摘要：默认折叠，只显示一行提示，点击后查看完整摘要。
fn memory_card(
    ui: &mut egui::Ui,
    message: &DisplayMessage,
    t: &Tokens,
    action: &mut Option<Action>,
) {
    let id = ui.make_persistent_id(("memory_card", message.source_index));
    let open = ui.data_mut(|data| *data.get_persisted_mut_or_default::<bool>(id));
    let mut edit_clicked = false;

    egui::Frame::new()
        .fill(t.bg_panel)
        .stroke(Stroke::new(1.0_f32, t.border))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(9, 5))
        .show(ui, |ui| {
            let header = ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
                icons::paint(ui.painter(), rect, Icon::Branch, t.text_faint, 1.3);
                ui.label(
                    RichText::new("已压缩的早期记忆")
                        .size(theme::TEXT_SMALL)
                        .strong()
                        .color(t.text_dim),
                );
                ui.label(
                    RichText::new("默认折叠")
                        .size(theme::TEXT_SMALL)
                        .color(t.text_faint),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                    icons::paint(
                        ui.painter(),
                        rect,
                        if open {
                            Icon::ChevronDown
                        } else {
                            Icon::ChevronRight
                        },
                        t.text_faint,
                        1.4,
                    );
                    if crate::ui::action_button(ui, Icon::Edit, "编辑", false, t).clicked() {
                        edit_clicked = true;
                    }
                });
            });
            let header_rect = header.response.rect;
            let response = ui.interact(header_rect, id.with("toggle"), Sense::click());
            if edit_clicked {
                *action = Some(Action::Edit(message.source_index));
            } else if response.clicked() {
                ui.data_mut(|data| data.insert_persisted(id, !open));
            }
            response
                .on_hover_cursor(CursorIcon::PointingHand)
                .on_hover_text(if open {
                    "点击收起摘要"
                } else {
                    "点击查看压缩摘要"
                });

            if open {
                ui.add_space(6.0);
                card_scroll(ui, t);
                egui::ScrollArea::vertical()
                    .id_salt(("memory_scroll", message.source_index))
                    .max_height(320.0)
                    .min_scrolled_height(160.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| match cached_memory_body(&message.text) {
                        CachedMemoryBody::Markdown(body) => crate::markdown::render(ui, &body, t),
                        CachedMemoryBody::PrettyJson(pretty) => {
                            ui.monospace(pretty.as_ref());
                        }
                    });
            }
        });
    ui.add_space(8.0);
}

fn assistant_header(ui: &mut egui::Ui, t: &Tokens) {
    ui.horizontal(|ui| {
        toy_avatar(ui, 26.0, t);
        ui.add_space(2.0);
        ui.label(
            RichText::new("Toy")
                .size(theme::TEXT_UI)
                .strong()
                .color(t.text),
        );
    });
    ui.add_space(6.0);
}

/// Toy 头像：主题蓝底 + 用户提供的北极熊蒙版图标。
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn toy_avatar(ui: &mut egui::Ui, size: f32, _t: &Tokens) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let inner = rect.size();
    if let Some(texture) = crate::icon::ui_icon_texture(ui.ctx()) {
        egui::Image::new((texture.id(), texture.size_vec2()))
            .fit_to_exact_size(inner)
            .paint_at(ui, Rect::from_center_size(rect.center(), inner));
    } else {
        icons::paint(
            ui.painter(),
            Rect::from_center_size(rect.center(), Vec2::splat(size * 0.56)),
            Icon::Sparkle,
            Color32::WHITE,
            1.0,
        );
    }
}

fn user_card(ui: &mut egui::Ui, text: &str, t: &Tokens) {
    let width = ui.available_width();
    ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
        egui::Frame::new()
            .fill(t.user_bubble)
            .stroke(Stroke::new(1.0_f32, t.border))
            .corner_radius(CornerRadius::same(14))
            .inner_margin(Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_max_width((width - 28.0).clamp(1.0, CHAT_MAX_WIDTH * 0.72));
                ui.add(
                    egui::Label::new(RichText::new(text).size(theme::TEXT_BODY).color(t.text))
                        .wrap()
                        .halign(Align::LEFT),
                );
            });
    });
}

fn render_live(app: &ToyApp, ui: &mut egui::Ui, t: &Tokens) {
    let Some(turn) = app.current_turn() else {
        return;
    };
    if let Some(text) = &turn.pending_user {
        user_card(ui, text, t);
        ui.add_space(16.0);
    }

    ui.horizontal(|ui| {
        toy_avatar(ui, 26.0, t);
        ui.add_space(2.0);
        ui.label(
            RichText::new("Toy")
                .size(theme::TEXT_UI)
                .strong()
                .color(t.text),
        );
    });
    ui.add_space(6.0);

    if !turn.stream_thinking.trim().is_empty() {
        thinking_card(
            ui,
            ui.make_persistent_id("live_thinking"),
            &turn.stream_thinking,
            t,
        );
    }

    for (text, time) in &turn.live_phases {
        crate::markdown::render(ui, text, t);
        ui.label(
            RichText::new(crate::ui::humanize_time(*time))
                .size(theme::TEXT_SMALL)
                .color(t.text_faint),
        );
        ui.add_space(10.0);
    }
    if !turn.stream_text.is_empty() {
        crate::markdown::render_streaming(ui, &turn.stream_text, t);
        let time = ui.input(|input| input.time);
        #[allow(clippy::cast_possible_truncation)]
        let alpha = if (time * 2.0) as i64 % 2 == 0 {
            1.0
        } else {
            0.35
        };
        let (rect, _) = ui.allocate_exact_size(Vec2::new(7.0, 14.0), Sense::hover());
        ui.painter()
            .rect_filled(rect, CornerRadius::same(2), t.accent.gamma_multiply(alpha));
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(220));
    }

    let live_views = turn
        .live_tools
        .iter()
        .map(|tool| ToolView {
            name: &tool.name,
            input: &tool.input,
            output: tool.output.as_ref(),
        })
        .collect::<Vec<_>>();
    tools_card(ui, &live_views, 1_000_000, t);

    if turn.stream_text.is_empty() && turn.live_tools.is_empty() {
        ui.label(
            RichText::new("等待响应…")
                .size(theme::TEXT_SMALL)
                .color(t.text_dim),
        );
    }
    ui.add_space(8.0);
}

fn empty_state(app: &mut ToyApp, ui: &mut egui::Ui, t: &Tokens) {
    let height = ui.available_height();
    ui.add_space((height * 0.16).max(20.0));
    centered(ui, CHAT_MAX_WIDTH, |ui| {
        ui.vertical_centered(|ui| {
            logo(ui, 60.0, t.accent, t);
            ui.add_space(18.0);
            ui.label(
                RichText::new("开始使用 Toy")
                    .size(24.0)
                    .strong()
                    .color(t.text),
            );
            ui.add_space(8.0);
            ui.label(
                RichText::new("打开一个本地项目，Toy 会在该目录中阅读代码、编辑文件并运行命令。")
                    .size(theme::TEXT_UI)
                    .color(t.text_dim),
            );
            ui.add_space(18.0);
            if crate::ui::filled_button(ui, "打开项目", Vec2::new(132.0, 34.0), t).clicked() {
                app.open_project_dialog();
            }
            if !app.settings.recent_projects.is_empty() {
                ui.add_space(22.0);
                ui.label(
                    RichText::new("最近项目")
                        .size(theme::TEXT_SMALL)
                        .color(t.text_faint),
                );
                ui.add_space(8.0);
                let recent = app.settings.recent_projects.clone();
                for path in recent.iter().take(4) {
                    let label = std::path::Path::new(path)
                        .file_name()
                        .map_or_else(|| path.clone(), |name| name.to_string_lossy().to_string());
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(label).size(theme::TEXT_UI).color(t.text),
                            )
                            .fill(t.bg_panel)
                            .stroke(Stroke::new(1.0_f32, t.border))
                            .corner_radius(CornerRadius::same(10))
                            .min_size(Vec2::new(260.0, 34.0)),
                        )
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text(crate::projects::readable_path(path))
                        .clicked()
                    {
                        app.open_project(std::path::Path::new(path));
                    }
                }
            }
        });
    });
}

fn greeting(app: &mut ToyApp, ui: &mut egui::Ui, t: &Tokens) {
    let height = ui.available_height();
    ui.add_space((height * 0.14).max(16.0));
    centered(ui, CHAT_MAX_WIDTH, |ui| {
        ui.vertical_centered(|ui| {
            logo(ui, 56.0, t.accent, t);
            ui.add_space(14.0);
            let project = app
                .project_root
                .as_ref()
                .and_then(|root| root.file_name())
                .map_or_else(String::new, |name| name.to_string_lossy().to_string());
            if !project.is_empty() {
                egui::Frame::new()
                    .fill(t.bg_elevated)
                    .stroke(Stroke::new(1.0_f32, t.border))
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(Margin::symmetric(10, 3))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(format!("在 {project} 中对话"))
                                .size(theme::TEXT_SMALL)
                                .color(t.text_dim),
                        );
                    });
                ui.add_space(10.0);
            }
            ui.label(
                RichText::new("有什么可以帮你的？")
                    .size(24.0)
                    .strong()
                    .color(t.text),
            );
            ui.add_space(22.0);
            // 2x2 引导卡片：带图标、标题与说明副标题，居中排布。
            let grid_width = ui.available_width().min(560.0);
            let gap = 10.0;
            let card_width = ((grid_width - gap) / 2.0).max(160.0);
            let side = ((ui.available_width() - (card_width * 2.0 + gap)) / 2.0).max(0.0);
            ui.horizontal(|ui| {
                ui.add_space(side);
                ui.spacing_mut().item_spacing.x = gap;
                starter_prompt(
                    ui,
                    app,
                    t,
                    card_width,
                    Icon::Compass,
                    "了解项目",
                    "快速梳理目录结构与运行方式",
                    "介绍这个项目的结构和运行方式",
                );
                starter_prompt(
                    ui,
                    app,
                    t,
                    card_width,
                    Icon::Shield,
                    "检查代码",
                    "排查潜在问题与可改进点",
                    "检查当前代码并列出可以改进的地方",
                );
            });
            ui.add_space(gap);
            ui.horizontal(|ui| {
                ui.add_space(side);
                ui.spacing_mut().item_spacing.x = gap;
                starter_prompt(
                    ui,
                    app,
                    t,
                    card_width,
                    Icon::Code,
                    "实现功能",
                    "编写新特性或重构现有代码",
                    "帮我实现一个新功能",
                );
                starter_prompt(
                    ui,
                    app,
                    t,
                    card_width,
                    Icon::Wrench,
                    "修复问题",
                    "定位报错原因并生成修复方案",
                    "帮我定位并修复当前项目中的问题",
                );
            });
        });
    });
}

#[allow(clippy::too_many_arguments)]
fn starter_prompt(
    ui: &mut egui::Ui,
    app: &mut ToyApp,
    t: &Tokens,
    width: f32,
    icon: Icon,
    title: &str,
    subtitle: &str,
    prompt: &str,
) {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 64.0), Sense::click());
    let hovered = response.hovered();
    ui.painter().rect_filled(
        rect,
        CornerRadius::same(12),
        if hovered { t.bg_elevated } else { t.bg_panel },
    );
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(12),
        Stroke::new(1.0_f32, if hovered { t.border_strong } else { t.border }),
        egui::StrokeKind::Inside,
    );
    let badge_center = egui::pos2(rect.left() + 28.0, rect.center().y);
    let badge_rect = Rect::from_center_size(badge_center, Vec2::splat(32.0));
    ui.painter()
        .rect_filled(badge_rect, CornerRadius::same(9), t.accent_soft);
    icons::paint(
        ui.painter(),
        Rect::from_center_size(badge_center, Vec2::splat(16.0)),
        icon,
        t.accent,
        1.5,
    );
    let text_x = rect.left() + 54.0;
    let text_max = (rect.right() - text_x - 12.0).max(20.0);
    let title_fit = crate::ui::fit_text(
        ui,
        title,
        text_max,
        &egui::FontId::proportional(theme::TEXT_UI),
    );
    let subtitle_fit = crate::ui::fit_text(
        ui,
        subtitle,
        text_max,
        &egui::FontId::proportional(theme::TEXT_SMALL),
    );
    ui.painter().text(
        egui::pos2(text_x, rect.center().y - 10.0),
        egui::Align2::LEFT_CENTER,
        title_fit,
        egui::FontId::proportional(theme::TEXT_UI),
        t.text,
    );
    ui.painter().text(
        egui::pos2(text_x, rect.center().y + 10.0),
        egui::Align2::LEFT_CENTER,
        subtitle_fit,
        egui::FontId::proportional(theme::TEXT_SMALL),
        t.text_faint,
    );
    if response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(prompt)
        .clicked()
    {
        app.input = prompt.to_string();
        app.input_focused = true;
        ui.ctx().memory_mut(|memory| {
            memory.request_focus(egui::Id::new("message_composer"));
        });
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn logo(ui: &mut egui::Ui, size: f32, color: Color32, t: &Tokens) {
    let halo = size + 16.0;
    let (halo_rect, _) = ui.allocate_exact_size(Vec2::splat(halo), Sense::hover());
    ui.painter()
        .circle_filled(halo_rect.center(), halo * 0.5, t.accent_soft);
    let rect = Rect::from_center_size(halo_rect.center(), Vec2::splat(size));
    if let Some(texture) = crate::icon::ui_icon_texture(ui.ctx()) {
        egui::Image::new((texture.id(), texture.size_vec2()))
            .fit_to_exact_size(Vec2::splat(size))
            .paint_at(ui, rect);
        return;
    }
    ui.painter()
        .rect_filled(rect, CornerRadius::same((size * 0.24) as u8), color);
    icons::paint(
        ui.painter(),
        Rect::from_center_size(rect.center(), Vec2::splat(size * 0.52)),
        Icon::Sparkle,
        Color32::WHITE,
        1.0,
    );
}

/// 顶部提示条：早期消息已被压缩，但仍保留在本地会话里。
fn archived_bar(app: &mut ToyApp, ui: &mut egui::Ui, t: &Tokens) {
    let count = app
        .session
        .as_ref()
        .map_or(0, |session| session.archived.len());
    egui::Frame::new()
        .fill(t.bg_panel)
        .stroke(Stroke::new(1.0_f32, t.border))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(12, 7))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("早期对话已压缩 · {count} 条消息"))
                        .size(theme::TEXT_SMALL)
                        .color(t.text_dim),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if crate::ui::ghost_button(ui, "查看 / 开分支", true, t).clicked() {
                        app.open_archived();
                    }
                });
            });
        });
    ui.add_space(10.0);
}

/// 只读渲染一条归档消息，返回是否请求从这里开分支。
pub(crate) fn render_archived_message(
    ui: &mut egui::Ui,
    message: &DisplayMessage,
    t: &Tokens,
) -> bool {
    if !matches!(message.role, MessageRole::User | MessageRole::Assistant) {
        return false;
    }
    let index = message.source_index;
    let mut branch = false;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(if message.role == MessageRole::User {
                "你"
            } else {
                "Toy"
            })
            .size(theme::TEXT_SMALL)
            .color(t.text_faint),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if crate::ui::ghost_button(ui, "从这里分支", index > 0, t).clicked() {
                branch = true;
            }
        });
    });
    if !message.text.trim().is_empty() {
        crate::markdown::render(ui, &message.text, t);
    }
    if !message.tools.is_empty() {
        let tools = message
            .tools
            .iter()
            .map(|tool| ToolView {
                name: &tool.name,
                input: &tool.input,
                output: tool.output.as_ref(),
            })
            .collect::<Vec<_>>();
        tools_card(ui, &tools, 3_000_000 + index as u64, t);
    }
    ui.add_space(12.0);
    branch
}

#[cfg(test)]
mod scroll_input_tests {
    #[test]
    fn only_current_upward_wheel_input_pauses_following() {
        let ctx = eframe::egui::Context::default();
        for (delta, expected) in [(Some(-1.0), true), (None, false), (Some(1.0), false)] {
            let mut input = eframe::egui::RawInput::default();
            if let Some(y) = delta {
                input.events.push(eframe::egui::Event::MouseWheel {
                    unit: eframe::egui::MouseWheelUnit::Point,
                    delta: eframe::egui::vec2(0.0, y),
                    phase: eframe::egui::TouchPhase::Move,
                    modifiers: eframe::egui::Modifiers::NONE,
                });
            }
            let mut actual = false;
            let mut output = ctx.run_ui(input, |ui| actual = super::user_scrolled_up(ui));
            output.textures_delta.clear();
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn same_length_message_edits_produce_distinct_height_keys() {
        let base = crate::app::DisplayMessage {
            source_index: 1,
            role: runtime::MessageRole::Assistant,
            text: "alpha beta".into(),
            thinking: None,
            tools: Vec::new(),
            reply_time: None,
        };
        let mut edited = base.clone();
        edited.text = "gamma delt".into();
        assert_eq!(base.text.len(), edited.text.len());
        assert_ne!(
            super::message_height_key(7, &base, 80, false, true),
            super::message_height_key(7, &edited, 80, false, true),
        );
    }
}

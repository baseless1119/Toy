use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use eframe::egui::{
    self, Align, Color32, CornerRadius, CursorIcon, Layout, Margin, Rect, RichText, Sense, Stroke,
    Vec2,
};
use runtime::MessageRole;

use crate::app::{DisplayMessage, SessionPlan, ToyApp};
use crate::theme::{self, Tokens};
use crate::ui::icons::{self, Icon};
use crate::ui::{centered, CHAT_MAX_WIDTH};
use crate::worker::PlanStepStatus;

const MAX_CHAT_PARSE_CACHE_ENTRIES: usize = 256;
const MAX_MESSAGE_HEIGHT_CACHE_ENTRIES: usize = 2048;
const CHAT_VIEWPORT_BUFFER_PX: f32 = 600.0;

thread_local! {
    static MESSAGE_HEIGHT_CACHE: std::cell::RefCell<HashMap<u64, f32>> =
        std::cell::RefCell::new(HashMap::new());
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
    message.text.len().hash(&mut hasher);
    message
        .thinking
        .as_ref()
        .map_or(0usize, String::len)
        .hash(&mut hasher);
    message.tools.len().hash(&mut hasher);
    for tool in &message.tools {
        tool.name.len().hash(&mut hasher);
        tool.input.len().hash(&mut hasher);
        tool.output
            .as_ref()
            .map_or(0usize, |(out, err)| out.len() ^ usize::from(*err))
            .hash(&mut hasher);
    }
    message.reply_time.is_some().hash(&mut hasher);
    width_bucket.hash(&mut hasher);
    last_assistant.hash(&mut hasher);
    show_header.hash(&mut hasher);
    hasher.finish()
}

#[derive(Clone)]
enum CachedMemoryBody {
    Markdown(Arc<str>),
    PrettyJson(Arc<str>),
}

#[derive(Clone)]
struct ParsedDiffPreview {
    path: String,
    added: usize,
    removed: usize,
    lines: Vec<(DiffLineKind, String)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DiffLineKind {
    Removed,
    Added,
}

type DiffCacheMap = HashMap<u64, (String, Option<Arc<ParsedDiffPreview>>)>;

thread_local! {
    static BASH_COMMAND_CACHE: RefCell<HashMap<u64, (String, Arc<str>)>> =
        RefCell::new(HashMap::new());
    static MEMORY_BODY_CACHE: RefCell<HashMap<u64, (String, CachedMemoryBody)>> =
        RefCell::new(HashMap::new());
    static DIFF_PREVIEW_CACHE: RefCell<DiffCacheMap> = RefCell::new(HashMap::new());
}

fn cached_diff_preview(tool_name: &str, input: &str) -> Option<Arc<ParsedDiffPreview>> {
    if !matches!(tool_name, "edit_file" | "write_file") {
        return None;
    }
    let key = hash_str(input);
    DIFF_PREVIEW_CACHE.with(|cache| {
        if let Some((cached_input, preview)) = cache.borrow().get(&key) {
            if cached_input == input {
                return preview.clone();
            }
        }
        let parsed = parse_diff_preview(tool_name, input).map(Arc::new);
        let mut cache = cache.borrow_mut();
        if cache.len() >= MAX_CHAT_PARSE_CACHE_ENTRIES {
            cache.clear();
        }
        cache.insert(key, (input.to_owned(), parsed.clone()));
        parsed
    })
}

fn parse_diff_preview(tool_name: &str, input: &str) -> Option<ParsedDiffPreview> {
    const MAX_DIFF_PREVIEW_LINES: usize = 80;
    let value = serde_json::from_str::<serde_json::Value>(input).ok()?;
    let path = ["path", "file_path", "filePath"]
        .iter()
        .find_map(|key| value.get(key).and_then(serde_json::Value::as_str))
        .unwrap_or("(未指定路径)")
        .to_string();
    let mut lines = Vec::new();
    let mut removed = 0usize;
    let mut added = 0usize;
    if tool_name == "edit_file" {
        let old_str = value
            .get("old_string")
            .or_else(|| value.get("oldString"))
            .and_then(serde_json::Value::as_str)?;
        let new_str = value
            .get("new_string")
            .or_else(|| value.get("newString"))
            .and_then(serde_json::Value::as_str)?;
        for line in old_str.lines() {
            removed += 1;
            if lines.len() < MAX_DIFF_PREVIEW_LINES {
                lines.push((DiffLineKind::Removed, line.to_string()));
            }
        }
        for line in new_str.lines() {
            added += 1;
            if lines.len() < MAX_DIFF_PREVIEW_LINES {
                lines.push((DiffLineKind::Added, line.to_string()));
            }
        }
    } else if tool_name == "write_file" {
        let content = value.get("content").and_then(serde_json::Value::as_str)?;
        for line in content.lines() {
            added += 1;
            if lines.len() < MAX_DIFF_PREVIEW_LINES {
                lines.push((DiffLineKind::Added, line.to_string()));
            }
        }
    } else {
        return None;
    }
    Some(ParsedDiffPreview {
        path,
        added,
        removed,
        lines,
    })
}

fn render_diff_card(ui: &mut egui::Ui, diff: &ParsedDiffPreview, t: &Tokens) {
    let added_bg = Color32::from_rgba_unmultiplied(63, 185, 80, 28);
    let removed_bg = Color32::from_rgba_unmultiplied(248, 81, 73, 28);
    egui::Frame::new()
        .fill(t.code_bg)
        .stroke(Stroke::new(1.0, t.border))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(&diff.path)
                        .monospace()
                        .size(theme::TEXT_SMALL)
                        .strong()
                        .color(t.text),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if diff.removed > 0 {
                        ui.label(
                            RichText::new(format!("-{}", diff.removed))
                                .monospace()
                                .size(theme::TEXT_SMALL)
                                .color(t.danger),
                        );
                    }
                    if diff.added > 0 {
                        ui.label(
                            RichText::new(format!("+{}", diff.added))
                                .monospace()
                                .size(theme::TEXT_SMALL)
                                .color(t.success),
                        );
                    }
                });
            });
            ui.add_space(4.0);
            egui::ScrollArea::vertical()
                .id_salt(("diff_preview", &diff.path, diff.added, diff.removed))
                .max_height(220.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    for (kind, line) in &diff.lines {
                        let (prefix, bg, fg) = match kind {
                            DiffLineKind::Removed => ("-", removed_bg, t.danger),
                            DiffLineKind::Added => ("+", added_bg, t.success),
                        };
                        egui::Frame::new()
                            .fill(bg)
                            .inner_margin(Margin::symmetric(6, 1))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(format!("{prefix} {line}"))
                                            .monospace()
                                            .size(theme::TEXT_SMALL)
                                            .color(fg),
                                    )
                                    .wrap(),
                                );
                            });
                    }
                    let total = diff.added + diff.removed;
                    if total > diff.lines.len() {
                        ui.add_space(3.0);
                        ui.label(
                            RichText::new(format!(
                                "… 还有 {} 行变更（切换「参数」或点击「查看完整内容」阅读全部）",
                                total - diff.lines.len()
                            ))
                            .size(theme::TEXT_SMALL)
                            .color(t.text_faint),
                        );
                    }
                });
        });
}

fn hash_str(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

fn cached_memory_body(text: &str) -> CachedMemoryBody {
    let key = hash_str(text);
    MEMORY_BODY_CACHE.with(|cache| {
        if let Some((cached_input, body)) = cache.borrow().get(&key) {
            if cached_input == text {
                return body.clone();
            }
        }
        let body = match serde_json::from_str::<serde_json::Value>(text) {
            Ok(serde_json::Value::String(body)) => CachedMemoryBody::Markdown(Arc::from(body)),
            Ok(value) if value.is_object() || value.is_array() => CachedMemoryBody::PrettyJson(
                Arc::from(serde_json::to_string_pretty(&value).unwrap_or_default()),
            ),
            _ => CachedMemoryBody::Markdown(Arc::from(text)),
        };
        let mut cache = cache.borrow_mut();
        if cache.len() >= MAX_CHAT_PARSE_CACHE_ENTRIES {
            cache.clear();
        }
        cache.insert(key, (text.to_owned(), body.clone()));
        body
    })
}

/// 将任意长文本折叠空白并截取前 `max_chars` 个字符，避免对大参数先全量 `split_whitespace().collect()`。
fn compact_preview_chars(input: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity(max_chars.min(input.len()));
    let mut count = 0usize;
    let mut need_space = false;
    let mut truncated = false;

    for ch in input.chars() {
        if ch.is_whitespace() {
            if count > 0 {
                need_space = true;
            }
            continue;
        }
        if need_space {
            if count >= max_chars {
                truncated = true;
                break;
            }
            out.push(' ');
            count += 1;
            need_space = false;
        }
        if count >= max_chars {
            truncated = true;
            break;
        }
        out.push(ch);
        count += 1;
    }

    if truncated {
        out.push('…');
    }
    out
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

/// 卡片内部的滚动条：只用一根细滑块，不画那条不透明的黑色轨道。
/// 实心滚动条的轨道用的是 `extreme_bg_color`，在卡片里会像一条黑边戳出来。
fn card_scroll(ui: &mut egui::Ui, t: &Tokens) {
    let mut scroll = ui.style().spacing.scroll;
    scroll.floating = true;
    scroll.floating_width = 6.0;
    // 悬停时不要涨到全局的 16px，否则滑块会盖住内容。
    scroll.bar_width = 8.0;
    scroll.floating_allocated_width = 12.0;
    // 滑块再往里收一点，避免贴着卡片边框和圆角。
    scroll.bar_outer_margin = 6.0;
    scroll.bar_inner_margin = 2.0;
    scroll.dormant_handle_opacity = 1.0;
    scroll.active_handle_opacity = 1.0;
    scroll.interact_handle_opacity = 1.0;
    scroll.dormant_background_opacity = 0.0;
    scroll.active_background_opacity = 0.0;
    scroll.interact_background_opacity = 0.0;
    scroll.handle_min_length = 20.0;
    ui.spacing_mut().scroll = scroll;
    ui.visuals_mut().widgets.inactive.bg_fill = t.border_strong;
}

struct ToolView<'a> {
    name: &'a str,
    input: &'a str,
    output: Option<&'a (String, bool)>,
}

/// 同一轮的工具调用收进一张可批量折叠的卡片，长输出使用预览和独立查看窗口。
#[allow(clippy::too_many_lines)]
fn tools_card(ui: &mut egui::Ui, tools: &[ToolView<'_>], salt: u64, t: &Tokens) {
    if tools.is_empty() {
        return;
    }
    let has_error = tools
        .iter()
        .any(|tool| matches!(tool.output, Some((_, true))));
    let all_done = tools.iter().all(|tool| tool.output.is_some());
    let all_bash = tools.iter().all(|tool| tool.name == "bash");

    egui::Frame::new()
        .fill(t.bg_panel)
        .stroke(Stroke::new(1.0_f32, t.border))
        .corner_radius(CornerRadius::same(11))
        .inner_margin(Margin::symmetric(11, 7))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let card_id = ui.make_persistent_id(("tool_calls", salt));
            let folded_id = card_id.with("folded");
            let mut folded = ui
                .data_mut(|d| d.get_persisted::<bool>(folded_id))
                .unwrap_or(tools.len() == 1);
            {
                let header = ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if has_error {
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                        ui.painter().circle_filled(rect.center(), 3.5, t.danger);
                    } else if all_done {
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                        ui.painter().circle_filled(rect.center(), 3.5, t.success);
                    } else {
                        crate::ui::activity_indicator(ui, theme::TEXT_SMALL, t.accent);
                    }
                    let (tool_icon_rect, _) =
                        ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                    icons::paint(
                        ui.painter(),
                        tool_icon_rect,
                        if all_bash {
                            Icon::Terminal
                        } else {
                            Icon::Wrench
                        },
                        t.text_dim,
                        1.4,
                    );
                    let title_text = if tools.len() == 1 {
                        let tool = &tools[0];
                        let summary = if all_bash {
                            compact_preview_chars(&bash_command(tool.input), 256)
                        } else {
                            summarize_input(tool.input)
                        };
                        crate::ui::fit_text(
                            ui,
                            &format!("{} · {}", tool.name, summary),
                            (ui.available_width() - 96.0).max(42.0),
                            &egui::FontId::proportional(theme::TEXT_SMALL),
                        )
                    } else if all_bash {
                        format!("bash · {} 个调用", tools.len())
                    } else {
                        format!("工具调用 · {} 个", tools.len())
                    };
                    ui.label(
                        RichText::new(title_text)
                            .size(theme::TEXT_SMALL)
                            .strong()
                            .color(t.text),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (chev_rect, _) =
                            ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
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
                        if all_done && !has_error && all_bash {
                            let (rect, response) =
                                ui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
                            icons::paint(ui.painter(), rect, Icon::Check, t.success, 1.7);
                            response.on_hover_text("全部完成");
                            return;
                        }
                        let (label, color) = if has_error {
                            ("有失败", t.danger)
                        } else if all_done {
                            ("完成", t.text_faint)
                        } else {
                            ("运行中", t.accent)
                        };
                        ui.label(RichText::new(label).size(theme::TEXT_SMALL).color(color));
                    });
                });
                let toggle =
                    ui.interact(header.response.rect, card_id.with("toggle"), Sense::click());
                if toggle.clicked() {
                    folded = !folded;
                    ui.data_mut(|d| d.insert_persisted(folded_id, folded));
                }
                toggle
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text(if folded {
                        "展开工具调用卡片"
                    } else {
                        "折叠工具调用卡片"
                    });
            }

            if folded {
                return;
            }
            ui.add_space(6.0);
            if tools.len() > 1 {
                ui.horizontal(|ui| {
                    let expand = ui.small_button("展开全部").clicked();
                    let collapse = ui.small_button("收起全部").clicked();
                    if expand || collapse {
                        for index in 0..tools.len() {
                            let id = card_id.with(index);
                            ui.data_mut(|data| data.insert_persisted(id, expand));
                        }
                    }
                });
            }
            card_scroll(ui, t);
            egui::ScrollArea::vertical()
                .id_salt(card_id)
                .min_scrolled_height(220.0)
                .max_height(360.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 7.0;
                    for (index, tool) in tools.iter().enumerate() {
                        if tools.len() == 1 {
                            tool_details(ui, tool, card_id.with(index), t);
                        } else {
                            tool_row(ui, tool, card_id.with(index), t);
                        }
                    }
                });
        });
    ui.add_space(2.0);
}

fn tool_row(ui: &mut egui::Ui, tool: &ToolView<'_>, id: egui::Id, t: &Tokens) {
    let open = ui.data_mut(|data| *data.get_persisted_mut_or_default::<bool>(id));
    let is_bash = tool.name == "bash";
    let command = if is_bash {
        bash_command(tool.input)
    } else {
        Arc::from(summarize_input(tool.input))
    };

    egui::Frame::new()
        .fill(if open {
            t.bg_elevated
        } else {
            Color32::TRANSPARENT
        })
        .corner_radius(CornerRadius::same(7))
        .inner_margin(Margin::symmetric(6, 4))
        .show(ui, |ui| {
            let header = ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    match tool.output {
                        Some((_, true)) => {
                            let (rect, _) =
                                ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                            ui.painter().circle_filled(rect.center(), 3.5, t.danger);
                        }
                        Some(_) => {
                            let (rect, _) =
                                ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                            ui.painter().circle_filled(rect.center(), 3.5, t.success);
                        }
                        None => {
                            crate::ui::activity_indicator(ui, theme::TEXT_SMALL, t.accent);
                        }
                    }
                    ui.label(
                        RichText::new(tool.name)
                            .size(theme::TEXT_SMALL)
                            .strong()
                            .color(t.text),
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
                        let (label, color) = match tool.output {
                            Some((_, true)) => ("失败", t.danger),
                            Some(_) => ("完成", t.text_dim),
                            None => ("运行中", t.text_dim),
                        };
                        ui.label(RichText::new(label).size(theme::TEXT_SMALL).color(color));
                    });
                });
                // 收起时保留单行命令预览。
                ui.add(
                    egui::Label::new(
                        RichText::new(command.as_ref())
                            .monospace()
                            .size(theme::TEXT_SMALL)
                            .color(t.text_dim),
                    )
                    .wrap_mode(if open {
                        egui::TextWrapMode::Wrap
                    } else {
                        egui::TextWrapMode::Truncate
                    }),
                );
            });
            let response = ui.interact(header.response.rect, id.with("toggle"), Sense::click());
            if response.clicked() {
                ui.data_mut(|data| data.insert_persisted(id, !open));
            }
            response
                .on_hover_cursor(CursorIcon::PointingHand)
                .on_hover_text(if open {
                    "点击收起参数与输出"
                } else {
                    "点击展开参数与输出"
                });

            if open {
                tool_details(ui, tool, id, t);
            }
        });
}

fn tool_details(ui: &mut egui::Ui, tool: &ToolView<'_>, id: egui::Id, t: &Tokens) {
    let is_bash = tool.name == "bash";
    let diff = cached_diff_preview(tool.name, tool.input);
    ui.add_space(6.0);
    if is_bash {
        let command = bash_command(tool.input);
        ui.push_id(id.with("command"), |ui| {
            crate::markdown::code_panel(ui, "bash", output_preview(&command), &command, t);
        });
        ui.add_space(4.0);
    }
    let has_output = tool.output.is_some();
    let tab_id = id.with("tool_tab_v2");
    // 0 = 变更 Diff（仅 edit_file/write_file），1 = 输出，2 = 参数
    let default_tab: u8 = if diff.is_some() {
        0
    } else if has_output {
        1
    } else {
        2
    };
    let mut active_tab = ui.data(|d| d.get_temp::<u8>(tab_id)).unwrap_or(default_tab);
    if active_tab == 0 && diff.is_none() {
        active_tab = if has_output { 1 } else { 2 };
    }
    if active_tab == 1 && !has_output {
        active_tab = if diff.is_some() { 0 } else { 2 };
    }
    if diff.is_some() || has_output {
        ui.horizontal(|ui| {
            if diff.is_some()
                && ui
                    .selectable_label(
                        active_tab == 0,
                        RichText::new("变更").size(theme::TEXT_SMALL),
                    )
                    .clicked()
            {
                active_tab = 0;
                ui.data_mut(|d| d.insert_temp(tab_id, 0u8));
            }
            if has_output
                && ui
                    .selectable_label(
                        active_tab == 1,
                        RichText::new("输出").size(theme::TEXT_SMALL),
                    )
                    .clicked()
            {
                active_tab = 1;
                ui.data_mut(|d| d.insert_temp(tab_id, 1u8));
            }
            if ui
                .selectable_label(
                    active_tab == 2,
                    RichText::new("参数").size(theme::TEXT_SMALL),
                )
                .clicked()
            {
                active_tab = 2;
                ui.data_mut(|d| d.insert_temp(tab_id, 2u8));
            }
        });
    }
    match active_tab {
        0 => {
            if let Some(diff) = diff.as_deref() {
                render_diff_card(ui, diff, t);
            }
        }
        1 => {
            if let Some((text, is_error)) = tool.output {
                code_section(
                    ui,
                    "输出",
                    text,
                    t,
                    if is_bash { "bash" } else { "text" },
                    if *is_error { t.danger } else { t.text_dim },
                );
            }
        }
        _ => {
            code_section(ui, "参数", tool.input, t, "json", t.text_dim);
        }
    }
}

/// 从 bash 的 JSON 参数中取出完整 command；解析失败时退回原始输入。
fn bash_command(input: &str) -> Arc<str> {
    let key = hash_str(input);
    BASH_COMMAND_CACHE.with(|cache| {
        if let Some((cached_input, command)) = cache.borrow().get(&key) {
            if cached_input == input {
                return Arc::clone(command);
            }
        }
        let command: Arc<str> = serde_json::from_str::<serde_json::Value>(input)
            .ok()
            .and_then(|value| {
                value
                    .get("command")
                    .and_then(|command| command.as_str())
                    .map(Arc::from)
            })
            .unwrap_or_else(|| Arc::from(input));
        let mut cache = cache.borrow_mut();
        if cache.len() >= MAX_CHAT_PARSE_CACHE_ENTRIES {
            cache.clear();
        }
        cache.insert(key, (input.to_owned(), Arc::clone(&command)));
        command
    })
}

fn code_section(
    ui: &mut egui::Ui,
    label: &str,
    text: &str,
    t: &Tokens,
    lang: &str,
    color: Color32,
) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(theme::TEXT_SMALL).color(color));
        if ui.small_button("查看完整内容").clicked() {
            let viewer = OutputViewer {
                lang: lang.to_owned(),
                formatted: serde_json::from_str::<serde_json::Value>(text)
                    .ok()
                    .filter(|v| v.is_object() || v.is_array())
                    .and_then(|v| serde_json::to_string_pretty(&v).ok()),
                title: label.to_owned(),
                text: std::sync::Arc::from(text),
            };
            ui.ctx()
                .data_mut(|data| data.insert_temp(output_viewer_id(), viewer));
        }
    });
    let preview = output_preview(text);
    ui.push_id((label, ui.next_auto_id()), |ui| {
        crate::markdown::code_panel(ui, lang, preview, text, t);
    });
    if preview.len() < text.len() {
        ui.label(
            RichText::new("已显示内容预览，点击「查看完整内容」阅读全部")
                .size(theme::TEXT_SMALL)
                .color(t.text_faint),
        );
    }
}

fn output_preview(text: &str) -> &str {
    let by_chars = text
        .char_indices()
        .nth(1200)
        .map_or(text.len(), |(index, _)| index);
    let by_lines = text
        .match_indices('\n')
        .nth(11)
        .map_or(text.len(), |(index, _)| index);
    &text[..by_chars.min(by_lines)]
}

#[derive(Clone)]
struct OutputViewer {
    lang: String,
    formatted: Option<String>,
    title: String,
    text: std::sync::Arc<str>,
}

fn output_viewer_id() -> egui::Id {
    egui::Id::new("tool_output_viewer")
}

pub fn show_output_viewer(ctx: &egui::Context, t: &Tokens) {
    let viewer = ctx.data(|data| data.get_temp::<OutputViewer>(output_viewer_id()));
    let Some(viewer) = viewer else {
        return;
    };
    let mut open = true;
    egui::Window::new(format!("完整{}", viewer.title))
        .id(output_viewer_id())
        .open(&mut open)
        .default_pos(
            ctx.content_rect().center()
                - Vec2::new(380.0, 260.0).min(ctx.content_rect().size() * 0.5),
        )
        .frame(
            egui::Frame::new()
                .inner_margin(12)
                .corner_radius(10)
                .fill(t.bg_panel)
                .stroke(Stroke::new(1.0, t.border_strong)),
        )
        .default_size([760.0, 520.0])
        .resizable(true)
        .show(ctx, |ui| {
            card_scroll(ui, t);
            crate::markdown::code_panel_virtualized(
                ui,
                if viewer.formatted.is_some() {
                    "json"
                } else {
                    &viewer.lang
                },
                viewer.formatted.as_deref().unwrap_or(&viewer.text),
                &viewer.text,
                t,
            );
        });
    if !open {
        ctx.data_mut(|data| data.remove::<OutputViewer>(output_viewer_id()));
    }
}

fn summarize_input(input: &str) -> String {
    compact_preview_chars(input, 64)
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
}

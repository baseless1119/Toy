use eframe::egui::{
    self, Align2, CornerRadius, CursorIcon, FontId, Margin, Rect, RichText, Sense, Stroke,
    TextEdit, Vec2,
};
use runtime::SessionSummary;

use crate::app::ToyApp;
use crate::theme::{self, Tokens};
use crate::ui::icons::{self, Icon};
use crate::ui::{divider, humanize_time, SIDEBAR_WIDTH};

pub fn expanded(app: &ToyApp, ctx: &egui::Context) -> bool {
    app.sidebar_open
        .unwrap_or(ctx.content_rect().width() >= 1100.0)
}

#[allow(clippy::too_many_lines)]
pub fn show(app: &mut ToyApp, ui: &mut egui::Ui) {
    if !expanded(app, ui.ctx()) {
        return;
    }
    let t = theme::tokens(app.settings.theme);
    egui::Panel::left("sessions")
        .resizable(true)
        .default_size(SIDEBAR_WIDTH)
        .size_range(232.0..=380.0)
        .frame(egui::Frame::new().fill(t.bg_sidebar).inner_margin(Margin {
            left: 14,
            right: 14,
            top: 12,
            bottom: 10,
        }))
        .show(ui, |ui| {
            // 顶部品牌栏 + 打开项目快捷入口（替代原冗余的左侧窄栏）。
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::hover());
                if let Some(texture) = crate::icon::ui_icon_texture(ui.ctx()) {
                    egui::Image::new((texture.id(), texture.size_vec2())).paint_at(ui, rect);
                } else {
                    icons::paint(
                        ui.painter(),
                        Rect::from_center_size(rect.center(), Vec2::splat(16.0)),
                        Icon::Sparkle,
                        t.accent,
                        1.4,
                    );
                }
                ui.label(RichText::new("Toy").size(15.0).strong().color(t.text));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if crate::ui::icon_button_sized(ui, Icon::Folder, 28.0, &t)
                        .on_hover_text("打开项目")
                        .clicked()
                    {
                        app.open_project_dialog();
                    }
                });
            });
            ui.add_space(8.0);
            search_box(app, ui, &t);
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("项目")
                        .size(theme::TEXT_UI)
                        .strong()
                        .color(t.text),
                );
                ui.label(
                    RichText::new(app.projects.len().to_string())
                        .size(theme::TEXT_SMALL)
                        .color(t.text_faint),
                );
            });
            ui.add_space(4.0);
            divider(ui, &t);
            if app.any_turn_running() {
                ui.label(
                    RichText::new(format!(
                        "{} 个会话正在运行，可切换项目继续对话",
                        app.turns.len()
                    ))
                    .size(theme::TEXT_SMALL)
                    .color(t.accent),
                );
                ui.add_space(6.0);
            }
            let footer_height = 42.0;
            let tree_height = (ui.available_height() - footer_height).max(40.0);
            egui::ScrollArea::vertical()
                .id_salt("project_tree")
                .max_height(tree_height)
                .auto_shrink([false, false])
                .show(ui, |ui| project_tree(app, ui, &t));

            ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                ui.horizontal(|ui| {
                    if crate::ui::action_button(ui, Icon::Settings, "设置", false, &t)
                        .on_hover_text("打开偏好与接口设置")
                        .clicked()
                    {
                        app.open_settings(0);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let next_mode = match app.settings.theme {
                            crate::settings::ThemeMode::Dark => crate::settings::ThemeMode::Light,
                            crate::settings::ThemeMode::Light => crate::settings::ThemeMode::Dark,
                        };
                        let icon = match app.settings.theme {
                            crate::settings::ThemeMode::Dark => Icon::Sun,
                            crate::settings::ThemeMode::Light => Icon::Moon,
                        };
                        if crate::ui::icon_button_sized(ui, icon, 28.0, &t)
                            .on_hover_text(match next_mode {
                                crate::settings::ThemeMode::Light => "切换浅色主题",
                                crate::settings::ThemeMode::Dark => "切换深色主题",
                            })
                            .clicked()
                        {
                            app.settings.theme = next_mode;
                            app.draft.theme = next_mode;
                            theme::apply(ui.ctx(), next_mode);
                            let _ = app.settings.save();
                        }
                        let update_snap = crate::updater::snapshot();
                        let update_available = update_snap.updated_binary.is_some()
                            || update_snap.info.as_ref().is_some_and(|info| info.available);
                        if update_available {
                            let badge = egui::Button::new(
                                RichText::new("有更新")
                                    .size(theme::TEXT_SMALL)
                                    .color(t.accent),
                            )
                            .fill(t.accent_soft)
                            .stroke(Stroke::new(1.0_f32, t.accent))
                            .corner_radius(CornerRadius::same(10))
                            .min_size(Vec2::new(0.0, 20.0));
                            if ui
                                .add(badge)
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .on_hover_text("发现新版本，点击前往「关于」查看或更新")
                                .clicked()
                            {
                                app.open_settings(6);
                            }
                        } else {
                            ui.label(
                                RichText::new(
                                    env!("CARGO_PKG_VERSION")
                                        .split('-')
                                        .next()
                                        .unwrap_or_default(),
                                )
                                .size(theme::TEXT_SMALL)
                                .color(t.text_faint),
                            )
                            .on_hover_text(env!("CARGO_PKG_VERSION"));
                        }
                    });
                });
                divider(ui, &t);
            });

            let rect = ui.max_rect();
            ui.painter().vline(
                rect.right() + 13.5,
                rect.y_range(),
                Stroke::new(1.0_f32, t.border),
            );
        });
}

#[derive(Clone, Copy)]
enum ProjectAction {
    Open,
    Toggle,
    NewSession,
    Remove,
}

enum SidebarAction {
    OpenProject(std::path::PathBuf),
    ToggleProject {
        root: std::path::PathBuf,
        collapsed: bool,
    },
    NewSession {
        root: std::path::PathBuf,
        has_sessions: bool,
    },
    RelocateProject(std::path::PathBuf),
    ForkPendingToCurrent(std::path::PathBuf),
    RemoveProject(std::path::PathBuf),
    SelectSession {
        root: std::path::PathBuf,
        session_id: String,
    },
    RenameSession {
        root: std::path::PathBuf,
        session_id: String,
    },
    DeleteSession {
        root: std::path::PathBuf,
        session_id: String,
    },
    TogglePinSession {
        root: std::path::PathBuf,
        session_id: String,
        pinned: bool,
    },
    CopySessionId(String),
}

fn project_tree(app: &mut ToyApp, ui: &mut egui::Ui, t: &Tokens) {
    if app.projects.is_empty() {
        ui.add_space(18.0);
        ui.label(
            RichText::new("打开项目后，会话会显示在这里")
                .size(theme::TEXT_SMALL)
                .color(t.text_faint),
        );
        return;
    }
    let query = app.session_filter.trim().to_lowercase();
    app.refresh_session_body_matches(&query);
    let now = unix_now_secs();
    let mut visible = false;
    let mut pending: Option<SidebarAction> = None;

    for project in &app.projects {
        let root = &project.root;
        let path = crate::projects::display_path(root);
        let path_matches = query.is_empty() || path.to_lowercase().contains(&query);
        let has_matching_session = project.sessions.iter().any(|session| {
            session.title.to_lowercase().contains(&query)
                || app.session_body_snippet(root, &session.id).is_some()
        });
        if !path_matches && !has_matching_session {
            continue;
        }
        visible = true;
        let collapsed = query.is_empty() && {
            let root_key = root.to_string_lossy();
            app.settings
                .collapsed_projects
                .iter()
                .any(|entry| entry == root_key.as_ref())
        };
        let action = ui
            .push_id(root, |ui| project_header(app, ui, project, collapsed, t))
            .inner;
        if let Some(action) = action {
            pending = Some(match action {
                ProjectAction::Open => SidebarAction::OpenProject(root.clone()),
                ProjectAction::Toggle => SidebarAction::ToggleProject {
                    root: root.clone(),
                    collapsed,
                },
                ProjectAction::NewSession => SidebarAction::NewSession {
                    root: root.clone(),
                    has_sessions: !project.sessions.is_empty(),
                },
                ProjectAction::Remove => SidebarAction::RemoveProject(root.clone()),
            });
            break;
        }
        if !collapsed {
            let session_filter = if path_matches { "" } else { query.as_str() };
            let session_action = ui
                .indent(("project_sessions", root), |ui| {
                    if let Some(error) = &project.error {
                        unavailable_project_hint(app, ui, root, error, t)
                    } else if project.sessions.is_empty() {
                        ui.label(
                            RichText::new("还没有会话，点击 + 新建")
                                .size(theme::TEXT_SMALL)
                                .color(t.text_faint),
                        );
                        None
                    } else {
                        session_list(app, ui, root, &project.sessions, session_filter, now, t)
                    }
                })
                .inner;
            if let Some(action) = session_action {
                pending = Some(action);
                break;
            }
        }
        ui.add_space(8.0);
    }

    if let Some(action) = pending {
        apply_sidebar_action(app, ui.ctx(), action);
        return;
    }
    if !visible {
        ui.label(
            RichText::new("没有匹配的项目或会话")
                .size(theme::TEXT_SMALL)
                .color(t.text_faint),
        );
    }
}

fn unavailable_project_hint(
    app: &ToyApp,
    ui: &mut egui::Ui,
    root: &std::path::Path,
    error: &str,
    t: &Tokens,
) -> Option<SidebarAction> {
    ui.label(RichText::new(error).size(theme::TEXT_SMALL).color(t.danger));
    if root.is_dir() {
        return None;
    }
    let pending_count = app.session_cache.pending_count_for(root);
    let can_fork_to_current = pending_count > 0
        && app
            .project_root
            .as_deref()
            .is_some_and(|current| current != root && current.is_dir());
    let mut action = None;
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
        if mini_recovery_button(ui, "重新定位", t).clicked() {
            action = Some(SidebarAction::RelocateProject(root.to_path_buf()));
        }
        if can_fork_to_current
            && mini_recovery_button(ui, &format!("移入当前 ({pending_count})"), t).clicked()
        {
            action = Some(SidebarAction::ForkPendingToCurrent(root.to_path_buf()));
        }
        if mini_recovery_button(ui, "移除", t).clicked() {
            action = Some(SidebarAction::RemoveProject(root.to_path_buf()));
        }
    });
    action
}

fn mini_recovery_button(ui: &mut egui::Ui, label: &str, t: &Tokens) -> egui::Response {
    ui.add(
        egui::Button::new(
            RichText::new(label)
                .size(theme::TEXT_SMALL)
                .color(t.text_dim),
        )
        .fill(t.bg_elevated)
        .stroke(Stroke::new(1.0_f32, t.border))
        .corner_radius(CornerRadius::same(6)),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
}

fn apply_sidebar_action(app: &mut ToyApp, ctx: &egui::Context, action: SidebarAction) {
    match action {
        SidebarAction::OpenProject(root) => {
            app.activate_project(&root);
        }
        SidebarAction::ToggleProject { root, collapsed } => {
            app.set_project_collapsed(&root, !collapsed);
        }
        SidebarAction::NewSession { root, has_sessions } => {
            let already_open = app.project_root.as_ref() == Some(&root);
            if app.activate_project(&root) && (already_open || has_sessions) {
                app.new_session();
            }
        }
        SidebarAction::RelocateProject(root) => {
            app.begin_relocate_project(&root);
        }
        SidebarAction::ForkPendingToCurrent(root) => {
            app.fork_pending_sessions_to_current(&root);
        }
        SidebarAction::RemoveProject(root) => {
            app.pending_remove_project = Some(root);
        }
        SidebarAction::SelectSession { root, session_id } => {
            if app.activate_project(&root) {
                app.select_session(&session_id);
            }
        }
        SidebarAction::RenameSession { root, session_id } => {
            if app.activate_project(&root) {
                app.begin_rename_session(&session_id);
            }
        }
        SidebarAction::DeleteSession { root, session_id } => {
            if app.activate_project(&root) {
                app.pending_delete_session = Some(session_id);
            }
        }
        SidebarAction::TogglePinSession {
            root,
            session_id,
            pinned,
        } => {
            app.toggle_pin_session(&root, &session_id, pinned);
        }
        SidebarAction::CopySessionId(session_id) => {
            ctx.copy_text(session_id);
            app.status = "已复制会话 ID".to_string();
        }
    }
}

#[allow(clippy::too_many_lines)]
fn project_header(
    app: &ToyApp,
    ui: &mut egui::Ui,
    project: &crate::projects::ProjectWorkspace,
    collapsed: bool,
    t: &Tokens,
) -> Option<ProjectAction> {
    let root = &project.root;
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 32.0), Sense::click());
    let selected = app.project_root.as_ref() == Some(root);
    let hovered = response.contains_pointer();
    if selected || hovered {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(8),
            if selected {
                t.accent_soft
            } else {
                t.bg_elevated
            },
        );
    }
    let center = rect.center().y;
    let toggle_rect =
        Rect::from_center_size(egui::pos2(rect.left() + 12.0, center), Vec2::splat(20.0));
    let new_rect =
        Rect::from_center_size(egui::pos2(rect.right() - 36.0, center), Vec2::splat(22.0));
    let remove_rect =
        Rect::from_center_size(egui::pos2(rect.right() - 12.0, center), Vec2::splat(22.0));
    let toggle = crate::ui::icon_button_at(
        ui,
        toggle_rect,
        ui.make_persistent_id("fold"),
        if collapsed {
            Icon::ChevronRight
        } else {
            Icon::ChevronDown
        },
        false,
        t,
    )
    .on_hover_text(if collapsed {
        "展开项目"
    } else {
        "折叠项目"
    });
    icons::paint(
        ui.painter(),
        Rect::from_center_size(egui::pos2(rect.left() + 31.0, center), Vec2::splat(14.0)),
        Icon::Folder,
        if selected { t.accent } else { t.text_dim },
        1.4,
    );
    let running = app.turns.keys().filter(|(path, _)| path == root).count();
    let show_actions = hovered || selected;
    let right_margin = if show_actions { 54.0 } else { 42.0 };
    let name = root.file_name().map_or_else(
        || crate::projects::display_path(root),
        |name| name.to_string_lossy().into_owned(),
    );
    ui.painter().text(
        egui::pos2(rect.left() + 44.0, center),
        Align2::LEFT_CENTER,
        fit_title(ui, &name, (rect.width() - 44.0 - right_margin).max(10.0)),
        FontId::proportional(theme::TEXT_UI),
        if selected || hovered {
            t.text
        } else {
            t.text_dim
        },
    );

    let mut action = None;
    if toggle.clicked() {
        action = Some(ProjectAction::Toggle);
    }

    if show_actions {
        let new = crate::ui::icon_button_at(
            ui,
            new_rect,
            ui.make_persistent_id("new"),
            Icon::Plus,
            false,
            t,
        )
        .on_hover_text("在此项目新建对话；其他会话继续运行");
        let remove = crate::ui::icon_button_at(
            ui,
            remove_rect,
            ui.make_persistent_id("remove"),
            Icon::Close,
            false,
            t,
        )
        .on_hover_text("从列表移除，保留文件、会话和后台任务");
        if action.is_none() {
            if new.clicked() {
                action = Some(ProjectAction::NewSession);
            } else if remove.clicked() {
                action = Some(ProjectAction::Remove);
            }
        }
    } else {
        let count = project.sessions.len().to_string();
        let badge_pos = egui::pos2(rect.right() - 36.0, center - 9.0);
        project_badge(ui, badge_pos, &count, running > 0, t);
    }

    if action.is_none()
        && response.clicked()
        && ![toggle_rect, new_rect, remove_rect].iter().any(|zone| {
            show_actions
                && ui.input(|input| {
                    input
                        .pointer
                        .hover_pos()
                        .is_some_and(|pos| zone.contains(pos))
                })
        })
        && !ui.input(|input| {
            input
                .pointer
                .hover_pos()
                .is_some_and(|pos| toggle_rect.contains(pos))
        })
    {
        action = Some(ProjectAction::Open);
    }
    response
        .on_hover_text(crate::projects::display_path(root))
        .on_hover_cursor(CursorIcon::PointingHand);
    action
}

fn project_badge(ui: &egui::Ui, pos: egui::Pos2, label: &str, running: bool, t: &Tokens) -> f32 {
    let color = if running { t.accent } else { t.text_faint };
    let galley = ui.painter().layout_no_wrap(
        label.to_owned(),
        FontId::proportional(theme::TEXT_SMALL),
        color,
    );
    let extra = if running { 18.0 } else { 12.0 };
    let width = (galley.size().x + extra).max(24.0);
    let rect = Rect::from_min_size(pos, Vec2::new(width, 18.0));
    ui.painter().rect_filled(
        rect,
        CornerRadius::same(9),
        if running {
            t.accent_soft
        } else {
            t.bg_elevated
        },
    );
    if running {
        ui.painter()
            .circle_filled(egui::pos2(pos.x + 8.0, rect.center().y), 2.5, t.accent);
        ui.painter().galley(
            egui::pos2(pos.x + 14.0, rect.center().y - galley.size().y / 2.0),
            galley,
            color,
        );
    } else {
        ui.painter().galley(
            egui::pos2(
                rect.center().x - galley.size().x / 2.0,
                rect.center().y - galley.size().y / 2.0,
            ),
            galley,
            color,
        );
    }
    width
}

fn search_box(app: &mut ToyApp, ui: &mut egui::Ui, t: &Tokens) {
    egui::Frame::new()
        .fill(t.bg_panel)
        .stroke(Stroke::new(1.0_f32, t.border))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                icons::paint(ui.painter(), rect, Icon::Search, t.text_faint, 1.4);
                ui.add_space(3.0);
                ui.add(
                    TextEdit::singleline(&mut app.session_filter)
                        .id(egui::Id::new("session_search"))
                        .frame(egui::Frame::NONE)
                        .hint_text(
                            RichText::new("搜索项目、标题或正文")
                                .size(theme::TEXT_SMALL)
                                .color(t.text_faint),
                        )
                        .desired_width(f32::INFINITY),
                );
            });
        });
    if app.focus_session_search {
        ui.ctx()
            .memory_mut(|memory| memory.request_focus(egui::Id::new("session_search")));
        app.focus_session_search = false;
    }
}

fn session_list(
    app: &ToyApp,
    ui: &mut egui::Ui,
    root: &std::path::Path,
    summaries: &[SessionSummary],
    filter: &str,
    now: i64,
    t: &Tokens,
) -> Option<SidebarAction> {
    let mut matched = false;
    let mut current_bucket = None;
    for summary in summaries {
        let title_matches = filter.is_empty() || summary.title.to_lowercase().contains(filter);
        let snippet = if filter.is_empty() || title_matches {
            None
        } else {
            app.session_body_snippet(root, &summary.id)
        };
        if !title_matches && snippet.is_none() {
            continue;
        }
        matched = true;
        let bucket = bucket_of(summary.pinned, summary.updated_at, now);
        if current_bucket != Some(bucket) {
            if current_bucket.is_some() {
                ui.add_space(7.0);
            }
            ui.add_space(4.0);
            ui.label(
                RichText::new(bucket_label(bucket))
                    .size(theme::TEXT_SMALL)
                    .color(t.text_faint),
            );
            ui.add_space(3.0);
            current_bucket = Some(bucket);
        }
        if let Some(action) = session_row(app, ui, root, summary, snippet, t) {
            return Some(action);
        }
    }
    if !matched {
        ui.add_space(18.0);
        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new("没有匹配的会话")
                    .size(theme::TEXT_SMALL)
                    .color(t.text_faint),
            );
        });
    }
    None
}

#[allow(clippy::too_many_lines)]
fn session_row(
    app: &ToyApp,
    ui: &mut egui::Ui,
    root: &std::path::Path,
    summary: &SessionSummary,
    snippet: Option<&str>,
    t: &Tokens,
) -> Option<SidebarAction> {
    let width = ui.available_width();
    let row_height = if snippet.is_some() { 46.0 } else { 32.0 };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, row_height), Sense::click());
    let selected = app.project_root.as_deref() == Some(root)
        && app.current_id.as_deref() == Some(summary.id.as_str());
    // contains_pointer 不受操作按钮遮挡影响，鼠标移入按钮时悬停状态不会丢失。
    let hovered = response.contains_pointer();

    if selected {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(8), t.accent_soft);
        ui.painter().rect_filled(
            Rect::from_min_size(
                egui::pos2(rect.left() + 4.0, rect.center().y - 8.0),
                Vec2::new(2.5, 16.0),
            ),
            CornerRadius::same(2),
            t.accent,
        );
    } else if hovered {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(8), t.bg_elevated);
    }

    let title_y = if snippet.is_some() {
        rect.top() + 15.0
    } else {
        rect.center().y
    };
    let mut x = rect.left() + 13.0;
    if summary.pinned {
        icons::paint(
            ui.painter(),
            Rect::from_center_size(egui::pos2(x + 5.0, title_y), Vec2::splat(11.5)),
            Icon::Pin,
            t.accent,
            1.35,
        );
        x += 16.0;
    }
    if summary.parent_id.is_some() {
        icons::paint(
            ui.painter(),
            Rect::from_center_size(egui::pos2(x + 5.0, title_y + 1.0), Vec2::splat(12.0)),
            Icon::Branch,
            t.text_faint,
            1.3,
        );
        x += 17.0;
    }

    let key = (root.to_path_buf(), summary.id.clone());
    let session_running = app.turns.contains_key(&key);
    let session_failed = !session_running && app.failed_sessions.contains(&key);
    let session_unread = !session_running && !session_failed && app.unread_sessions.contains(&key);
    let delete_zone = if hovered && !session_running {
        Some(Rect::from_center_size(
            egui::pos2(rect.right() - 17.0, title_y),
            Vec2::splat(24.0),
        ))
    } else {
        None
    };
    let rename_zone = if hovered {
        Some(Rect::from_center_size(
            egui::pos2(rect.right() - 43.0, title_y),
            Vec2::splat(24.0),
        ))
    } else {
        None
    };
    let title_width = (rect.right() - x - 68.0).max(0.0);
    let title = fit_title(ui, &summary.title, title_width);
    let title_color = if selected || hovered || session_unread {
        t.text
    } else {
        t.text_dim
    };
    ui.painter().text(
        egui::pos2(x, title_y),
        Align2::LEFT_CENTER,
        title,
        FontId::proportional(theme::TEXT_UI),
        title_color,
    );

    if let Some(snippet) = snippet {
        let snippet_width = (rect.right() - x - 12.0).max(0.0);
        let fitted = fit_text_with_size(ui, snippet, snippet_width, theme::TEXT_SMALL);
        ui.painter().text(
            egui::pos2(x, rect.bottom() - 12.0),
            Align2::LEFT_CENTER,
            fitted,
            FontId::proportional(theme::TEXT_SMALL),
            t.text_faint,
        );
    }

    if session_running {
        let spinner_rect =
            Rect::from_center_size(egui::pos2(rect.right() - 15.0, title_y), Vec2::splat(13.0));
        crate::ui::paint_activity_indicator(ui, spinner_rect, t.accent);
    } else if !hovered {
        let time_right = if session_failed || session_unread {
            let dot_color = if session_failed { t.danger } else { t.accent };
            ui.painter()
                .circle_filled(egui::pos2(rect.right() - 12.0, title_y), 3.0, dot_color);
            rect.right() - 21.0
        } else {
            rect.right() - 12.0
        };
        ui.painter().text(
            egui::pos2(time_right, title_y),
            Align2::RIGHT_CENTER,
            humanize_time(summary.updated_at),
            FontId::proportional(theme::TEXT_SMALL),
            t.text_faint,
        );
    }

    let mut delete_clicked = false;
    let mut rename_clicked = false;
    if let Some(zone) = rename_zone {
        let rename = crate::ui::icon_button_at(
            ui,
            zone,
            ui.make_persistent_id(("rename_session", root, &summary.id)),
            Icon::Edit,
            false,
            t,
        );
        rename_clicked = rename.clicked();
        rename.on_hover_text("重命名会话");
    }
    if let Some(zone) = delete_zone {
        let delete = crate::ui::icon_button_at(
            ui,
            zone,
            ui.make_persistent_id(("delete_session", root, &summary.id)),
            Icon::Trash,
            true,
            t,
        );
        delete_clicked = delete.clicked();
        delete.on_hover_text("删除会话");
    }

    if rename_clicked {
        return Some(SidebarAction::RenameSession {
            root: root.to_path_buf(),
            session_id: summary.id.clone(),
        });
    }

    if delete_clicked {
        return Some(SidebarAction::DeleteSession {
            root: root.to_path_buf(),
            session_id: summary.id.clone(),
        });
    }

    let mut menu_action = None;
    response.context_menu(|ui| {
        let pin_label = if summary.pinned {
            "取消置顶"
        } else {
            "置顶会话"
        };
        if ui.button(pin_label).clicked() {
            menu_action = Some(SidebarAction::TogglePinSession {
                root: root.to_path_buf(),
                session_id: summary.id.clone(),
                pinned: !summary.pinned,
            });
            ui.close();
        }
        if ui.button("复制会话 ID").clicked() {
            menu_action = Some(SidebarAction::CopySessionId(summary.id.clone()));
            ui.close();
        }
    });
    if menu_action.is_some() {
        return menu_action;
    }

    let pointer_over_actions = [delete_zone, rename_zone]
        .into_iter()
        .flatten()
        .any(|zone| {
            ui.input(|input| {
                input
                    .pointer
                    .hover_pos()
                    .is_some_and(|pos| zone.contains(pos))
            })
        });
    let action = if response.double_clicked() {
        Some(SidebarAction::RenameSession {
            root: root.to_path_buf(),
            session_id: summary.id.clone(),
        })
    } else if response.clicked() && !pointer_over_actions {
        Some(SidebarAction::SelectSession {
            root: root.to_path_buf(),
            session_id: summary.id.clone(),
        })
    } else {
        None
    };
    if let Some(snippet) = snippet {
        response
            .on_hover_text(snippet)
            .on_hover_cursor(CursorIcon::PointingHand);
    } else {
        response.on_hover_cursor(CursorIcon::PointingHand);
    }
    ui.add_space(2.0);
    action
}

fn fit_title(ui: &egui::Ui, title: &str, max_width: f32) -> String {
    fit_text_with_size(ui, title, max_width, theme::TEXT_UI)
}

fn fit_text_with_size(ui: &egui::Ui, text: &str, max_width: f32, size: f32) -> String {
    crate::ui::fit_text(ui, text, max_width, &FontId::proportional(size))
}

fn unix_now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| {
            i64::try_from(duration.as_secs()).unwrap_or(i64::MAX)
        })
}

fn bucket_of(pinned: bool, timestamp: i64, now: i64) -> u8 {
    if pinned {
        return 0;
    }
    let delta = now.saturating_sub(timestamp);
    if delta < 86_400 {
        1
    } else if delta < 172_800 {
        2
    } else {
        3
    }
}

fn bucket_label(bucket: u8) -> &'static str {
    match bucket {
        0 => "置顶",
        1 => "今天",
        2 => "昨天",
        _ => "更早",
    }
}

#[cfg(test)]
mod tests {
    use super::{bucket_label, bucket_of};

    #[test]
    fn pinned_sessions_always_group_into_pinned_bucket() {
        let now = 1_000_000;
        assert_eq!(bucket_of(true, 1, now), 0);
        assert_eq!(bucket_label(0), "置顶");
        assert_eq!(bucket_of(false, now - 60, now), 1);
        assert_eq!(bucket_label(1), "今天");
        assert_eq!(bucket_of(false, now - 100_000, now), 2);
        assert_eq!(bucket_label(2), "昨天");
        assert_eq!(bucket_of(false, now - 300_000, now), 3);
        assert_eq!(bucket_label(3), "更早");
    }
}

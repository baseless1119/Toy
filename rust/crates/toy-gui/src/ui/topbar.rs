use eframe::egui::{self, Align, CornerRadius, FontId, Layout, Margin, RichText, Stroke, Vec2};

use crate::app::ToyApp;
use crate::theme;
use crate::ui::icons::{self, Icon};
use crate::ui::{fit_text, icon_button};

pub fn show(app: &mut ToyApp, ui: &mut egui::Ui) {
    crate::updater::start_silent_check_if_needed(
        ui.ctx().clone(),
        crate::updater::UpdaterNetConfig::from_settings(&app.settings),
    );
    let t = theme::tokens(app.settings.theme);
    egui::Panel::top("topbar")
        .frame(egui::Frame::new().fill(t.bg_app).inner_margin(Margin {
            left: 16,
            right: 16,
            top: 9,
            bottom: 9,
        }))
        .show(ui, |ui| {
            header(app, ui, &t);
            if app.any_turn_running() {
                let status = if app.running {
                    "当前对话生成中".to_string()
                } else {
                    app.turns
                        .values()
                        .find(|turn| !app.is_viewing_turn(turn))
                        .map_or_else(
                            || "后台生成中".to_string(),
                            |turn| format!("「{}」后台生成中", turn.session_title),
                        )
                };
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    crate::ui::activity_indicator(ui, 12.0, t.accent);
                    let text = fit_text(
                        ui,
                        &status,
                        ui.available_width(),
                        &FontId::proportional(theme::TEXT_SMALL),
                    );
                    ui.label(
                        RichText::new(text)
                            .size(theme::TEXT_SMALL)
                            .color(t.text_dim),
                    )
                    .on_hover_text(status);
                });
            }
            if let Some(diagnostics) = app
                .current_skill_diagnostics()
                .filter(|items| !items.is_empty())
            {
                ui.collapsing("Skills 来源／信任诊断（非会话历史）", |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(140.0)
                        .show(ui, |ui| {
                            for diagnostic in diagnostics {
                                ui.monospace(diagnostic.to_string());
                            }
                        });
                });
            }
            let mut clear_error = false;
            let mut clear_warning = false;
            if let Some(error) = app.error.as_deref() {
                ui.add_space(7.0);
                banner(ui, &t, error, true, || clear_error = true);
            } else if let Some(warning) = app.font_warning.as_deref() {
                ui.add_space(7.0);
                banner(ui, &t, warning, false, || clear_warning = true);
            }
            if clear_error {
                app.error = None;
            }
            if clear_warning {
                app.font_warning = None;
            }
            let rect = ui.max_rect();
            ui.painter().hline(
                (rect.left() - 16.0)..=(rect.right() + 16.0),
                rect.bottom() + 8.5,
                Stroke::new(1.0_f32, t.border),
            );
        });
}

#[allow(clippy::too_many_lines)]
fn header(app: &mut ToyApp, ui: &mut egui::Ui, t: &theme::Tokens) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let expanded = crate::ui::sidebar::expanded(app, ui.ctx());
        if icon_button(ui, Icon::Sidebar, expanded, t)
            .on_hover_text(if expanded {
                "收起项目侧栏"
            } else {
                "展开项目侧栏"
            })
            .clicked()
        {
            app.sidebar_open = Some(!expanded);
        }
        if !expanded {
            if icon_button(ui, Icon::Folder, false, t)
                .on_hover_text("打开项目")
                .clicked()
            {
                app.open_project_dialog();
            }
            if icon_button(ui, Icon::Settings, false, t)
                .on_hover_text("设置")
                .clicked()
            {
                app.open_settings(0);
            }
        }
        let right_reserve = if !app.running && app.checkpoint_count > 0 {
            224.0
        } else {
            152.0
        };
        let title_width = (ui.available_width() - right_reserve).max(0.0);
        ui.allocate_ui_with_layout(
            Vec2::new(title_width, 30.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if app.project_root.is_some() {
                    let (icon_rect, _) =
                        ui.allocate_exact_size(Vec2::splat(14.0), egui::Sense::hover());
                    icons::paint(ui.painter(), icon_rect, Icon::Folder, t.text_faint, 1.4);
                }
                let name = app.project_root.as_ref().map_or_else(
                    || "未打开项目".to_string(),
                    |root| {
                        root.file_name().map_or_else(
                            || crate::projects::display_path(root),
                            |name| name.to_string_lossy().into_owned(),
                        )
                    },
                );
                let title = current_title(app);
                let project_width = if title.is_some() {
                    (title_width * 0.36).max(48.0)
                } else {
                    (title_width - 24.0).max(0.0)
                };
                let label = fit_text(
                    ui,
                    &name,
                    project_width,
                    &FontId::proportional(theme::TEXT_UI),
                );
                let response = ui.label(
                    RichText::new(label)
                        .size(theme::TEXT_UI)
                        .color(if title.is_some() { t.text_dim } else { t.text }),
                );
                response.on_hover_text(app.project_root.as_ref().map_or_else(
                    || "通过左侧文件夹按钮打开项目".to_string(),
                    |root| crate::projects::display_path(root),
                ));
                if let Some(title) = title {
                    ui.label(
                        RichText::new("/")
                            .size(theme::TEXT_UI)
                            .color(t.border_strong),
                    );
                    let label = fit_text(
                        ui,
                        &title,
                        ui.available_width(),
                        &FontId::proportional(theme::TEXT_UI),
                    );
                    ui.label(
                        RichText::new(label)
                            .size(theme::TEXT_UI)
                            .strong()
                            .color(t.text),
                    )
                    .on_hover_text(title);
                }
            },
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if topbar_pill_button(ui, Icon::Search, command_label(), t)
                .on_hover_text("打开命令面板")
                .clicked()
            {
                app.palette_open = true;
                app.palette_query.clear();
                app.palette_index = 0;
                app.palette_focus = true;
            }
            if icon_button(ui, Icon::Copy, false, t)
                .on_hover_text("复制整段对话")
                .clicked()
            {
                let text = app.conversation_text();
                if !text.is_empty() {
                    ui.ctx().copy_text(text);
                    app.status = "已复制整段对话".to_string();
                }
            }
            if !app.running
                && app.checkpoint_count > 0
                && topbar_pill_button(ui, Icon::Undo, "撤销改动", t)
                    .on_hover_text(format!(
                        "撤销本会话最近一次代码修改（共 {} 个检查点）",
                        app.checkpoint_count
                    ))
                    .clicked()
            {
                app.undo_last_file_checkpoint();
            }
        });
    });
}

fn topbar_pill_button(
    ui: &mut egui::Ui,
    icon: Icon,
    label: &str,
    t: &theme::Tokens,
) -> egui::Response {
    let font = FontId::proportional(theme::TEXT_SMALL);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, t.text_dim);
    let width = galley.size().x + 36.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 30.0), egui::Sense::click());
    let hovered = response.hovered();
    ui.painter().rect_filled(
        rect,
        CornerRadius::same(8),
        if hovered { t.bg_elevated } else { t.bg_panel },
    );
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(8),
        Stroke::new(1.0_f32, if hovered { t.border_strong } else { t.border }),
        egui::StrokeKind::Inside,
    );
    let fg = if hovered { t.text } else { t.text_dim };
    icons::paint(
        ui.painter(),
        egui::Rect::from_center_size(
            egui::pos2(rect.left() + 15.0, rect.center().y),
            Vec2::splat(13.0),
        ),
        icon,
        fg,
        1.5,
    );
    ui.painter().galley(
        egui::pos2(rect.left() + 26.0, rect.center().y - galley.size().y / 2.0),
        galley,
        fg,
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn command_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "⌘K 命令"
    } else {
        "Ctrl+K 命令"
    }
}

fn current_title(app: &ToyApp) -> Option<String> {
    if let Some(session) = &app.session {
        if let Some(title) = session
            .meta
            .title
            .as_ref()
            .filter(|title| !title.trim().is_empty())
        {
            return Some(title.clone());
        }
    }
    let id = app.current_id.as_ref()?;
    app.sessions
        .iter()
        .find(|summary| &summary.id == id)
        .map(|summary| summary.title.clone())
}

fn banner(
    ui: &mut egui::Ui,
    t: &theme::Tokens,
    message: &str,
    is_error: bool,
    mut dismiss: impl FnMut(),
) {
    let accent = if is_error { t.danger } else { t.warning };
    let fill = if is_error {
        t.danger_soft
    } else {
        t.bg_elevated
    };
    let id = ui.make_persistent_id(("banner_details", is_error, message));
    let mut open = ui.data(|data| data.get_temp::<bool>(id).unwrap_or(false));
    egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, accent))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(10, 7))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(15.0), egui::Sense::hover());
                icons::paint(ui.painter(), rect, Icon::Warning, accent, 1.4);
                let width = (ui.available_width() - 174.0).max(0.0);
                let summary = message.lines().next().unwrap_or(message);
                let text = fit_text(ui, summary, width, &FontId::proportional(theme::TEXT_SMALL));
                ui.add_sized(
                    [width, 22.0],
                    egui::Label::new(RichText::new(text).size(theme::TEXT_SMALL).color(t.text))
                        .truncate(),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if crate::ui::icon_button_sized(ui, Icon::Close, 22.0, t)
                        .on_hover_text("关闭提示")
                        .clicked()
                    {
                        dismiss();
                    }
                    if ui
                        .small_button("复制")
                        .on_hover_text("复制完整信息")
                        .clicked()
                    {
                        ui.ctx().copy_text(message.to_string());
                    }
                    if ui
                        .small_button(if open { "收起" } else { "详情" })
                        .clicked()
                    {
                        open = !open;
                    }
                });
            });
            if open {
                ui.add_space(6.0);
                egui::ScrollArea::vertical()
                    .id_salt(id)
                    .max_height(180.0)
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(message).size(theme::TEXT_SMALL).color(t.text),
                            )
                            .wrap()
                            .selectable(true),
                        );
                    });
            }
        });
    ui.data_mut(|data| data.insert_temp(id, open));
}

use eframe::egui::{
    self, Align, CornerRadius, CursorIcon, Layout, Margin, RichText, Sense, Stroke, TextEdit, Vec2,
};

use crate::app::ToyApp;
use crate::theme;
use crate::ui::icons::{self, Icon};
use crate::worker::{PlanStep, PlanStepStatus};

pub fn show(app: &mut ToyApp, ctx: &egui::Context) {
    crate::ui::chat::show_output_viewer(ctx, &theme::tokens(app.settings.theme));
    plan_approval_modal(app, ctx);
    open_project_window(app, ctx);
    delete_session_window(app, ctx);
    delete_message_window(app, ctx);
    rename_session_window(app, ctx);
    edit_message_window(app, ctx);
    archived_window(app, ctx);
    command_palette(app, ctx);
    file_picker_window(app, ctx);
    remove_project_modal(app, ctx);
}

fn plan_approval_modal(app: &mut ToyApp, ctx: &egui::Context) {
    if app.pending_plans.is_empty() {
        return;
    }
    let title = {
        let key = &app.pending_plans[0].key;
        app.sessions
            .iter()
            .find(|summary| summary.id == key.1)
            .map_or_else(|| "对话".to_string(), |summary| summary.title.clone())
    };
    let t = theme::tokens(app.settings.theme);
    let mut approve = false;
    let mut reject = false;
    let mut remove_step = None;
    let mut add_step = false;
    let steps = &mut app.pending_plans[0].steps;
    let valid = !steps.is_empty() && steps.iter().all(|step| !step.title.trim().is_empty());
    egui::Modal::new(egui::Id::new("plan_approval_dialog")).show(ctx, |ui| {
        ui.set_width(560.0);
        ui.label(
            RichText::new("AI 提交了执行计划")
                .size(15.0)
                .strong()
                .color(t.text),
        );
        ui.add_space(4.0);
        ui.label(
            RichText::new(format!("会话：{title}"))
                .size(theme::TEXT_SMALL)
                .color(t.text_dim),
        );
        ui.add_space(10.0);
        ui.label(
            RichText::new(format!(
                "共 {} 步，可以直接修改、删除或添加步骤，确认后按修改后的计划执行。",
                steps.len()
            ))
            .size(theme::TEXT_SMALL)
            .color(t.text_faint),
        );
        ui.add_space(6.0);
        remove_step = plan_steps_editor(ui, steps, &t);
        ui.add_space(2.0);
        if crate::ui::ghost_button(ui, "+ 添加步骤", true, &t).clicked() {
            add_step = true;
        }
        ui.add_space(8.0);
        ui.label(
            RichText::new(
                "批准后，Toy 会在每轮结束时要求 AI 核对计划并自动继续。需要人工确认或测试的环节不会阻塞流程，AI 会自行判断后继续。",
            )
            .size(theme::TEXT_SMALL)
            .color(t.text_dim),
        );
        ui.add_space(14.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let button = egui::Button::new(
                RichText::new("批准并开始")
                    .size(theme::TEXT_UI)
                    .color(egui::Color32::WHITE),
            )
            .fill(if valid { t.accent } else { t.text_faint })
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::same(8))
            .min_size(Vec2::new(96.0, 30.0));
            approve = ui
                .add_enabled(valid, button)
                .on_hover_cursor(CursorIcon::PointingHand)
                .clicked();
            reject = crate::ui::ghost_button(ui, "拒绝", true, &t).clicked();
        });
    });
    if add_step {
        steps.push(PlanStep {
            id: runtime::new_session_id(),
            title: String::new(),
            status: PlanStepStatus::Pending,
        });
    }
    if let Some(index) = remove_step {
        if index < steps.len() {
            steps.remove(index);
        }
    }
    let valid_after = !steps.is_empty() && steps.iter().all(|step| !step.title.trim().is_empty());
    if approve {
        if valid_after {
            app.resolve_plan_approval(true);
        } else {
            app.status = "计划步骤不能为空".into();
        }
    } else if reject {
        app.resolve_plan_approval(false);
    }
}

fn plan_steps_editor(
    ui: &mut egui::Ui,
    steps: &mut [PlanStep],
    t: &theme::Tokens,
) -> Option<usize> {
    let mut remove_step = None;
    egui::ScrollArea::vertical()
        .id_salt("plan_approval_steps")
        .max_height(320.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for (index, step) in steps.iter_mut().enumerate() {
                ui.horizontal_top(|ui| {
                    ui.label(
                        RichText::new(format!("{}.", index + 1))
                            .size(theme::TEXT_UI)
                            .color(t.text_faint),
                    );
                    ui.add(
                        TextEdit::multiline(&mut step.title)
                            .desired_width(f32::INFINITY)
                            .desired_rows(1)
                            .margin(Margin::symmetric(8, 5)),
                    );
                    if crate::ui::ghost_button(ui, "移除", true, t).clicked() {
                        remove_step = Some(index);
                    }
                });
                ui.add_space(3.0);
            }
        });
    if steps.is_empty() {
        ui.add_space(4.0);
        ui.label(
            RichText::new("计划至少要保留一个步骤")
                .size(theme::TEXT_SMALL)
                .color(t.danger),
        );
    }
    remove_step
}

fn remove_project_modal(app: &mut ToyApp, ctx: &egui::Context) {
    let Some(root) = app.pending_remove_project.clone() else {
        return;
    };
    let t = theme::tokens(app.settings.theme);
    let mut confirm = false;
    let mut cancel = false;
    let response = egui::Modal::new(egui::Id::new("remove_project_dialog")).show(ctx, |ui| {
        ui.set_width(420.0);
        ui.label(
            RichText::new("确定移除项目吗？")
                .size(15.0)
                .strong()
                .color(t.text),
        );
        ui.add_space(8.0);
        ui.add(
            egui::Label::new(
                RichText::new(crate::projects::display_path(&root))
                    .size(theme::TEXT_SMALL)
                    .color(t.text),
            )
            .wrap(),
        );
        ui.add_space(8.0);
        ui.label(
            RichText::new(
                "仅从项目列表移除，项目文件和会话存档都会保留，正在运行的后台任务会继续。",
            )
            .size(theme::TEXT_SMALL)
            .color(t.text_dim),
        );
        ui.add_space(14.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            confirm = crate::ui::danger_button(ui, "移除", Vec2::new(72.0, 30.0), &t).clicked();
            cancel = crate::ui::ghost_button(ui, "取消", true, &t).clicked();
        });
    });
    if confirm {
        app.pending_remove_project = None;
        app.remove_project(&root);
    } else if cancel || response.should_close() {
        app.pending_remove_project = None;
    }
}

fn open_project_dialog_copy(
    relocating: Option<&std::path::Path>,
) -> (&'static str, String, &'static str) {
    if let Some(old) = relocating {
        (
            "重新定位项目",
            format!(
                "原目录不可用：{}。选择迁移后的文件夹后，将更新列表项并迁移未保存的暂存会话。",
                crate::projects::display_path(old)
            ),
            "定位",
        )
    } else {
        (
            "打开项目",
            "选择项目文件夹，或输入绝对路径。Toy 会在此目录中读写文件。".to_owned(),
            "打开",
        )
    }
}

fn submit_open_project_dialog(app: &mut ToyApp, relocating: Option<&std::path::Path>) {
    let path = app.project_input.trim().to_string();
    if path.is_empty() {
        app.open_project_error = Some("请选择文件夹或填写项目路径".into());
        return;
    }
    let ok = if let Some(old_root) = relocating {
        app.relocate_project(old_root, std::path::Path::new(&path))
    } else {
        app.open_project(std::path::Path::new(&path))
    };
    if ok {
        app.open_project_open = false;
    }
}

fn open_project_window(app: &mut ToyApp, ctx: &egui::Context) {
    if !app.open_project_open {
        return;
    }
    let t = theme::tokens(app.settings.theme);
    let relocating = app.pending_relocate_project.clone();
    let (title, description, confirm_label) = open_project_dialog_copy(relocating.as_deref());
    let mut open = app.open_project_open;
    let mut confirm = false;
    let mut cancel = false;
    egui::Window::new(title)
        .id(egui::Id::new("open_project_dialog"))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .default_width(500.0)
        .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
        .show(ctx, |ui| {
            ui.label(
                RichText::new(description)
                    .size(theme::TEXT_SMALL)
                    .color(t.text_dim),
            );
            ui.add_space(10.0);
            let response = ui.add(
                TextEdit::singleline(&mut app.project_input)
                    .desired_width(f32::INFINITY)
                    .margin(Margin::symmetric(10, 7))
                    .hint_text(
                        RichText::new("例如 D:\\Projects\\my-app")
                            .size(theme::TEXT_SMALL)
                            .color(t.text_faint),
                    ),
            );
            if response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                confirm = true;
            }
            ui.add_space(8.0);
            if ui
                .add_enabled(
                    app.project_picker.is_none(),
                    egui::Button::new("浏览文件夹…"),
                )
                .clicked()
            {
                app.start_project_picker(ctx);
            }
            if app.project_picker.is_some() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("正在选择文件夹…");
                });
            }
            if let Some(error) = &app.open_project_error {
                ui.label(RichText::new(error).size(theme::TEXT_SMALL).color(t.danger));
            }
            if relocating.is_none() {
                confirm |= recent_projects(app, ui, &t);
            }
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if crate::ui::filled_button(ui, confirm_label, Vec2::new(72.0, 30.0), &t)
                        .clicked()
                    {
                        confirm = true;
                    }
                    if crate::ui::ghost_button(ui, "取消", true, &t).clicked() {
                        cancel = true;
                    }
                });
            });
        });
    app.open_project_open = open && !cancel;
    if !app.open_project_open {
        app.pending_relocate_project = None;
    }
    if confirm {
        submit_open_project_dialog(app, relocating.as_deref());
    }
    if cancel {
        app.cancel_relocate_project();
    }
}

fn recent_projects(app: &mut ToyApp, ui: &mut egui::Ui, t: &theme::Tokens) -> bool {
    let mut chosen = false;
    if !app.settings.recent_projects.is_empty() {
        ui.add_space(14.0);
        ui.label(
            RichText::new("最近项目")
                .size(theme::TEXT_SMALL)
                .color(t.text_faint),
        );
        ui.add_space(4.0);
        let recent = app.settings.recent_projects.clone();
        egui::ScrollArea::vertical()
            .id_salt("recent_projects")
            .max_height(240.0)
            .show(ui, |ui| {
                for path in recent {
                    let (rect, row) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width(), 32.0),
                        egui::Sense::click(),
                    );
                    if row.hovered() {
                        ui.painter()
                            .rect_filled(rect, CornerRadius::same(7), t.bg_elevated);
                    }
                    icons::paint(
                        ui.painter(),
                        egui::Rect::from_center_size(
                            egui::pos2(rect.left() + 14.0, rect.center().y),
                            Vec2::splat(14.0),
                        ),
                        Icon::Folder,
                        t.text_dim,
                        1.4,
                    );
                    ui.painter().text(
                        egui::pos2(rect.left() + 28.0, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        crate::projects::readable_path(&path),
                        egui::FontId::proportional(theme::TEXT_SMALL),
                        t.text_dim,
                    );
                    if row.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        app.project_input = crate::projects::readable_path(&path);
                        chosen = true;
                    }
                }
            });
    }

    chosen
}

fn edit_message_window(app: &mut ToyApp, ctx: &egui::Context) {
    if app.editing_message.is_none() {
        return;
    }
    let t = theme::tokens(app.settings.theme);
    let is_user = app.editing_is_user();
    let is_memory = app.editing_is_memory();
    let mut open = true;
    let mut confirm = false;
    let mut cancel = false;
    egui::Window::new(if is_user {
        "编辑提问"
    } else if is_memory {
        "编辑压缩记忆"
    } else {
        "编辑回答"
    })
    .open(&mut open)
    .collapsible(false)
    .resizable(true)
    .default_width(640.0)
    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
    .show(ctx, |ui| {
        ui.label(
            RichText::new(if is_user {
                "保留原对话，从编辑点创建新分支并发送。Codex 会新建远端会话，并以历史文本携带此前上下文；不会撤销文件修改。"
            } else if is_memory {
                "修改后会立即写入本地会话存档，后续对话会使用这段记忆作为上下文。"
            } else {
                "修改后会写入本地会话存档，后续对话会使用修改后的内容作为上下文。"
            })
            .size(theme::TEXT_SMALL)
            .color(t.text_dim),
        );
        ui.add_space(8.0);
        egui::ScrollArea::vertical()
            .id_salt("edit_message_scroll")
            .max_height(360.0)
            .show(ui, |ui| {
                ui.add(
                    TextEdit::multiline(&mut app.edit_buffer)
                        .desired_width(f32::INFINITY)
                        .desired_rows(10)
                        .margin(Margin::symmetric(10, 8)),
                );
            });
        if let Some(error) = &app.edit_error {
            ui.add_space(6.0);
            ui.label(RichText::new(error).size(theme::TEXT_SMALL).color(t.danger));
        }
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = if is_user {
                    "创建分支并发送"
                } else {
                    "保存"
                };
                if crate::ui::filled_button(ui, label, Vec2::new(72.0, 30.0), &t).clicked() {
                    confirm = true;
                }
                if crate::ui::ghost_button(ui, "取消", true, &t).clicked() {
                    cancel = true;
                }
            });
        });
        let shortcut = ui.input(|input| {
            (input.modifiers.command || input.modifiers.ctrl) && input.key_pressed(egui::Key::Enter)
        });
        if shortcut {
            confirm = true;
        }
    });
    if confirm {
        app.save_edit_message();
    } else if cancel || !open {
        app.cancel_edit();
    }
}

fn archived_window(app: &mut ToyApp, ctx: &egui::Context) {
    if !app.archived_open {
        return;
    }
    let t = theme::tokens(app.settings.theme);
    let mut open = true;
    let mut branch = None;
    egui::Window::new("早期对话（已压缩）")
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_width(760.0)
        .default_height(580.0)
        .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
        .show(ctx, |ui| {
            ui.label(
                RichText::new(
                    "这些消息已不再发送给模型，但完整保留在本地会话文件里。\
                     可以从任意一条消息开新分支继续。",
                )
                .size(theme::TEXT_SMALL)
                .color(t.text_dim),
            );
            ui.add_space(10.0);
            egui::ScrollArea::vertical()
                .id_salt("archived_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if app.archived_messages.is_empty() {
                        ui.label(
                            RichText::new("没有可查看的早期消息")
                                .size(theme::TEXT_SMALL)
                                .color(t.text_faint),
                        );
                        return;
                    }
                    for message in &app.archived_messages {
                        if crate::ui::chat::render_archived_message(ui, message, &t) {
                            branch = Some(message.source_index);
                        }
                    }
                });
        });
    if let Some(index) = branch {
        app.branch_from_archived(index);
    } else if !open {
        app.close_archived();
    }
}

fn delete_session_window(app: &mut ToyApp, ctx: &egui::Context) {
    let Some(id) = app.pending_delete_session.clone() else {
        return;
    };
    let t = theme::tokens(app.settings.theme);
    let mut open = true;
    let mut confirm = false;
    let mut cancel = false;
    egui::Window::new("删除会话")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .default_width(400.0)
        .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(18.0), egui::Sense::hover());
                icons::paint(ui.painter(), rect, Icon::Warning, t.danger, 1.5);
                ui.add_space(4.0);
                ui.label(
                    RichText::new("确定删除这个会话吗？")
                        .size(theme::TEXT_UI)
                        .color(t.text),
                );
            });
            ui.add_space(6.0);
            ui.label(
                RichText::new("本地 session 文件会一并删除，此操作不可撤销。")
                    .size(theme::TEXT_SMALL)
                    .color(t.text_dim),
            );
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if crate::ui::danger_button(ui, "删除", Vec2::new(64.0, 30.0), &t).clicked() {
                        confirm = true;
                    }
                    if crate::ui::ghost_button(ui, "取消", true, &t).clicked() {
                        cancel = true;
                    }
                });
            });
        });
    if confirm {
        app.delete_session(&id);
        app.pending_delete_session = None;
    } else if cancel || !open {
        app.pending_delete_session = None;
    }
}

fn delete_message_window(app: &mut ToyApp, ctx: &egui::Context) {
    let Some((session_id, index)) = app.pending_delete_message.clone() else {
        return;
    };
    let t = theme::tokens(app.settings.theme);
    let mut open = true;
    let mut confirm = false;
    let mut cancel = false;
    egui::Window::new("删除回答")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .default_width(400.0)
        .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(18.0), egui::Sense::hover());
                icons::paint(ui.painter(), rect, Icon::Warning, t.danger, 1.5);
                ui.add_space(4.0);
                ui.label(
                    RichText::new("确定删除这条回答吗？")
                        .size(theme::TEXT_UI)
                        .color(t.text),
                );
            });
            ui.add_space(6.0);
            ui.label(
                RichText::new("这条回答会从本地会话存档中删除，操作不可撤销。")
                    .size(theme::TEXT_SMALL)
                    .color(t.text_dim),
            );
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if crate::ui::danger_button(ui, "删除", Vec2::new(64.0, 30.0), &t).clicked() {
                        confirm = true;
                    }
                    if crate::ui::ghost_button(ui, "取消", true, &t).clicked() {
                        cancel = true;
                    }
                });
            });
        });
    if confirm {
        // 只删除当前会话里的那条消息，避免切会话后误删。
        if app.current_id.as_deref() == Some(session_id.as_str()) {
            app.delete_message(index);
        }
        app.pending_delete_message = None;
    } else if cancel || !open {
        app.pending_delete_message = None;
    }
}

fn rename_session_window(app: &mut ToyApp, ctx: &egui::Context) {
    if app.pending_rename_session.is_none() {
        return;
    }
    let t = theme::tokens(app.settings.theme);
    let mut open = true;
    let mut confirm = false;
    let mut cancel = false;
    // 首次弹出时水平居中、垂直略偏上，避免贴在左上角。
    let screen = ctx.input(eframe::egui::InputState::content_rect);
    let default_pos = egui::pos2(
        screen.center().x - 210.0,
        screen.top() + screen.height() * 0.24,
    );
    egui::Window::new("重命名会话")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .default_pos(default_pos)
        .default_width(420.0)
        .show(ctx, |ui| {
            ui.label(
                RichText::new("新的标题只保存在本地会话文件中。")
                    .size(theme::TEXT_SMALL)
                    .color(t.text_dim),
            );
            ui.add_space(8.0);
            let response = ui.add(
                TextEdit::singleline(&mut app.rename_buffer)
                    .desired_width(f32::INFINITY)
                    .margin(Margin::symmetric(10, 7))
                    .hint_text(
                        RichText::new("会话标题")
                            .size(theme::TEXT_SMALL)
                            .color(t.text_faint),
                    ),
            );
            if response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                confirm = true;
            }
            if let Some(error) = &app.rename_error {
                ui.add_space(6.0);
                ui.label(RichText::new(error).size(theme::TEXT_SMALL).color(t.danger));
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if crate::ui::filled_button(ui, "保存", Vec2::new(72.0, 30.0), &t).clicked() {
                        confirm = true;
                    }
                    if crate::ui::ghost_button(ui, "取消", true, &t).clicked() {
                        cancel = true;
                    }
                });
            });
            if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                cancel = true;
            }
        });
    if confirm {
        app.save_rename_session();
    } else if cancel || !open {
        app.cancel_rename_session();
    }
}

#[derive(Clone, Copy)]
enum PaletteAction {
    NewSession,
    OpenProject,
    FocusSearch,
    FileReference,
    CompactSession,
    UndoCheckpoint,
    OpenSettings,
    ToggleTheme,
    ToggleThinking,
    ToggleSendKey,
    ToggleSidebar,
    CopyConversation,
    CopyStatusReport,
    ClearInput,
    Regenerate,
    Stop,
}

struct PaletteCommand {
    label: &'static str,
    hint: &'static str,
    action: PaletteAction,
}

fn palette_commands(app: &ToyApp) -> Vec<PaletteCommand> {
    let mut items = vec![
        PaletteCommand {
            label: "新建对话",
            hint: "Ctrl+N",
            action: PaletteAction::NewSession,
        },
        PaletteCommand {
            label: "打开项目…",
            hint: "",
            action: PaletteAction::OpenProject,
        },
        PaletteCommand {
            label: "聚焦会话搜索",
            hint: "Ctrl+F",
            action: PaletteAction::FocusSearch,
        },
        PaletteCommand {
            label: "引用项目文件…",
            hint: "Ctrl+P",
            action: PaletteAction::FileReference,
        },
    ];
    if !app.running && app.session.is_some() {
        items.push(PaletteCommand {
            label: "压缩当前会话上下文",
            hint: "Compact",
            action: PaletteAction::CompactSession,
        });
    }
    if !app.running && app.checkpoint_count > 0 {
        items.push(PaletteCommand {
            label: "撤销上次代码改动",
            hint: "Undo",
            action: PaletteAction::UndoCheckpoint,
        });
    }
    items.extend([
        PaletteCommand {
            label: "打开设置…",
            hint: "Settings",
            action: PaletteAction::OpenSettings,
        },
        PaletteCommand {
            label: "切换深色 / 浅色主题",
            hint: "Theme",
            action: PaletteAction::ToggleTheme,
        },
        PaletteCommand {
            label: "切换显示思考过程",
            hint: "Thinking",
            action: PaletteAction::ToggleThinking,
        },
        PaletteCommand {
            label: "切换发送快捷键（Enter / Ctrl+Enter）",
            hint: "Keybind",
            action: PaletteAction::ToggleSendKey,
        },
        PaletteCommand {
            label: "展开 / 收起项目侧栏",
            hint: "Sidebar",
            action: PaletteAction::ToggleSidebar,
        },
        PaletteCommand {
            label: "复制整段对话",
            hint: "",
            action: PaletteAction::CopyConversation,
        },
        PaletteCommand {
            label: "复制会话状态与用量报告",
            hint: "/status",
            action: PaletteAction::CopyStatusReport,
        },
    ]);
    if !app.input.is_empty() {
        items.push(PaletteCommand {
            label: "清空当前输入框",
            hint: "",
            action: PaletteAction::ClearInput,
        });
    }
    if app.any_turn_running() {
        items.push(PaletteCommand {
            label: "停止生成",
            hint: "",
            action: PaletteAction::Stop,
        });
    } else {
        items.push(PaletteCommand {
            label: "重新生成上一条回答",
            hint: "",
            action: PaletteAction::Regenerate,
        });
    }
    items
}

#[allow(clippy::too_many_lines)]
fn command_palette(app: &mut ToyApp, ctx: &egui::Context) {
    if !app.palette_open {
        return;
    }
    let t = theme::tokens(app.settings.theme);
    let items = palette_commands(app);
    let query = app.palette_query.trim().to_lowercase();
    let filtered = items
        .iter()
        .enumerate()
        .filter(|(_, item)| {
            query.is_empty()
                || item.label.to_lowercase().contains(&query)
                || item.hint.to_lowercase().contains(&query)
        })
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    if app.palette_index >= filtered.len() {
        app.palette_index = filtered.len().saturating_sub(1);
    }

    let mut chosen = None;
    egui::Window::new("命令面板")
        .title_bar(false)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_TOP, Vec2::new(0.0, 96.0))
        .frame(
            egui::Frame::new()
                .fill(t.bg_panel)
                .stroke(Stroke::new(1.0_f32, t.border_strong))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::same(10)),
        )
        .show(ctx, |ui| {
            ui.set_width(440.0);
            let response = ui.add_sized(
                [ui.available_width(), 34.0],
                TextEdit::singleline(&mut app.palette_query)
                    .frame(egui::Frame::NONE)
                    .hint_text(
                        RichText::new("搜索命令…")
                            .size(theme::TEXT_UI)
                            .color(t.text_faint),
                    ),
            );
            if app.palette_focus {
                response.request_focus();
                app.palette_focus = false;
            }
            ui.add_space(4.0);
            crate::ui::divider(ui, &t);

            if filtered.is_empty() {
                ui.add_space(10.0);
                ui.label(
                    RichText::new("没有匹配的命令")
                        .size(theme::TEXT_SMALL)
                        .color(t.text_faint),
                );
                ui.add_space(10.0);
            }
            for (position, item_index) in filtered.iter().enumerate() {
                let item = &items[*item_index];
                let selected = position == app.palette_index;
                let (rect, row) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 32.0), Sense::click());
                if selected {
                    ui.painter()
                        .rect_filled(rect, CornerRadius::same(7), t.accent_soft);
                } else if row.hovered() {
                    ui.painter()
                        .rect_filled(rect, CornerRadius::same(7), t.bg_elevated);
                }
                ui.painter().text(
                    egui::pos2(rect.left() + 10.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    item.label,
                    egui::FontId::proportional(theme::TEXT_UI),
                    if selected { t.text } else { t.text_dim },
                );
                if !item.hint.is_empty() {
                    ui.painter().text(
                        egui::pos2(rect.right() - 10.0, rect.center().y),
                        egui::Align2::RIGHT_CENTER,
                        item.hint,
                        egui::FontId::proportional(theme::TEXT_SMALL),
                        t.text_faint,
                    );
                }
                if row.clicked() {
                    chosen = Some(*item_index);
                }
                ui.add_space(1.0);
            }
            ui.add_space(4.0);
            ui.label(
                RichText::new("↑↓ 选择 · Enter 执行 · Esc 关闭")
                    .size(theme::TEXT_SMALL)
                    .color(t.text_faint),
            );
        });

    let (up, down, enter) = ctx.input(|input| {
        (
            input.key_pressed(egui::Key::ArrowUp),
            input.key_pressed(egui::Key::ArrowDown),
            input.key_pressed(egui::Key::Enter),
        )
    });
    if up && !filtered.is_empty() {
        app.palette_index = app.palette_index.saturating_sub(1);
    }
    if down && !filtered.is_empty() {
        app.palette_index = (app.palette_index + 1).min(filtered.len() - 1);
    }
    if enter && !filtered.is_empty() {
        chosen = Some(filtered[app.palette_index]);
    }

    if let Some(index) = chosen {
        let action = items[index].action;
        app.palette_open = false;
        run_palette_action(app, ctx, action);
    }
}

fn run_palette_action(app: &mut ToyApp, ctx: &egui::Context, action: PaletteAction) {
    match action {
        PaletteAction::NewSession => app.new_session(),
        PaletteAction::OpenProject => app.open_project_dialog(),
        PaletteAction::FocusSearch => {
            app.sidebar_open = Some(true);
            app.focus_session_search = true;
        }
        PaletteAction::FileReference => app.open_file_picker(),
        PaletteAction::CompactSession => {
            app.force_compact();
        }
        PaletteAction::UndoCheckpoint => app.undo_last_file_checkpoint(),
        PaletteAction::OpenSettings => app.open_settings(0),
        PaletteAction::ToggleTheme => {
            let next = match app.settings.theme {
                crate::settings::ThemeMode::Dark => crate::settings::ThemeMode::Light,
                crate::settings::ThemeMode::Light => crate::settings::ThemeMode::Dark,
            };
            app.settings.theme = next;
            app.draft.theme = next;
            theme::apply(ctx, next);
            let _ = app.settings.save();
            app.status = match next {
                crate::settings::ThemeMode::Dark => "已切换为深色主题".into(),
                crate::settings::ThemeMode::Light => "已切换为浅色主题".into(),
            };
        }
        PaletteAction::ToggleThinking => {
            app.settings.show_thinking = !app.settings.show_thinking;
            app.draft.show_thinking = app.settings.show_thinking;
            let _ = app.settings.save();
            app.status = if app.settings.show_thinking {
                "已开启显示思考过程".into()
            } else {
                "已隐藏思考过程".into()
            };
        }
        PaletteAction::ToggleSendKey => {
            app.settings.send_with_ctrl_enter = !app.settings.send_with_ctrl_enter;
            app.draft.send_with_ctrl_enter = app.settings.send_with_ctrl_enter;
            let _ = app.settings.save();
            app.status = if app.settings.send_with_ctrl_enter {
                "已切换为 Ctrl+Enter 发送".into()
            } else {
                "已切换为 Enter 发送".into()
            };
        }
        PaletteAction::ToggleSidebar => {
            let expanded = crate::ui::sidebar::expanded(app, ctx);
            app.sidebar_open = Some(!expanded);
        }
        PaletteAction::CopyConversation => {
            let text = app.conversation_text();
            if text.is_empty() {
                app.status = "当前没有可复制的内容".to_string();
            } else {
                ctx.copy_text(text);
                app.status = "已复制整段对话".to_string();
            }
        }
        PaletteAction::CopyStatusReport => {
            let report = app.session_status_report();
            ctx.copy_text(report);
            app.status = "已复制会话状态与用量报告".to_string();
        }
        PaletteAction::ClearInput => {
            app.input.clear();
            app.status = "已清空输入框".to_string();
        }
        PaletteAction::Regenerate => app.regenerate_last(),
        PaletteAction::Stop => app.stop_active_turn(),
    }
}

/// Ctrl+P 文件引用选择器：搜索项目文件并把路径插入输入框。
#[allow(clippy::too_many_lines)]
fn file_picker_window(app: &mut ToyApp, ctx: &egui::Context) {
    if !app.file_picker_open {
        return;
    }
    let t = theme::tokens(app.settings.theme);
    let filtered = app.file_matches();
    if app.file_index >= filtered.len() {
        app.file_index = filtered.len().saturating_sub(1);
    }
    let total = app.project_files.len();
    let mut chosen = None;

    // 先处理键盘导航，保证本帧渲染时就高亮到新的行。
    let (up, down, enter) = ctx.input(|input| {
        (
            input.key_pressed(egui::Key::ArrowUp),
            input.key_pressed(egui::Key::ArrowDown),
            input.key_pressed(egui::Key::Enter),
        )
    });
    if up && !filtered.is_empty() {
        app.file_index = app.file_index.saturating_sub(1);
    }
    if down && !filtered.is_empty() {
        app.file_index = (app.file_index + 1).min(filtered.len() - 1);
    }
    let navigated = up || down;

    egui::Window::new("引用文件")
        .title_bar(false)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_TOP, Vec2::new(0.0, 120.0))
        .frame(
            egui::Frame::new()
                .fill(t.bg_panel)
                .stroke(Stroke::new(1.0_f32, t.border_strong))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::same(10)),
        )
        .show(ctx, |ui| {
            ui.set_width(480.0);
            let response = ui.add_sized(
                [ui.available_width(), 34.0],
                TextEdit::singleline(&mut app.file_query)
                    .frame(egui::Frame::NONE)
                    .hint_text(
                        RichText::new("搜索项目文件…")
                            .size(theme::TEXT_UI)
                            .color(t.text_faint),
                    ),
            );
            if app.file_focus {
                response.request_focus();
                app.file_focus = false;
            }
            ui.add_space(4.0);
            crate::ui::divider(ui, &t);

            if filtered.is_empty() {
                ui.add_space(10.0);
                ui.label(
                    RichText::new("没有匹配的文件")
                        .size(theme::TEXT_SMALL)
                        .color(t.text_faint),
                );
                ui.add_space(10.0);
            }
            egui::ScrollArea::vertical()
                .id_salt("file_picker_list")
                .max_height(300.0)
                .show(ui, |ui| {
                    for (position, file_index) in filtered.iter().enumerate() {
                        let Some(path) = app.project_files.get(*file_index) else {
                            continue;
                        };
                        let selected = position == app.file_index;
                        let (rect, row) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 28.0),
                            Sense::click(),
                        );
                        if selected {
                            ui.painter()
                                .rect_filled(rect, CornerRadius::same(7), t.accent_soft);
                            if navigated {
                                ui.scroll_to_rect(rect, None);
                            }
                        } else if row.hovered() {
                            ui.painter()
                                .rect_filled(rect, CornerRadius::same(7), t.bg_elevated);
                        }
                        ui.painter().text(
                            egui::pos2(rect.left() + 10.0, rect.center().y),
                            egui::Align2::LEFT_CENTER,
                            path,
                            egui::FontId::proportional(theme::TEXT_SMALL),
                            if selected { t.text } else { t.text_dim },
                        );
                        if row.clicked() {
                            chosen = Some(*file_index);
                        }
                    }
                });
            ui.add_space(4.0);
            ui.label(
                RichText::new(format!(
                    "↑↓ 选择 · Enter 插入路径 · Esc 关闭 · 共 {total} 个文件"
                ))
                .size(theme::TEXT_SMALL)
                .color(t.text_faint),
            );
        });

    if enter && !filtered.is_empty() {
        chosen = Some(filtered[app.file_index]);
    }

    if let Some(index) = chosen {
        if let Some(path) = app.project_files.get(index).cloned() {
            app.insert_file_reference(&path);
        }
    }
}

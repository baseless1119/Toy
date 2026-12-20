use eframe::egui::{
    self, Align, CornerRadius, CursorIcon, Layout, Margin, Rect, RichText, Sense, Stroke, TextEdit,
    Vec2,
};

use crate::app::ToyApp;
use crate::client::DEFAULT_TOOL_NAMES;
use crate::settings::{ToolTier, PRESETS};
use crate::theme;
use crate::ui::icons::{self, Icon};
use crate::ui::{centered, chip_button, truncate_chars, CHAT_MAX_WIDTH};

struct SlashItem {
    command: &'static str,
    description: &'static str,
}

const SLASH_COMMANDS: &[SlashItem] = &[
    SlashItem {
        command: "/compact",
        description: "压缩当前会话上下文",
    },
    SlashItem {
        command: "/undo",
        description: "撤销上次代码改动检查点",
    },
    SlashItem {
        command: "/new",
        description: "新建对话",
    },
    SlashItem {
        command: "/settings",
        description: "打开设置",
    },
    SlashItem {
        command: "/theme",
        description: "切换深色 / 浅色主题",
    },
    SlashItem {
        command: "/thinking",
        description: "切换显示思考过程",
    },
    SlashItem {
        command: "/keybind",
        description: "切换 Enter / Ctrl+Enter 发送",
    },
    SlashItem {
        command: "/copy",
        description: "复制整段对话",
    },
    SlashItem {
        command: "/status",
        description: "复制会话状态与用量报告",
    },
    SlashItem {
        command: "/clear",
        description: "清空当前输入框",
    },
];

/// 提取输入框末尾正在输入的 `@file` 片段，返回 `(at_byte_start, query)`。
fn active_at_query(input: &str) -> Option<(usize, &str)> {
    let at_pos = input.rfind('@')?;
    if at_pos > 0 {
        let prev = input[..at_pos].chars().next_back()?;
        if !prev.is_whitespace() {
            return None;
        }
    }
    let query = &input[at_pos + 1..];
    if query.chars().any(char::is_whitespace) {
        return None;
    }
    Some((at_pos, query))
}

/// 提取输入框首部正在输入的 `/cmd` 斜杠命令前缀。
fn active_slash_query(input: &str) -> Option<&str> {
    if !input.starts_with('/') || input.contains(['\n', '\r', ' ', '\t']) {
        return None;
    }
    Some(input)
}

fn run_slash_command(app: &mut ToyApp, ctx: &egui::Context, command: &str) {
    app.input.clear();
    match command {
        "/compact" => {
            app.force_compact();
        }
        "/undo" => app.undo_last_file_checkpoint(),
        "/new" => app.new_session(),
        "/settings" => app.open_settings(0),
        "/theme" => {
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
        "/thinking" => {
            app.settings.show_thinking = !app.settings.show_thinking;
            app.draft.show_thinking = app.settings.show_thinking;
            let _ = app.settings.save();
            app.status = if app.settings.show_thinking {
                "已开启显示思考过程".into()
            } else {
                "已隐藏思考过程".into()
            };
        }
        "/keybind" => {
            app.settings.send_with_ctrl_enter = !app.settings.send_with_ctrl_enter;
            app.draft.send_with_ctrl_enter = app.settings.send_with_ctrl_enter;
            let _ = app.settings.save();
            app.status = if app.settings.send_with_ctrl_enter {
                "已切换为 Ctrl+Enter 发送".into()
            } else {
                "已切换为 Enter 发送".into()
            };
        }
        "/copy" => {
            let text = app.conversation_text();
            if text.is_empty() {
                app.status = "当前没有可复制的内容".to_string();
            } else {
                ctx.copy_text(text);
                app.status = "已复制整段对话".to_string();
            }
        }
        "/status" => {
            let report = app.session_status_report();
            ctx.copy_text(report);
            app.status = "已复制会话状态与用量报告".to_string();
        }
        "/clear" => {
            app.status = "已清空输入框".to_string();
        }
        _ => {}
    }
}

/// 在输入框上方渲染就地 `/` 斜杠命令或 `@` 文件补全弹层；返回是否消费了 Enter/Tab。
#[allow(clippy::too_many_lines)]
fn render_inline_completion(app: &mut ToyApp, ui: &mut egui::Ui, t: &theme::Tokens) -> bool {
    let dismiss_id = egui::Id::new("composer_inline_dismissed");
    let sel_id = egui::Id::new("composer_inline_selected");
    let dismissed_for = ui.ctx().data(|d| d.get_temp::<String>(dismiss_id));

    if let Some(slash) = active_slash_query(&app.input).map(str::to_owned) {
        if dismissed_for.as_deref() == Some(slash.as_str()) {
            return false;
        }
        let lower = slash.to_ascii_lowercase();
        let matches: Vec<&SlashItem> = SLASH_COMMANDS
            .iter()
            .filter(|item| {
                item.command.starts_with(&lower) || item.description.contains(&slash[1..])
            })
            .collect();
        if matches.is_empty() {
            return false;
        }
        let mut selected = ui
            .ctx()
            .data(|d| d.get_temp::<usize>(sel_id).unwrap_or(0))
            .min(matches.len() - 1);
        let (up, down, confirm, escape) = ui.input(|i| {
            (
                i.key_pressed(egui::Key::ArrowUp),
                i.key_pressed(egui::Key::ArrowDown),
                i.key_pressed(egui::Key::Tab)
                    || (i.key_pressed(egui::Key::Enter) && !i.modifiers.shift),
                i.key_pressed(egui::Key::Escape),
            )
        });
        if escape {
            ui.ctx().data_mut(|d| d.insert_temp(dismiss_id, slash));
            return false;
        }
        if up {
            selected = selected.saturating_sub(1);
            ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp));
        }
        if down {
            selected = (selected + 1).min(matches.len() - 1);
            ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown));
        }
        ui.ctx().data_mut(|d| d.insert_temp(sel_id, selected));

        let mut chosen: Option<&'static str> = None;
        egui::Frame::new()
            .fill(t.bg_panel)
            .stroke(Stroke::new(1.0, t.border_strong))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::same(6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                for (index, item) in matches.iter().enumerate() {
                    let is_sel = index == selected;
                    let (rect, row) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 26.0), Sense::click());
                    if is_sel {
                        ui.painter()
                            .rect_filled(rect, CornerRadius::same(6), t.accent_soft);
                    } else if row.hovered() {
                        ui.painter()
                            .rect_filled(rect, CornerRadius::same(6), t.bg_elevated);
                    }
                    ui.painter().text(
                        egui::pos2(rect.left() + 8.0, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        item.command,
                        egui::FontId::monospace(theme::TEXT_SMALL),
                        if is_sel { t.accent } else { t.text },
                    );
                    ui.painter().text(
                        egui::pos2(rect.left() + 104.0, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        item.description,
                        egui::FontId::proportional(theme::TEXT_SMALL),
                        t.text_dim,
                    );
                    if row.clicked() {
                        chosen = Some(item.command);
                    }
                }
            });
        ui.add_space(4.0);
        if confirm && chosen.is_none() {
            chosen = Some(matches[selected].command);
            ui.input_mut(|i| {
                i.consume_key(egui::Modifiers::NONE, egui::Key::Tab);
                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
            });
        }
        if let Some(command) = chosen {
            let ctx = ui.ctx().clone();
            run_slash_command(app, &ctx, command);
            ui.ctx().data_mut(|d| {
                d.remove::<usize>(sel_id);
                d.remove::<String>(dismiss_id);
            });
            return true;
        }
        return false;
    }

    if let Some((at_pos, query)) = active_at_query(&app.input) {
        let token = app.input[at_pos..].to_owned();
        if dismissed_for.as_deref() == Some(token.as_str()) {
            return false;
        }
        if app.project_files.is_empty() {
            return false;
        }
        let matches = app.match_files_for_query(query, 8);
        if matches.is_empty() {
            return false;
        }
        let mut selected = ui
            .ctx()
            .data(|d| d.get_temp::<usize>(sel_id).unwrap_or(0))
            .min(matches.len() - 1);
        let (up, down, confirm, escape) = ui.input(|i| {
            (
                i.key_pressed(egui::Key::ArrowUp),
                i.key_pressed(egui::Key::ArrowDown),
                i.key_pressed(egui::Key::Tab)
                    || (i.key_pressed(egui::Key::Enter) && !i.modifiers.shift),
                i.key_pressed(egui::Key::Escape),
            )
        });
        if escape {
            ui.ctx().data_mut(|d| d.insert_temp(dismiss_id, token));
            return false;
        }
        if up {
            selected = selected.saturating_sub(1);
            ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp));
        }
        if down {
            selected = (selected + 1).min(matches.len() - 1);
            ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown));
        }
        ui.ctx().data_mut(|d| d.insert_temp(sel_id, selected));

        let mut chosen_path: Option<String> = None;
        egui::Frame::new()
            .fill(t.bg_panel)
            .stroke(Stroke::new(1.0, t.border_strong))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::same(6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                for (index, &file_idx) in matches.iter().enumerate() {
                    let path = &app.project_files[file_idx];
                    let is_sel = index == selected;
                    let (rect, row) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 24.0), Sense::click());
                    if is_sel {
                        ui.painter()
                            .rect_filled(rect, CornerRadius::same(6), t.accent_soft);
                    } else if row.hovered() {
                        ui.painter()
                            .rect_filled(rect, CornerRadius::same(6), t.bg_elevated);
                    }
                    let label = crate::ui::fit_text(
                        ui,
                        path,
                        (rect.width() - 16.0).max(40.0),
                        &egui::FontId::monospace(theme::TEXT_SMALL),
                    );
                    ui.painter().text(
                        egui::pos2(rect.left() + 8.0, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        label,
                        egui::FontId::monospace(theme::TEXT_SMALL),
                        if is_sel { t.text } else { t.text_dim },
                    );
                    if row.clicked() {
                        chosen_path = Some(path.clone());
                    }
                }
            });
        ui.add_space(4.0);
        if confirm && chosen_path.is_none() {
            chosen_path = Some(app.project_files[matches[selected]].clone());
            ui.input_mut(|i| {
                i.consume_key(egui::Modifiers::NONE, egui::Key::Tab);
                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
            });
        }
        if let Some(path) = chosen_path {
            app.input.truncate(at_pos);
            app.input.push('@');
            app.input.push_str(&path);
            app.input.push(' ');
            ui.ctx().data_mut(|d| {
                d.remove::<usize>(sel_id);
                d.remove::<String>(dismiss_id);
            });
            return true;
        }
        return false;
    }

    if dismissed_for.is_some() {
        ui.ctx().data_mut(|d| d.remove::<String>(dismiss_id));
    }
    false
}

fn input_kind_label(kind: crate::worker::InputKind) -> &'static str {
    match kind {
        crate::worker::InputKind::Steering => "追加指导",
        crate::worker::InputKind::FollowUp => "排队执行",
    }
}

#[allow(clippy::too_many_lines)]
pub fn show(app: &mut ToyApp, ui: &mut egui::Ui) {
    if app.project_root.is_none() {
        return;
    }
    let t = theme::tokens(app.settings.theme);

    egui::Panel::bottom("composer")
        .frame(egui::Frame::new().fill(t.bg_app).inner_margin(Margin {
            left: 0,
            right: 0,
            top: 6,
            bottom: 8,
        }))
        .show(ui, |ui| {
            let send_with_ctrl = app.settings.send_with_ctrl_enter;
            let enter_submit = ui.input(|input| {
                if send_with_ctrl {
                    input.key_pressed(egui::Key::Enter)
                        && (input.modifiers.ctrl || input.modifiers.command)
                        && !input.modifiers.alt
                } else {
                    input.key_pressed(egui::Key::Enter)
                        && !input.modifiers.shift
                        && !input.modifiers.ctrl
                        && !input.modifiers.alt
                        && !input.modifiers.command
                }
            });
            let mut submit = enter_submit && app.input_focused;

            let hovering_files = ui.ctx().input(|input| !input.raw.hovered_files.is_empty());
            let dropped_paths: Vec<std::path::PathBuf> = ui.ctx().input(|input| {
                input
                    .raw
                    .dropped_files
                    .iter()
                    .map(|file| file.path().to_path_buf())
                    .filter(|path| !path.as_os_str().is_empty())
                    .collect()
            });
            if !dropped_paths.is_empty() {
                let mut added = 0usize;
                for path in dropped_paths {
                    let display = app
                        .project_root
                        .as_ref()
                        .and_then(|root| path.strip_prefix(root).ok())
                        .map_or_else(
                            || path.to_string_lossy().into_owned(),
                            |rel| rel.to_string_lossy().replace('\\', "/"),
                        );
                    if !app.input.is_empty() && !app.input.ends_with([' ', '\n']) {
                        app.input.push(' ');
                    }
                    app.input.push('@');
                    app.input.push_str(&display);
                    app.input.push(' ');
                    added += 1;
                }
                if added > 0 {
                    app.status = format!("已引用 {added} 个拖入文件");
                }
            }

            let focused = app.input_focused;
            let border = if hovering_files {
                Stroke::new(2.0_f32, t.accent)
            } else if focused {
                Stroke::new(1.5_f32, t.accent)
            } else {
                Stroke::new(1.0_f32, t.border)
            };

            centered(ui, CHAT_MAX_WIDTH, |ui| {
                if render_inline_completion(app, ui, &t) {
                    submit = false;
                } else {
                    if app.input_focused {
                        let (up, down) = ui.input(|input| {
                            (
                                input.modifiers.is_none() && input.key_pressed(egui::Key::ArrowUp),
                                input.modifiers.is_none()
                                    && input.key_pressed(egui::Key::ArrowDown),
                            )
                        });
                        if up && (app.input.is_empty() || app.prompt_history.is_browsing()) {
                            if let Some(prev) = app.prompt_history.navigate_prev(&app.input) {
                                ui.input_mut(|i| {
                                    i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp);
                                });
                                app.input = prev;
                            }
                        } else if down && app.prompt_history.is_browsing() {
                            if let Some(next) = app.prompt_history.navigate_next() {
                                ui.input_mut(|i| {
                                    i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown);
                                });
                                app.input = next;
                            }
                        }
                    }
                    if submit {
                        ui.input_mut(|input| {
                            let mods = if send_with_ctrl {
                                egui::Modifiers::COMMAND
                            } else {
                                egui::Modifiers::NONE
                            };
                            input.consume_key(mods, egui::Key::Enter);
                        });
                    }
                }
                if hovering_files {
                    ui.label(
                        RichText::new("松开鼠标以将文件路径引用到输入框")
                            .size(theme::TEXT_SMALL)
                            .color(t.accent),
                    );
                    ui.add_space(3.0);
                }
                egui::Frame::new()
                    .fill(t.bg_panel)
                    .stroke(border)
                    .corner_radius(CornerRadius::same(16))
                    .inner_margin(Margin {
                        left: 14,
                        right: 14,
                        top: 10,
                        bottom: 10,
                    })
                    .show(ui, |ui| {
                        let line_count = app.input.lines().count().max(1);
                        let desired_rows = line_count.clamp(2, 10);
                        let max_scroll_height = 210.0;
                        let response = egui::ScrollArea::vertical()
                            .id_salt("composer_input_scroll")
                            .max_height(max_scroll_height)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.add(
                                    TextEdit::multiline(&mut app.input)
                                        .id(egui::Id::new("message_composer"))
                                        .frame(egui::Frame::NONE)
                                        .desired_width(f32::INFINITY)
                                        .hint_text(
                                            RichText::new("给 Toy 发送消息…")
                                                .size(theme::TEXT_BODY)
                                                .color(t.text_faint),
                                        )
                                        .desired_rows(desired_rows),
                                )
                            })
                            .inner;
                        app.input_focused = response.has_focus();

                        ui.add_space(6.0);
                        submit |= composer_toolbar(app, ui, &t);
                    });

                let receipts = app.current_receipts();
                if !receipts.is_empty() {
                    egui::CollapsingHeader::new(format!(
                        "发送状态（{}）· 仅在本次运行期间显示",
                        receipts.len()
                    ))
                    .id_salt("input_receipts")
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .max_height(160.0)
                            .show(ui, |ui| {
                                for receipt in receipts {
                                    ui.label(format!(
                                        "#{} {} · {}",
                                        receipt.id,
                                        input_kind_label(receipt.kind),
                                        receipt.state.label(receipt.id)
                                    ))
                                    .on_hover_text(&receipt.preview);
                                }
                            });
                    });
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let hint = if app.running {
                        let elapsed = crate::ui::humanize_elapsed(app.elapsed_secs());
                        let tool = app.current_turn().and_then(|turn| turn.live_tools.last());
                        match tool {
                            Some(tool) => {
                                format!("生成中… {elapsed} · 正在执行 {}", tool.name)
                            }
                            None => format!("生成中… {elapsed}"),
                        }
                    } else if let Some(turn) =
                        app.turns.values().find(|turn| !app.is_viewing_turn(turn))
                    {
                        format!(
                            "「{}」在后台生成中… {}",
                            turn.session_title,
                            crate::ui::humanize_elapsed(turn.started.elapsed().as_secs())
                        )
                    } else if !app.status.is_empty() {
                        app.status.clone()
                    } else if app.settings.send_with_ctrl_enter {
                        "Ctrl+Enter 发送 · Enter 换行".to_string()
                    } else {
                        "Enter 发送 · Shift+Enter 换行".to_string()
                    };
                    let text = crate::ui::fit_text(
                        ui,
                        &hint,
                        (ui.available_width() - 120.0).max(1.0),
                        &egui::FontId::proportional(theme::TEXT_SMALL),
                    );
                    ui.label(
                        RichText::new(text)
                            .size(theme::TEXT_SMALL)
                            .color(t.text_faint),
                    )
                    .on_hover_text(hint);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (capacity, percent) = app.context_usage_summary();
                        let (display_tokens, estimated) = app.effective_context_tokens();
                        let prefix = if estimated { "约 " } else { "" };
                        let usage = percent.map_or_else(
                            || format!("上下文 {prefix}{}", format_tokens(display_tokens)),
                            |p| format!("上下文 {prefix}{p:.0}%"),
                        );
                        let tone = match percent {
                            Some(p) if p >= 90.0 => t.danger,
                            Some(p) if p >= 75.0 => t.warning,
                            _ => t.text_dim,
                        };
                        let pill_button = egui::Button::new(
                            RichText::new(format!("    {usage}"))
                                .size(theme::TEXT_SMALL)
                                .color(tone),
                        )
                        .fill(t.bg_panel)
                        .stroke(Stroke::new(1.0, t.border))
                        .corner_radius(CornerRadius::same(11))
                        .min_size(Vec2::new(0.0, 22.0));
                        let menu = egui::menu::MenuButton::from_button(pill_button).ui(ui, |ui| {
                            ui.label(format!(
                                "输入 {} · 输出 {}",
                                app.last_usage.input_tokens, app.last_usage.output_tokens
                            ));
                            ui.label(capacity.description());
                            ui.add_space(4.0);
                            if ui
                                .add_enabled(!app.running, egui::Button::new("压缩当前会话"))
                                .clicked()
                            {
                                app.force_compact();
                                ui.close();
                            }
                        });
                        let gauge_center =
                            egui::pos2(menu.0.rect.left() + 12.0, menu.0.rect.center().y);
                        let fraction = percent.map_or(0.0, |p| p / 100.0);
                        let ring_color = match percent {
                            Some(p) if p >= 90.0 => t.danger,
                            Some(p) if p >= 75.0 => t.warning,
                            _ => t.accent,
                        };
                        icons::paint_ring_gauge(
                            ui.painter(),
                            gauge_center,
                            4.5,
                            fraction,
                            t.border_strong,
                            ring_color,
                        );
                        menu.0
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .on_hover_text(format!("{usage}（点击查看详情或手动压缩）"));
                    });
                });
            });

            if submit {
                app.send_message();
            }
        });
}

fn composer_toolbar(app: &mut ToyApp, ui: &mut egui::Ui, t: &theme::Tokens) -> bool {
    let mut submit = false;
    let selected_settings = app.selected_settings();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        permission_switcher(app, ui, t);
        let more_button = egui::Button::new(
            RichText::new("更多")
                .size(theme::TEXT_SMALL)
                .color(t.text_dim),
        )
        .fill(t.bg_elevated)
        .stroke(Stroke::new(1.0_f32, t.border))
        .corner_radius(CornerRadius::same(8))
        .min_size(Vec2::new(0.0, 28.0));
        egui::menu::MenuButton::from_button(more_button).ui(ui, |ui| {
            redteam_switcher(app, ui, selected_settings.redteam_enabled, t);
            if ui
                .button(format!(
                    "工具 · {}",
                    tool_tier_label(app.settings.tool_tier, selected_settings.redteam_enabled)
                ))
                .clicked()
            {
                app.open_settings(4);
                ui.close();
            }
            let verify = if app.settings.verify_command.trim().is_empty() {
                "未配置"
            } else {
                "已配置"
            };
            if ui.button(format!("验证命令 · {verify}")).clicked() {
                app.open_settings(4);
                ui.close();
            }
            if app.running {
                ui.separator();
                ui.label(format!(
                    "任务运行中，发送方式：{}",
                    input_kind_label(app.input_kind)
                ));
                ui.radio_value(
                    &mut app.input_kind,
                    crate::worker::InputKind::Steering,
                    "补充当前任务（可接收时加入）",
                );
                ui.radio_value(
                    &mut app.input_kind,
                    crate::worker::InputKind::FollowUp,
                    "作为下一项任务（当前任务结束后执行）",
                );
            }
            let background = app
                .turns
                .values()
                .find(|turn| !app.is_viewing_turn(turn))
                .map(|turn| (turn.project_root.clone(), turn.session_id.clone()));
            if let Some((root, id)) = background {
                ui.separator();
                if ui.button("查看后台生成的对话").clicked() {
                    if app.project_root.as_ref() != Some(&root) {
                        app.open_project(&root);
                    }
                    app.select_session(&id);
                    ui.close();
                }
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if app.running && stop_button(ui, t).clicked() {
                app.cancel_active_turn();
            }
            let enabled = !app.input.trim().is_empty() && app.session.is_some();
            let label = if app.running {
                input_kind_label(app.input_kind)
            } else {
                "发送"
            };
            if send_button(ui, enabled, t).on_hover_text(label).clicked() && enabled {
                submit = true;
            }
            model_switcher(app, ui, &selected_settings, t);
        });
    });
    submit
}

fn redteam_switcher(app: &mut ToyApp, ui: &mut egui::Ui, enabled: bool, t: &theme::Tokens) {
    let response = redteam_chip(ui, enabled, t);
    if response.clicked() {
        app.set_redteam_enabled(!enabled);
    }
}

fn redteam_chip(ui: &mut egui::Ui, enabled: bool, t: &theme::Tokens) -> egui::Response {
    chip_button(
        ui,
        None,
        enabled.then_some(t.accent),
        if enabled {
            "红队小猫 · 开"
        } else {
            "红队小猫 · 关"
        },
        t,
    )
    .on_hover_text("切换红队小猫模式并保存；下一轮对话生效，已开始的任务不受影响")
}

fn permission_switcher(app: &mut ToyApp, ui: &mut egui::Ui, t: &theme::Tokens) {
    let label = match app.permission_mode {
        runtime::PermissionMode::WorkspaceWrite => "权限 · 需确认",
        runtime::PermissionMode::Allow => "权限 · 自动批准",
        runtime::PermissionMode::DangerFullAccess => "权限 · 完全放行",
        runtime::PermissionMode::ReadOnly => "权限 · 只读",
        runtime::PermissionMode::Prompt => "权限 · 每次确认",
    };
    let button = egui::Button::new(
        permission_label(&format!("    {label}"), app.permission_mode, t).size(theme::TEXT_SMALL),
    )
    .fill(t.bg_elevated)
    .stroke(Stroke::new(1.0_f32, t.border))
    .corner_radius(CornerRadius::same(8))
    .min_size(Vec2::new(0.0, 28.0));
    let menu = egui::menu::MenuButton::from_button(button).ui(ui, |ui| {
        ui.set_min_width(190.0);
        ui.label(
            RichText::new("工具权限（后续新任务）")
                .strong()
                .color(t.text),
        )
        .on_hover_text("此设置用于所有项目的新任务。已开始或排队的任务沿用原权限。");
        ui.separator();
        permission_option(
            app,
            ui,
            runtime::PermissionMode::ReadOnly,
            "仅允许只读工具；此模式不限制可读取的目录",
        );
        permission_option(
            app,
            ui,
            runtime::PermissionMode::Prompt,
            "每个工具请求均需确认（已授权的工具除外）",
        );
        permission_option(
            app,
            ui,
            runtime::PermissionMode::WorkspaceWrite,
            "需确认高风险操作",
        );
        permission_option(
            app,
            ui,
            runtime::PermissionMode::Allow,
            "自动批准所有工具请求",
        );
        permission_option(
            app,
            ui,
            runtime::PermissionMode::DangerFullAccess,
            "完全放行（包括高风险命令）",
        );
    });
    let shield_color = if app.permission_mode == runtime::PermissionMode::DangerFullAccess {
        t.warning
    } else {
        t.text_dim
    };
    icons::paint(
        ui.painter(),
        Rect::from_center_size(
            egui::pos2(menu.0.rect.left() + 14.0, menu.0.rect.center().y),
            Vec2::splat(13.0),
        ),
        Icon::Shield,
        shield_color,
        1.5,
    );
    menu.0.on_hover_cursor(CursorIcon::PointingHand);
}

fn permission_option(
    app: &mut ToyApp,
    ui: &mut egui::Ui,
    mode: runtime::PermissionMode,
    description: &str,
) {
    let t = theme::tokens(app.settings.theme);
    let selected = app.permission_mode == mode;
    let label = match mode {
        runtime::PermissionMode::WorkspaceWrite => "需确认",
        runtime::PermissionMode::Allow => "自动批准",
        runtime::PermissionMode::DangerFullAccess => "完全放行",
        runtime::PermissionMode::ReadOnly => "只读",
        runtime::PermissionMode::Prompt => "每次确认",
    };
    if ui
        .selectable_label(selected, permission_label(label, mode, &t))
        .on_hover_text(description)
        .clicked()
    {
        app.set_permission_mode(mode);
        app.status = format!("已切换权限模式：{label}");
        ui.close();
    }
}

fn permission_label(label: &str, mode: runtime::PermissionMode, t: &theme::Tokens) -> RichText {
    let color = if mode == runtime::PermissionMode::DangerFullAccess {
        if t.bg_app.r() < 128 {
            egui::Color32::from_rgb(255, 166, 79)
        } else {
            egui::Color32::from_rgb(163, 73, 0)
        }
    } else {
        t.text
    };
    RichText::new(label).color(color)
}

enum ModelChoice {
    Builtin(usize, String),
    Custom(usize, String),
    OpenSettings,
}

/// 输入框下方的模型快捷入口：显示当前模型，点开后可直接切换预设。
#[allow(clippy::too_many_lines)]
fn model_switcher(
    app: &mut ToyApp,
    ui: &mut egui::Ui,
    selected_settings: &crate::settings::Settings,
    t: &theme::Tokens,
) {
    let label = if selected_settings.model.trim().is_empty() {
        "模型 · 未设置".to_string()
    } else {
        let endpoint = if selected_settings.active_endpoint.is_empty() {
            app.settings
                .custom_presets
                .iter()
                .find(|p| {
                    p.base_url == selected_settings.base_url && p.model == selected_settings.model
                })
                .map(|p| p.name.as_str())
                .or_else(|| {
                    PRESETS
                        .iter()
                        .find(|p| p.base_url == selected_settings.base_url)
                        .map(|p| p.name)
                })
                .unwrap_or("当前接口")
        } else {
            selected_settings.active_endpoint.as_str()
        };
        format!(
            "{endpoint} · {}",
            model_label(
                selected_settings,
                endpoint,
                &selected_settings.base_url,
                &selected_settings.model
            )
        )
    };
    let fitted = crate::ui::fit_text(
        ui,
        &label,
        (ui.available_width() - 328.0).clamp(80.0, 220.0),
        &egui::FontId::proportional(theme::TEXT_SMALL),
    );
    let button = egui::Button::new(
        RichText::new(format!("    {fitted}"))
            .size(theme::TEXT_SMALL)
            .color(t.text_dim),
    )
    .fill(t.bg_panel)
    .stroke(Stroke::new(1.0_f32, t.border))
    .corner_radius(CornerRadius::same(8))
    .min_size(Vec2::new(0.0, 28.0));

    let menu = egui::menu::MenuButton::from_button(button).ui(ui, |ui| {
        ui.set_min_width(300.0);
        let mut choice = None;
        for (index, preset) in PRESETS.iter().enumerate() {
            if app.settings.preset_removed(preset.name) {
                continue;
            }
            let extra = app
                .settings
                .builtin_models
                .get(preset.name)
                .map_or("", String::as_str);
            ui.menu_button(preset.name, |ui| {
                for model in model_ids(preset.model, extra) {
                    if ui
                        .button(model_label(
                            &app.settings,
                            preset.name,
                            preset.base_url,
                            model,
                        ))
                        .on_hover_text(model)
                        .clicked()
                    {
                        choice = Some(ModelChoice::Builtin(index, model.into()));
                        ui.close();
                    }
                }
            });
        }
        for (index, preset) in app.settings.custom_presets.iter().enumerate() {
            ui.menu_button(&preset.name, |ui| {
                for model in model_ids(&preset.model, &preset.additional_models) {
                    if ui
                        .button(model_label(
                            &app.settings,
                            &preset.name,
                            &preset.base_url,
                            model,
                        ))
                        .on_hover_text(model)
                        .clicked()
                    {
                        choice = Some(ModelChoice::Custom(index, model.into()));
                        ui.close();
                    }
                }
            });
        }
        ui.separator();
        if menu_item(ui, "管理模型与接口…", false, t) {
            choice = Some(ModelChoice::OpenSettings);
        }
        if choice.is_some() {
            ui.close();
        }
        choice
    });
    icons::paint(
        ui.painter(),
        Rect::from_center_size(
            egui::pos2(menu.0.rect.left() + 14.0, menu.0.rect.center().y),
            Vec2::splat(13.0),
        ),
        Icon::Cpu,
        t.text_dim,
        1.4,
    );
    menu.0.on_hover_cursor(CursorIcon::PointingHand);
    let choice = menu.1.and_then(|response| response.inner);

    let Some(choice) = choice else {
        return;
    };
    apply_model_choice(app, &choice);
}

fn model_label<'a>(
    settings: &'a crate::settings::Settings,
    endpoint: &str,
    url: &str,
    model: &'a str,
) -> &'a str {
    settings
        .model_parameters
        .get(&crate::settings::model_key(endpoint, url, model))
        .map(|p| p.display_name.trim())
        .filter(|name| !name.is_empty())
        .unwrap_or(model)
}

fn model_ids<'a>(primary: &'a str, extra: &'a str) -> Vec<&'a str> {
    let mut ids = Vec::new();
    for id in std::iter::once(primary).chain(extra.lines()).map(str::trim) {
        if !id.is_empty() && !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids
}

fn menu_item(ui: &mut egui::Ui, text: &str, selected: bool, t: &theme::Tokens) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::click());
    // 左右各留 4px，让选中/悬停的高亮不顶到菜单边缘。
    let inner = Rect::from_min_max(
        egui::pos2(rect.left() + 4.0, rect.top() + 1.0),
        egui::pos2(rect.right() - 4.0, rect.bottom() - 1.0),
    );
    if selected {
        ui.painter()
            .rect_filled(inner, CornerRadius::same(7), t.accent_soft);
    } else if response.hovered() {
        ui.painter()
            .rect_filled(inner, CornerRadius::same(7), t.bg_elevated);
    }
    let color = if selected {
        t.accent
    } else if response.hovered() {
        t.text
    } else {
        t.text_dim
    };
    let font = egui::FontId::proportional(theme::TEXT_SMALL);
    let max_width = inner.width() - 20.0;
    let mut label = text.to_owned();
    let mut galley = ui
        .painter()
        .layout_no_wrap(label.clone(), font.clone(), color);
    if galley.size().x > max_width {
        // 按比例估算可容纳的字数，避免长模型名或自定义名称撑出菜单。
        let ratio = max_width / galley.size().x;
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss
        )]
        let limit = (text.chars().count() as f32 * ratio).floor() as usize;
        label = truncate_chars(text, limit.max(1));
        galley = ui.painter().layout_no_wrap(label, font, color);
    }
    ui.painter().galley(
        egui::pos2(
            inner.left() + 10.0,
            inner.center().y - galley.size().y / 2.0,
        ),
        galley,
        color,
    );
    response.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

fn apply_model_choice(app: &mut ToyApp, choice: &ModelChoice) {
    let preset = match choice {
        ModelChoice::Builtin(i, model) => {
            let p = &PRESETS[*i];
            (false, p.name.into(), p.base_url.into(), model.clone())
        }
        ModelChoice::Custom(i, model) => {
            let p = &app.settings.custom_presets[*i];
            (true, p.name.clone(), p.base_url.clone(), model.clone())
        }
        ModelChoice::OpenSettings => {
            app.open_settings(0);
            return;
        }
    };
    app.update_selection(|selection| selection.preset = Some(preset));
}

fn send_button(ui: &mut egui::Ui, enabled: bool, t: &theme::Tokens) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::click());
    let fill = if !enabled {
        t.bg_elevated
    } else if response.hovered() {
        t.accent_hover
    } else {
        t.accent
    };
    ui.painter().rect_filled(rect, CornerRadius::same(15), fill);
    icons::paint(
        ui.painter(),
        egui::Rect::from_center_size(rect.center(), Vec2::splat(14.0)),
        Icon::Send,
        if enabled {
            egui::Color32::WHITE
        } else {
            t.text_faint
        },
        1.0,
    );
    if enabled {
        response
            .on_hover_text("发送")
            .on_hover_cursor(CursorIcon::PointingHand)
    } else {
        response
    }
}

fn stop_button(ui: &mut egui::Ui, t: &theme::Tokens) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::click());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(15), t.danger_soft);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(15),
        Stroke::new(1.0_f32, t.danger),
        egui::StrokeKind::Inside,
    );
    icons::paint(
        ui.painter(),
        egui::Rect::from_center_size(rect.center(), Vec2::splat(12.0)),
        Icon::Stop,
        t.danger,
        1.0,
    );
    response
        .on_hover_text("停止当前会话的生成")
        .on_hover_cursor(CursorIcon::PointingHand)
}

fn tool_tier_label(tier: ToolTier, redteam_enabled: bool) -> String {
    match tier {
        ToolTier::None => "无工具".into(),
        ToolTier::Core => format!(
            "核心 {} 个",
            DEFAULT_TOOL_NAMES.len() + usize::from(redteam_enabled)
        ),
        ToolTier::All => format!("全部 {} 个", tools::mvp_tool_specs().len()),
    }
}

fn format_tokens(value: u32) -> String {
    if value >= 1_000_000 {
        format!("{:.1}m", f64::from(value) / 1_000_000.0)
    } else if value >= 1_000 {
        format!("{:.1}k", f64::from(value) / 1_000.0)
    } else {
        value.to_string()
    }
}

#[cfg(test)]
mod redteam_tests {
    use super::*;

    #[test]
    fn chip_accepts_real_pointer_events_in_both_modes() {
        let context = egui::Context::default();
        let t = theme::tokens(crate::settings::ThemeMode::Dark);
        let mut enabled = false;
        let mut click_count = 0;
        let mut rect = Rect::NOTHING;
        for _ in 0..2 {
            let mut output = context.run_ui(egui::RawInput::default(), |ui| {
                rect = redteam_chip(ui, enabled, &t).rect;
            });
            output.textures_delta.clear();
            for pressed in [true, false] {
                let mut output = context.run_ui(
                    egui::RawInput {
                        events: vec![
                            egui::Event::PointerMoved(rect.center()),
                            egui::Event::PointerButton {
                                pos: rect.center(),
                                button: egui::PointerButton::Primary,
                                pressed,
                                modifiers: egui::Modifiers::NONE,
                            },
                        ],
                        ..Default::default()
                    },
                    |ui| {
                        let response = redteam_chip(ui, enabled, &t);
                        if response.clicked() {
                            enabled = !enabled;
                            click_count += 1;
                        }
                    },
                );
                output.textures_delta.clear();
            }
            assert_eq!(enabled, click_count == 1);
        }
        assert_eq!(click_count, 2);
        assert!(!enabled);
    }
}

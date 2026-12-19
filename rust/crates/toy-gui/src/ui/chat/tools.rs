use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use eframe::egui::{
    self, Align, Color32, CornerRadius, CursorIcon, Layout, Margin, RichText, Sense, Stroke, Vec2,
};

use super::diff_preview::{
    cached_diff_preview, compact_preview_chars, render_diff_card, MAX_CHAT_PARSE_CACHE_ENTRIES,
};
use crate::markdown::hash_str;
use crate::theme::{self, Tokens};
use crate::ui::icons::{self, Icon};

thread_local! {
    static BASH_COMMAND_CACHE: RefCell<HashMap<u64, (String, Arc<str>)>> =
        RefCell::new(HashMap::new());
}

/// 卡片内部的滚动条：只用一根细滑块，不画那条不透明的黑色轨道。
/// 实心滚动条的轨道用的是 `extreme_bg_color`，在卡片里会像一条黑边戳出来。
pub(super) fn card_scroll(ui: &mut egui::Ui, t: &Tokens) {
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

pub(super) struct ToolView<'a> {
    pub(super) name: &'a str,
    pub(super) input: &'a str,
    pub(super) output: Option<&'a (String, bool)>,
}

/// 同一轮的工具调用收进一张可批量折叠的卡片，长输出使用预览和独立查看窗口。
#[allow(clippy::too_many_lines)]
pub(super) fn tools_card(ui: &mut egui::Ui, tools: &[ToolView<'_>], salt: u64, t: &Tokens) {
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
                text: Arc::from(text),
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
    text: Arc<str>,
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

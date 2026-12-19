use eframe::egui::{
    self, Align, CornerRadius, Layout, Margin, Rect, RichText, Sense, Stroke, Vec2,
};

use super::{card, heading, info_row, label};
use crate::app::ToyApp;
use crate::theme::{self, Tokens};
use crate::ui::icons::{self, Icon};

fn shortcuts(is_macos: bool) -> [(&'static str, &'static str); 8] {
    if is_macos {
        [
            ("Enter", "发送消息"),
            ("Shift + Enter", "输入换行"),
            ("⌘K", "打开命令面板"),
            ("⌘N", "新建对话"),
            ("⌘F", "聚焦会话搜索"),
            ("⌘P", "引用项目文件"),
            ("⌘,", "打开设置"),
            ("Esc", "关闭弹窗 / 面板"),
        ]
    } else {
        [
            ("Enter", "发送消息"),
            ("Shift + Enter", "输入换行"),
            ("Ctrl + K", "打开命令面板"),
            ("Ctrl + N", "新建对话"),
            ("Ctrl + F", "聚焦会话搜索"),
            ("Ctrl + P", "引用项目文件"),
            ("Ctrl + ,", "打开设置"),
            ("Esc", "关闭弹窗 / 面板"),
        ]
    }
}

pub(super) fn about_section(app: &mut ToyApp, ui: &mut egui::Ui, t: &Tokens) {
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
        for (keys, description) in shortcuts(cfg!(target_os = "macos")) {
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

fn render_updater_status(
    app: &mut ToyApp,
    ui: &mut egui::Ui,
    snap: &crate::updater::UpdateSnapshot,
    t: &Tokens,
) {
    if snap.progress.busy {
        render_download_progress(ui, &snap.progress, t);
        return;
    }
    if let Some(path) = snap.updated_binary.as_ref() {
        render_restart_ready(app, ui, path, t);
        return;
    }
    if let Some(error) = snap.error.as_deref() {
        ui.label(RichText::new(error).size(theme::TEXT_SMALL).color(t.danger));
        ui.add_space(8.0);
        return;
    }
    if let Some(info) = snap.info.as_ref() {
        render_update_info(app, ui, info, t);
    }
}

fn render_download_progress(
    ui: &mut egui::Ui,
    progress: &crate::updater::UpdateProgress,
    t: &Tokens,
) {
    egui::Frame::new()
        .fill(t.bg_elevated)
        .stroke(Stroke::new(1.0_f32, t.border))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(12, 9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(&progress.message)
                        .size(theme::TEXT_SMALL)
                        .color(t.text),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if crate::ui::ghost_button(ui, "取消", true, t).clicked() {
                        crate::updater::cancel_download();
                    }
                    if progress.total > 0 {
                        ui.label(
                            RichText::new(format!(
                                "{} / {}",
                                crate::updater::format_bytes(progress.downloaded),
                                crate::updater::format_bytes(progress.total)
                            ))
                            .size(theme::TEXT_SMALL)
                            .monospace()
                            .color(t.text_dim),
                        );
                    }
                });
            });
            if progress.total > 0 {
                ui.add_space(6.0);
                #[allow(clippy::cast_precision_loss)]
                let ratio = (progress.downloaded as f32 / progress.total as f32).clamp(0.0, 1.0);
                let (bar_rect, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 6.0), Sense::hover());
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
}

fn render_restart_ready(app: &mut ToyApp, ui: &mut egui::Ui, path: &std::path::Path, t: &Tokens) {
    egui::Frame::new()
        .fill(t.accent_soft)
        .stroke(Stroke::new(1.0_f32, t.accent))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(12, 9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("新版本已完成原地替换，重启后立即生效。")
                        .size(theme::TEXT_SMALL)
                        .color(t.text),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if crate::ui::filled_button(ui, "立即重启", Vec2::new(82.0, 28.0), t).clicked()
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
}

fn render_update_info(
    app: &ToyApp,
    ui: &mut egui::Ui,
    info: &crate::updater::UpdateInfo,
    t: &Tokens,
) {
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

#[cfg(test)]
mod tests {
    use super::shortcuts;

    #[test]
    fn shortcuts_adapt_to_platform() {
        let mac = shortcuts(true);
        assert_eq!(mac[2].0, "⌘K");
        assert_eq!(mac[6].0, "⌘,");
        let other = shortcuts(false);
        assert_eq!(other[2].0, "Ctrl + K");
        assert_eq!(other[6].0, "Ctrl + ,");
    }
}

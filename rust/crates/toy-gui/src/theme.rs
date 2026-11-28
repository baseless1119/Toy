use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Margin, Stroke, TextStyle, Visuals,
};

use crate::settings::ThemeMode;

/// Shared typography levels, in logical pixels (scaled by the viewport DPI).
pub const TEXT_SMALL: f32 = 12.0;
pub const TEXT_UI: f32 = 13.0;
pub const TEXT_BODY: f32 = 14.0;

pub const ACCENT: Color32 = Color32::from_rgb(78, 140, 255);

/// Design tokens shared by every screen. Kept in one place so the visual
/// language stays consistent between dark and light mode.
#[derive(Clone, Copy)]
pub struct Tokens {
    pub bg_app: Color32,
    pub bg_sidebar: Color32,
    pub bg_panel: Color32,
    pub bg_elevated: Color32,
    pub border: Color32,
    pub border_strong: Color32,
    pub text: Color32,
    pub text_dim: Color32,
    pub text_faint: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub accent_soft: Color32,
    pub success: Color32,
    pub warning: Color32,
    pub danger: Color32,
    pub danger_soft: Color32,
    pub user_bubble: Color32,
    pub code_bg: Color32,
}

pub fn tokens(mode: ThemeMode) -> Tokens {
    match mode {
        ThemeMode::Dark => Tokens {
            // 低饱和冷灰（Slate）层级：侧栏最深，主画布次之，卡片与浮层逐级抬升。
            bg_app: Color32::from_rgb(22, 24, 29),
            bg_sidebar: Color32::from_rgb(17, 19, 24),
            bg_panel: Color32::from_rgb(29, 32, 39),
            bg_elevated: Color32::from_rgb(38, 42, 52),
            border: Color32::from_rgb(47, 52, 64),
            border_strong: Color32::from_rgb(66, 73, 89),
            text: Color32::from_rgb(233, 237, 244),
            text_dim: Color32::from_rgb(166, 175, 190),
            text_faint: Color32::from_rgb(118, 127, 145),
            accent: ACCENT,
            accent_hover: Color32::from_rgb(107, 161, 255),
            accent_soft: Color32::from_rgba_unmultiplied(78, 140, 255, 36),
            success: Color32::from_rgb(63, 185, 80),
            warning: Color32::from_rgb(210, 153, 34),
            danger: Color32::from_rgb(248, 81, 73),
            danger_soft: Color32::from_rgba_unmultiplied(248, 81, 73, 30),
            user_bubble: Color32::from_rgb(33, 41, 56),
            code_bg: Color32::from_rgb(15, 17, 22),
        },
        ThemeMode::Light => Tokens {
            bg_app: Color32::from_rgb(255, 255, 255),
            bg_sidebar: Color32::from_rgb(247, 248, 250),
            bg_panel: Color32::from_rgb(255, 255, 255),
            bg_elevated: Color32::from_rgb(242, 244, 247),
            border: Color32::from_rgb(229, 231, 235),
            border_strong: Color32::from_rgb(208, 213, 221),
            text: Color32::from_rgb(31, 41, 55),
            text_dim: Color32::from_rgb(75, 85, 99),
            text_faint: Color32::from_rgb(107, 114, 128),
            accent: Color32::from_rgb(47, 111, 235),
            accent_hover: Color32::from_rgb(29, 91, 216),
            accent_soft: Color32::from_rgba_unmultiplied(47, 111, 235, 24),
            success: Color32::from_rgb(26, 127, 55),
            warning: Color32::from_rgb(191, 135, 0),
            danger: Color32::from_rgb(209, 36, 47),
            danger_soft: Color32::from_rgba_unmultiplied(209, 36, 47, 18),
            user_bubble: Color32::from_rgb(238, 243, 255),
            code_bg: Color32::from_rgb(223, 231, 243),
        },
    }
}

pub fn apply(ctx: &egui::Context, mode: ThemeMode) {
    // 两套主题都写入自定义样式，并把主题偏好固定到当前模式，
    // 避免跟随系统主题切换时弹窗回退到 egui 默认的白色外观。
    ctx.set_visuals_of(egui::Theme::Dark, build_visuals(ThemeMode::Dark));
    ctx.set_visuals_of(egui::Theme::Light, build_visuals(ThemeMode::Light));
    ctx.set_theme(match mode {
        ThemeMode::Dark => egui::ThemePreference::Dark,
        ThemeMode::Light => egui::ThemePreference::Light,
    });

    ctx.all_styles_mut(|style| {
        style.animation_time = 0.12;
        style.spacing.item_spacing = egui::vec2(8.0, 8.0);
        style.spacing.button_padding = egui::vec2(12.0, 6.0);
        style.spacing.menu_margin = Margin::same(8);
        style.spacing.interact_size.y = 28.0;
        style.spacing.indent = 16.0;
        // 紧凑悬浮细滚动条，减少桌面端视觉笨重感。
        style.spacing.scroll = egui::style::ScrollStyle {
            floating: true,
            bar_width: 8.0,
            floating_width: 6.0,
            floating_allocated_width: 10.0,
            handle_min_length: 24.0,
            dormant_background_opacity: 0.0,
            active_background_opacity: 0.15,
            interact_background_opacity: 0.25,
            interact_handle_opacity: 0.9,
            ..egui::style::ScrollStyle::thin()
        };
        style.text_styles = [
            (
                TextStyle::Heading,
                FontId::new(20.0, FontFamily::Proportional),
            ),
            (
                TextStyle::Body,
                FontId::new(TEXT_BODY, FontFamily::Proportional),
            ),
            (
                TextStyle::Small,
                FontId::new(TEXT_SMALL, FontFamily::Proportional),
            ),
            (
                TextStyle::Button,
                FontId::new(TEXT_UI, FontFamily::Proportional),
            ),
            (
                TextStyle::Monospace,
                FontId::new(TEXT_UI, FontFamily::Monospace),
            ),
        ]
        .into();
    });
}

fn build_visuals(mode: ThemeMode) -> Visuals {
    let t = tokens(mode);
    let mut visuals = match mode {
        ThemeMode::Dark => Visuals::dark(),
        ThemeMode::Light => Visuals::light(),
    };

    visuals.panel_fill = t.bg_app;
    visuals.window_fill = t.bg_panel;
    visuals.extreme_bg_color = t.code_bg;
    visuals.faint_bg_color = t.bg_elevated;
    visuals.code_bg_color = t.code_bg;
    visuals.window_stroke = Stroke::new(1.0_f32, t.border);
    visuals.window_corner_radius = CornerRadius::same(14);
    visuals.menu_corner_radius = CornerRadius::same(10);
    visuals.override_text_color = Some(t.text);
    visuals.hyperlink_color = t.accent;
    visuals.selection.bg_fill = t.accent_soft;
    visuals.selection.stroke = Stroke::new(1.0_f32, t.accent);

    let widgets = &mut visuals.widgets;
    widgets.noninteractive.bg_fill = t.bg_panel;
    widgets.noninteractive.weak_bg_fill = t.bg_panel;
    widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, t.border);
    widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, t.text_dim);
    widgets.noninteractive.corner_radius = CornerRadius::same(8);

    widgets.inactive.bg_fill = if mode == ThemeMode::Dark {
        Color32::from_rgb(38, 42, 50)
    } else {
        Color32::from_rgb(238, 241, 245)
    };
    widgets.inactive.weak_bg_fill = t.bg_elevated;
    widgets.inactive.bg_stroke = Stroke::new(1.0_f32, t.border);
    widgets.inactive.fg_stroke = Stroke::new(1.0_f32, t.text);
    widgets.inactive.corner_radius = CornerRadius::same(8);

    widgets.hovered.bg_fill = if mode == ThemeMode::Dark {
        Color32::from_rgb(46, 51, 61)
    } else {
        Color32::from_rgb(232, 237, 247)
    };
    widgets.hovered.weak_bg_fill = t.bg_elevated;
    widgets.hovered.bg_stroke = Stroke::new(1.0_f32, t.border_strong);
    widgets.hovered.fg_stroke = Stroke::new(1.0_f32, t.text);
    widgets.hovered.corner_radius = CornerRadius::same(8);

    widgets.active.bg_fill = t.accent_soft;
    widgets.active.weak_bg_fill = t.accent_soft;
    widgets.active.bg_stroke = Stroke::new(1.0_f32, t.accent);
    widgets.active.fg_stroke = Stroke::new(1.0_f32, t.text);
    widgets.active.corner_radius = CornerRadius::same(8);

    visuals
}

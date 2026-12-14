use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Margin, Stroke, TextStyle, Visuals,
};

use crate::settings::ThemeMode;

/// Shared typography levels, in logical pixels (scaled by the viewport DPI).
pub const TEXT_SMALL: f32 = 12.0;
pub const TEXT_UI: f32 = 13.0;
pub const TEXT_BODY: f32 = 14.0;

pub const ACCENT: Color32 = Color32::from_rgb(91, 141, 239);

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
            // Warm Obsidian / Graphite 层级：侧栏最深，主画布次之，卡片与浮层逐级柔和抬升。
            bg_app: Color32::from_rgb(23, 24, 28),
            bg_sidebar: Color32::from_rgb(18, 19, 22),
            bg_panel: Color32::from_rgb(31, 33, 39),
            bg_elevated: Color32::from_rgb(40, 43, 51),
            border: Color32::from_rgb(44, 48, 58),
            border_strong: Color32::from_rgb(62, 68, 82),
            text: Color32::from_rgb(236, 238, 242),
            text_dim: Color32::from_rgb(157, 164, 178),
            text_faint: Color32::from_rgb(107, 114, 128),
            accent: ACCENT,
            accent_hover: Color32::from_rgb(116, 160, 247),
            accent_soft: Color32::from_rgba_unmultiplied(91, 141, 239, 32),
            success: Color32::from_rgb(74, 194, 107),
            warning: Color32::from_rgb(227, 179, 65),
            danger: Color32::from_rgb(244, 94, 88),
            danger_soft: Color32::from_rgba_unmultiplied(244, 94, 88, 28),
            user_bubble: Color32::from_rgb(35, 40, 54),
            code_bg: Color32::from_rgb(17, 18, 22),
        },
        ThemeMode::Light => Tokens {
            // Warm Ceramic / Paper 层级：柔和浅灰画布衬托纯白浮起卡片，减少刺眼感。
            bg_app: Color32::from_rgb(251, 251, 252),
            bg_sidebar: Color32::from_rgb(244, 245, 247),
            bg_panel: Color32::from_rgb(255, 255, 255),
            bg_elevated: Color32::from_rgb(239, 240, 244),
            border: Color32::from_rgb(229, 231, 236),
            border_strong: Color32::from_rgb(207, 212, 222),
            text: Color32::from_rgb(24, 28, 36),
            text_dim: Color32::from_rgb(82, 90, 104),
            text_faint: Color32::from_rgb(132, 140, 154),
            accent: Color32::from_rgb(59, 111, 224),
            accent_hover: Color32::from_rgb(44, 94, 204),
            accent_soft: Color32::from_rgba_unmultiplied(59, 111, 224, 22),
            success: Color32::from_rgb(26, 136, 68),
            warning: Color32::from_rgb(188, 132, 12),
            danger: Color32::from_rgb(212, 46, 54),
            danger_soft: Color32::from_rgba_unmultiplied(212, 46, 54, 18),
            user_bubble: Color32::from_rgb(238, 243, 253),
            code_bg: Color32::from_rgb(243, 244, 248),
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
        style.animation_time = 0.14;
        style.spacing.item_spacing = egui::vec2(8.0, 8.0);
        style.spacing.button_padding = egui::vec2(12.0, 6.0);
        style.spacing.menu_margin = Margin::same(6);
        style.spacing.interact_size.y = 28.0;
        style.spacing.indent = 14.0;
        // 紧凑悬浮细滚动条，减少桌面端视觉笨重感。
        style.spacing.scroll = egui::style::ScrollStyle {
            floating: true,
            bar_width: 7.0,
            floating_width: 5.0,
            floating_allocated_width: 9.0,
            handle_min_length: 24.0,
            dormant_background_opacity: 0.0,
            active_background_opacity: 0.12,
            interact_background_opacity: 0.2,
            interact_handle_opacity: 0.85,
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

    widgets.inactive.bg_fill = t.bg_panel;
    widgets.inactive.weak_bg_fill = t.bg_elevated;
    widgets.inactive.bg_stroke = Stroke::new(1.0_f32, t.border);
    widgets.inactive.fg_stroke = Stroke::new(1.0_f32, t.text);
    widgets.inactive.corner_radius = CornerRadius::same(8);

    widgets.hovered.bg_fill = t.bg_elevated;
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

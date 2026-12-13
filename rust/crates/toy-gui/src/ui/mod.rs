pub mod chat;
pub mod composer;
pub mod dialogs;
pub mod icons;
pub mod settings;
pub mod sidebar;
pub mod topbar;

#[cfg(test)]
mod layout_tests;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use eframe::egui::{
    self, Color32, CornerRadius, CursorIcon, FontId, Id, Rect, Response, Sense, Stroke, Ui, Vec2,
};

use crate::theme::{self, Tokens};

pub use icons::Icon;

pub const SIDEBAR_WIDTH: f32 = 268.0;
pub const CHAT_MAX_WIDTH: f32 = 920.0;

/// Paint a lightweight rotating arc throttled to ~12.5 FPS so spinners do not
/// defeat repaint throttling and pin the entire chat UI at 60-144 FPS.
pub fn paint_activity_indicator(ui: &Ui, rect: Rect, color: Color32) {
    const SEGMENTS: usize = 12;
    let time = ui.input(|input| input.time);
    #[allow(clippy::cast_possible_truncation)]
    let start_angle = (time * 5.0) as f32;
    let radius = (rect.width().min(rect.height()) * 0.42).max(2.5);
    let center = rect.center();
    let sweep = std::f32::consts::TAU * 0.68;
    let points: Vec<egui::Pos2> = (0..=SEGMENTS)
        .map(|step| {
            #[allow(clippy::cast_precision_loss)]
            let angle = start_angle + sweep * (step as f32 / SEGMENTS as f32);
            egui::pos2(
                center.x + radius * angle.cos(),
                center.y + radius * angle.sin(),
            )
        })
        .collect();
    ui.painter().add(egui::Shape::line(
        points,
        Stroke::new((radius * 0.32).clamp(1.4, 2.2), color),
    ));
    ui.ctx().request_repaint_after(Duration::from_millis(80));
}

pub fn activity_indicator(ui: &mut Ui, size: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    paint_activity_indicator(ui, rect, color);
}

/// Fit by rendered width so CJK, Latin names and UI scaling share the same budget.
pub fn fit_text(ui: &Ui, text: &str, width: f32, font: &FontId) -> String {
    let fits = |value: &str| {
        ui.painter()
            .layout_no_wrap(value.to_owned(), font.clone(), Color32::WHITE)
            .size()
            .x
            <= width
    };
    if fits(text) {
        return text.to_owned();
    }
    if !fits("…") {
        return String::new();
    }
    let boundaries = text
        .char_indices()
        .map(|(index, _)| index)
        .chain(std::iter::once(text.len()))
        .collect::<Vec<_>>();
    let mut low = 0;
    let mut high = boundaries.len() - 1;
    while low < high {
        let middle = (low + high).div_ceil(2);
        if fits(&format!("{}…", &text[..boundaries[middle]])) {
            low = middle;
        } else {
            high = middle - 1;
        }
    }
    format!("{}…", &text[..boundaries[low]])
}

/// Center content inside a column capped at `max_width`, so the conversation
/// does not stretch across a very wide window.
pub fn centered<R>(ui: &mut Ui, max_width: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    // ScrollArea content can report its intrinsic width (for example when a
    // tool payload contains a long line), which is wider than the visible
    // viewport. Always cap the conversation by the clip rectangle as well;
    // otherwise it can slide underneath the session sidebar in small windows.
    let available = ui.available_width().min(ui.clip_rect().width()).max(0.0);
    let side_padding = if available > 48.0 { 24.0 } else { 8.0 };
    let width = (available - side_padding * 2.0).min(max_width).max(0.0);
    let margin = ((available - width) / 2.0).max(0.0);
    ui.horizontal_top(|ui| {
        if margin > 0.0 {
            ui.add_space(margin);
        }
        ui.vertical(|ui| {
            ui.set_width(width);
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
            let mut clip = ui.clip_rect();
            clip.min.x = clip.min.x.max(ui.max_rect().left());
            clip.max.x = clip.max.x.min(ui.max_rect().right());
            ui.set_clip_rect(clip);
            add(ui)
        })
        .inner
    })
    .inner
}

/// 实心主操作按钮：蓝底白字、无描边，用于保存、确认、编辑等主要动作。
pub fn filled_button(ui: &mut Ui, label: &str, min_size: Vec2, t: &Tokens) -> Response {
    ui.add(
        egui::Button::new(
            egui::RichText::new(label)
                .size(theme::TEXT_UI)
                .color(Color32::WHITE),
        )
        .fill(t.accent)
        .stroke(egui::Stroke::NONE)
        .corner_radius(CornerRadius::same(8))
        .min_size(min_size),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
}

/// 危险操作按钮：红底白字、无描边。
pub fn danger_button(ui: &mut Ui, label: &str, min_size: Vec2, t: &Tokens) -> Response {
    ui.add(
        egui::Button::new(
            egui::RichText::new(label)
                .size(theme::TEXT_UI)
                .color(Color32::WHITE),
        )
        .fill(t.danger)
        .stroke(egui::Stroke::NONE)
        .corner_radius(CornerRadius::same(8))
        .min_size(min_size),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
}

pub fn ghost_button(ui: &mut Ui, label: &str, enabled: bool, t: &Tokens) -> Response {
    let color = if enabled { t.text_dim } else { t.text_faint };
    let button = egui::Button::new(egui::RichText::new(label).size(theme::TEXT_UI).color(color))
        .frame(false)
        .min_size(Vec2::new(0.0, 30.0));
    ui.add_enabled(enabled, button)
        .on_hover_cursor(CursorIcon::PointingHand)
}

pub fn icon_button(ui: &mut Ui, icon: Icon, selected: bool, t: &Tokens) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::click());
    if response.hovered() || selected {
        let fill = if selected {
            t.accent_soft
        } else {
            t.bg_elevated
        };
        ui.painter().rect_filled(rect, CornerRadius::same(8), fill);
    }
    let color = if selected {
        t.accent
    } else if response.hovered() {
        t.text
    } else {
        t.text_dim
    };
    icons::paint(
        ui.painter(),
        egui::Rect::from_center_size(rect.center(), Vec2::splat(18.0)),
        icon,
        color,
        1.6,
    );
    response.on_hover_cursor(CursorIcon::PointingHand)
}

pub fn icon_button_sized(ui: &mut Ui, icon: Icon, size: f32, t: &Tokens) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(6), t.bg_elevated);
    }
    icons::paint(
        ui.painter(),
        egui::Rect::from_center_size(rect.center(), Vec2::splat(size * 0.62)),
        icon,
        if response.hovered() {
            t.text
        } else {
            t.text_dim
        },
        1.4,
    );
    response.on_hover_cursor(CursorIcon::PointingHand)
}

pub fn icon_button_at(
    ui: &mut Ui,
    rect: egui::Rect,
    id: Id,
    icon: Icon,
    danger: bool,
    t: &Tokens,
) -> Response {
    let response = ui.interact(rect, id, Sense::click());
    let color = if danger && response.hovered() {
        t.danger
    } else if response.hovered() {
        t.text
    } else {
        t.text_faint
    };
    if response.hovered() {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(6),
            if danger { t.danger_soft } else { t.bg_elevated },
        );
    }
    icons::paint(
        ui.painter(),
        egui::Rect::from_center_size(rect.center(), Vec2::splat(14.0)),
        icon,
        color,
        1.5,
    );
    response.on_hover_cursor(CursorIcon::PointingHand)
}

pub fn chip_button(
    ui: &mut Ui,
    icon: Option<Icon>,
    dot: Option<Color32>,
    label: &str,
    t: &Tokens,
) -> Response {
    let galley = ui.painter().layout_no_wrap(
        truncate_chars(label, 42),
        FontId::proportional(theme::TEXT_SMALL),
        t.text_dim,
    );
    let icon_space = if icon.is_some() || dot.is_some() {
        16.0
    } else {
        0.0
    };
    let width = galley.size().x + icon_space + 22.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 34.0), Sense::click());
    ui.painter().rect_filled(
        rect,
        CornerRadius::same(8),
        if response.hovered() {
            t.bg_elevated
        } else {
            t.bg_panel
        },
    );
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(8),
        egui::Stroke::new(1.0_f32, t.border),
        egui::StrokeKind::Inside,
    );

    let mut x = rect.left() + 11.0;
    if let Some(icon) = icon {
        icons::paint(
            ui.painter(),
            egui::Rect::from_center_size(egui::pos2(x + 6.0, rect.center().y), Vec2::splat(13.0)),
            icon,
            t.text_dim,
            1.5,
        );
        x += icon_space;
    } else if let Some(color) = dot {
        ui.painter()
            .circle_filled(egui::pos2(x + 4.0, rect.center().y), 3.5, color);
        x += icon_space;
    }
    ui.painter().galley(
        egui::pos2(x, rect.center().y - galley.size().y / 2.0),
        galley,
        t.text_dim,
    );
    response.on_hover_cursor(CursorIcon::PointingHand)
}

pub fn action_button(ui: &mut Ui, icon: Icon, label: &str, danger: bool, t: &Tokens) -> Response {
    let color = if danger { t.danger } else { t.text_dim };
    let galley = ui.painter().layout_no_wrap(
        label.to_owned(),
        FontId::proportional(theme::TEXT_SMALL),
        color,
    );
    let width = galley.size().x + 30.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 24.0), Sense::click());
    if response.hovered() {
        let fill = if danger { t.danger_soft } else { t.bg_elevated };
        ui.painter().rect_filled(rect, CornerRadius::same(6), fill);
    }
    icons::paint(
        ui.painter(),
        egui::Rect::from_center_size(
            egui::pos2(rect.left() + 12.0, rect.center().y),
            Vec2::splat(12.0),
        ),
        icon,
        if danger && response.hovered() {
            t.danger
        } else {
            t.text_dim
        },
        1.4,
    );
    ui.painter().galley(
        egui::pos2(rect.left() + 22.0, rect.center().y - galley.size().y / 2.0),
        galley,
        if danger && response.hovered() {
            t.danger
        } else {
            t.text_dim
        },
    );
    response.on_hover_cursor(CursorIcon::PointingHand)
}

pub fn divider(ui: &mut Ui, t: &Tokens) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 1.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(0), t.border);
    ui.add_space(4.0);
}

pub fn humanize_time(timestamp: i64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            i64::try_from(duration.as_secs()).unwrap_or(i64::MAX)
        });
    let delta = now.saturating_sub(timestamp);
    if delta < 300 {
        "刚刚".to_string()
    } else if delta < 3_600 {
        format!("{} 分钟前", delta / 60)
    } else if delta < 86_400 {
        format!("{} 小时前", delta / 3_600)
    } else if delta < 172_800 {
        "昨天".to_string()
    } else {
        format!("{} 天前", delta / 86_400)
    }
}

/// 把秒数格式化成 `时:分:秒`，例如 2346 → 00:39:06。
pub fn humanize_elapsed(total_secs: u64) -> String {
    let hours = total_secs / 3_600;
    let minutes = (total_secs % 3_600) / 60;
    let seconds = total_secs % 60;
    format!("{hours:02}:{minutes:02}:{seconds:02}")
}

pub fn truncate_chars(value: &str, limit: usize) -> String {
    let mut chars = value.chars();
    let truncated = chars.by_ref().take(limit).collect::<String>();
    if chars.next().is_some() {
        format!("{truncated}…")
    } else {
        truncated
    }
}

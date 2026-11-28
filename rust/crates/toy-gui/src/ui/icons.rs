use eframe::egui::{Color32, CornerRadius, Painter, Rect, Shape, Stroke, StrokeKind, Vec2};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Sparkle,
    Chat,
    Folder,
    Settings,
    Plus,
    Search,
    Send,
    Stop,
    Copy,
    Branch,
    Trash,
    Edit,
    Refresh,
    Close,
    ChevronDown,
    ChevronRight,
    ArrowLeft,
    Check,
    Sun,
    Moon,
    Sidebar,
    Eye,
    EyeOff,
    Warning,
}

/// Draw a small vector icon inside `rect`. Icons are hand-drawn so they render
/// identically on Windows and Linux without depending on an icon font.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::too_many_lines,
    clippy::many_single_char_names
)]
pub fn paint(painter: &Painter, rect: Rect, icon: Icon, color: Color32, stroke: f32) {
    let s = rect.width().min(rect.height());
    let c = rect.center();
    let p = |x: f32, y: f32| c + Vec2::new(x * s, y * s);
    let st = Stroke::new(stroke, color);
    let corner = |px: f32| CornerRadius::same((px * s).round().clamp(0.0, 255.0) as u8);

    match icon {
        Icon::Sparkle => {
            let points = vec![
                p(0.0, -0.46),
                p(0.1, -0.12),
                p(0.46, 0.0),
                p(0.1, 0.12),
                p(0.0, 0.46),
                p(-0.1, 0.12),
                p(-0.46, 0.0),
                p(-0.1, -0.12),
            ];
            painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
        }
        Icon::Chat => {
            let bubble = Rect::from_center_size(p(0.0, -0.05), Vec2::new(s * 0.72, s * 0.5));
            painter.rect_stroke(bubble, corner(0.16), st, StrokeKind::Inside);
            painter.line_segment([p(-0.12, 0.2), p(-0.12, 0.36)], st);
            painter.line_segment([p(-0.12, 0.36), p(0.08, 0.2)], st);
        }
        Icon::Folder => {
            let points = vec![
                p(-0.38, -0.26),
                p(-0.06, -0.26),
                p(0.02, -0.14),
                p(0.38, -0.14),
                p(0.38, 0.28),
                p(-0.38, 0.28),
            ];
            painter.add(Shape::closed_line(points, st));
        }
        Icon::Settings => {
            painter.circle_stroke(c, s * 0.28, st);
            painter.circle_stroke(c, s * 0.09, st);
            for index in 0..8 {
                let angle = index as f32 * std::f32::consts::TAU / 8.0;
                let dir = Vec2::new(angle.cos(), angle.sin());
                painter.line_segment([c + dir * s * 0.3, c + dir * s * 0.4], st);
            }
        }
        Icon::Plus => {
            painter.line_segment([p(-0.28, 0.0), p(0.28, 0.0)], st);
            painter.line_segment([p(0.0, -0.28), p(0.0, 0.28)], st);
        }
        Icon::Search => {
            painter.circle_stroke(p(-0.06, -0.06), s * 0.24, st);
            painter.line_segment([p(0.12, 0.12), p(0.34, 0.34)], st);
        }
        Icon::Send => {
            let points = vec![p(-0.4, -0.32), p(0.42, 0.0), p(-0.4, 0.32), p(-0.2, 0.0)];
            painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
        }
        Icon::Stop => {
            let rect = Rect::from_center_size(c, Vec2::splat(s * 0.42));
            painter.rect_filled(rect, corner(0.1), color);
        }
        Icon::Copy => {
            let back = Rect::from_min_max(p(0.02, -0.34), p(0.3, -0.06));
            let front = Rect::from_min_max(p(-0.3, -0.12), p(-0.02, 0.3));
            painter.rect_stroke(back, corner(0.08), st, StrokeKind::Inside);
            painter.rect_stroke(front, corner(0.08), st, StrokeKind::Inside);
            painter.line_segment([p(-0.24, -0.12), p(-0.24, -0.06)], st);
            painter.line_segment([p(-0.2, -0.06), p(0.04, -0.06)], st);
        }
        Icon::Branch => {
            painter.line_segment([p(-0.3, 0.34), p(-0.3, -0.26)], st);
            painter.line_segment([p(-0.3, 0.0), p(0.18, 0.0)], st);
            painter.line_segment([p(0.18, 0.0), p(0.3, 0.12)], st);
            painter.circle_filled(p(-0.3, 0.34), s * 0.08, color);
            painter.circle_filled(p(0.3, 0.16), s * 0.08, color);
        }
        Icon::Trash => {
            painter.line_segment([p(-0.34, -0.26), p(0.34, -0.26)], st);
            painter.line_segment([p(-0.12, -0.26), p(-0.12, -0.34)], st);
            painter.line_segment([p(-0.12, -0.34), p(0.12, -0.34)], st);
            painter.line_segment([p(0.12, -0.34), p(0.12, -0.26)], st);
            painter.line_segment([p(-0.26, -0.26), p(-0.22, 0.32)], st);
            painter.line_segment([p(0.26, -0.26), p(0.22, 0.32)], st);
            painter.line_segment([p(-0.22, 0.32), p(0.22, 0.32)], st);
            painter.line_segment([p(-0.09, -0.14), p(-0.07, 0.2)], st);
            painter.line_segment([p(0.09, -0.14), p(0.07, 0.2)], st);
        }
        Icon::Eye | Icon::EyeOff => {
            // 眼型轮廓：用上下两条弧线拼出杏仁形，中间是瞳孔。
            let mut upper = Vec::new();
            let mut lower = Vec::new();
            for index in 0..=16 {
                let x = -0.44 + 0.88 * (index as f32 / 16.0);
                let y = 0.28 * (1.0 - (x / 0.44).powi(2)).max(0.0).sqrt();
                upper.push(p(x, -y));
                lower.push(p(x, y));
            }
            painter.add(Shape::line(upper, st));
            painter.add(Shape::line(lower, st));
            painter.circle_stroke(c, s * 0.11, st);
            if icon == Icon::EyeOff {
                painter.line_segment([p(-0.4, 0.4), p(0.4, -0.4)], st);
            }
        }
        Icon::Edit => {
            // 铅笔：笔身两条平行边、笔尾封口，左下角收成笔尖。
            // 笔尖是唯一伸到 0.4 以外的图标，这里和其它图标统一到 0.4 半径，避免看起来偏大。
            let tip = p(-0.4, 0.4);
            painter.line_segment([p(-0.33, 0.2), p(0.2, -0.33)], st);
            painter.line_segment([p(-0.2, 0.33), p(0.33, -0.2)], st);
            painter.line_segment([p(0.2, -0.33), p(0.33, -0.2)], st);
            painter.line_segment([p(-0.33, 0.2), tip], st);
            painter.line_segment([p(-0.2, 0.33), tip], st);
        }
        Icon::Refresh => {
            let radius = s * 0.28;
            let mut points = Vec::new();
            let start = -std::f32::consts::FRAC_PI_4;
            let sweep = std::f32::consts::TAU * 0.78;
            for index in 0..=26 {
                let angle = start + sweep * (index as f32 / 26.0);
                points.push(c + Vec2::new(angle.cos(), angle.sin()) * radius);
            }
            painter.add(Shape::line(points, st));
            let tip = c + Vec2::new(start.cos(), start.sin()) * radius;
            painter.line_segment([tip, tip + Vec2::new(-s * 0.13, s * 0.02)], st);
            painter.line_segment([tip, tip + Vec2::new(s * 0.02, s * 0.14)], st);
        }
        Icon::Close => {
            painter.line_segment([p(-0.26, -0.26), p(0.26, 0.26)], st);
            painter.line_segment([p(0.26, -0.26), p(-0.26, 0.26)], st);
        }
        Icon::ChevronDown => {
            painter.line_segment([p(-0.24, -0.12), p(0.0, 0.12)], st);
            painter.line_segment([p(0.0, 0.12), p(0.24, -0.12)], st);
        }
        Icon::ChevronRight => {
            painter.line_segment([p(-0.12, -0.24), p(0.12, 0.0)], st);
            painter.line_segment([p(0.12, 0.0), p(-0.12, 0.24)], st);
        }
        Icon::ArrowLeft => {
            painter.line_segment([p(0.3, 0.0), p(-0.3, 0.0)], st);
            painter.line_segment([p(-0.3, 0.0), p(-0.06, -0.24)], st);
            painter.line_segment([p(-0.3, 0.0), p(-0.06, 0.24)], st);
        }
        Icon::Check => {
            painter.line_segment([p(-0.3, 0.02), p(-0.08, 0.24)], st);
            painter.line_segment([p(-0.08, 0.24), p(0.32, -0.24)], st);
        }
        Icon::Sun => {
            painter.circle_stroke(c, s * 0.18, st);
            for index in 0..8 {
                let angle = index as f32 * std::f32::consts::TAU / 8.0;
                let dir = Vec2::new(angle.cos(), angle.sin());
                painter.line_segment([c + dir * s * 0.26, c + dir * s * 0.4], st);
            }
        }
        Icon::Moon => {
            let mut arc = Vec::new();
            let start = -std::f32::consts::FRAC_PI_3;
            let sweep = std::f32::consts::TAU * 0.68;
            for index in 0..=18 {
                let angle = start + sweep * (index as f32 / 18.0);
                arc.push(c + Vec2::new(angle.cos(), angle.sin()) * (s * 0.3));
            }
            painter.add(Shape::line(arc, st));
            let inner_center = c + Vec2::new(s * 0.12, -s * 0.1);
            let mut inner = Vec::new();
            let i_start = std::f32::consts::FRAC_PI_6;
            let i_sweep = std::f32::consts::TAU * 0.36;
            for index in 0..=10 {
                let angle = i_start + i_sweep * (index as f32 / 10.0);
                inner.push(inner_center + Vec2::new(angle.cos(), angle.sin()) * (s * 0.22));
            }
            painter.add(Shape::line(inner, st));
        }
        Icon::Sidebar => {
            let frame = Rect::from_center_size(c, Vec2::new(s * 0.76, s * 0.62));
            painter.rect_stroke(frame, corner(0.12), st, StrokeKind::Inside);
            let split_x = frame.left() + frame.width() * 0.34;
            painter.line_segment(
                [
                    eframe::egui::pos2(split_x, frame.top()),
                    eframe::egui::pos2(split_x, frame.bottom()),
                ],
                st,
            );
        }
        Icon::Warning => {
            let points = vec![p(0.0, -0.36), p(0.38, 0.3), p(-0.38, 0.3)];
            painter.add(Shape::closed_line(points, st));
            painter.line_segment([p(0.0, -0.14), p(0.0, 0.08)], st);
            painter.circle_filled(p(0.0, 0.2), s * 0.045, color);
        }
    }
}

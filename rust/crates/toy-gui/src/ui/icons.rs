use eframe::egui::{
    pos2, Color32, CornerRadius, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2,
};

#[allow(dead_code)]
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
    ArrowDown,
    Check,
    Sun,
    Moon,
    Sidebar,
    Eye,
    EyeOff,
    Warning,
    Shield,
    Sliders,
    Cpu,
    Terminal,
    Code,
    Wrench,
    Compass,
    Undo,
    Info,
    Plug,
    Pin,
}

/// Draw a Lucide-inspired monoline vector icon inside `rect` on a unified
/// `24×24` optical grid. Icons are pure vector geometry so they stay sharp at
/// every DPI scale on Windows and Linux without depending on an icon font.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::too_many_lines,
    clippy::many_single_char_names
)]
pub fn paint(painter: &Painter, rect: Rect, icon: Icon, color: Color32, stroke: f32) {
    let s = rect.width().min(rect.height());
    let origin = rect.center() - Vec2::splat(s * 0.5);
    let scale = s / 24.0;
    let p = |x: f32, y: f32| origin + Vec2::new(x * scale, y * scale);
    let r = |v: f32| v * scale;
    let st = Stroke::new(stroke, color);
    let corner = |px: f32| CornerRadius::same((px * scale).round().clamp(0.0, 255.0) as u8);

    let line = |pts: Vec<Pos2>| painter.add(Shape::line(pts, st));
    let closed = |pts: Vec<Pos2>| painter.add(Shape::closed_line(pts, st));

    match icon {
        Icon::Sparkle => {
            // Smooth 4-point concave Bezier star + subtle secondary twinkle dot.
            let mut pts = Vec::with_capacity(49);
            let arms = [
                (p(12.0, 2.5), p(12.0, 12.0), p(21.5, 12.0)),
                (p(21.5, 12.0), p(12.0, 12.0), p(12.0, 21.5)),
                (p(12.0, 21.5), p(12.0, 12.0), p(2.5, 12.0)),
                (p(2.5, 12.0), p(12.0, 12.0), p(12.0, 2.5)),
            ];
            for (a, ctrl, b) in arms {
                push_quad(&mut pts, a, ctrl, b, 10);
            }
            closed(pts);
            painter.circle_filled(p(19.0, 5.0), r(1.0).max(1.0), color);
        }
        Icon::Chat => {
            // Rounded speech bubble with smooth integrated tail.
            let mut bubble = Vec::with_capacity(36);
            bubble.push(p(4.0, 19.5));
            bubble.push(p(5.4, 15.8));
            push_arc(
                &mut bubble,
                p(7.0, 7.5),
                r(3.0),
                std::f32::consts::PI,
                std::f32::consts::FRAC_PI_2 * 3.0,
                6,
            );
            push_arc(
                &mut bubble,
                p(17.0, 7.5),
                r(3.0),
                -std::f32::consts::FRAC_PI_2,
                0.0,
                6,
            );
            push_arc(
                &mut bubble,
                p(17.0, 14.0),
                r(3.0),
                0.0,
                std::f32::consts::FRAC_PI_2,
                6,
            );
            bubble.push(p(8.8, 17.0));
            closed(bubble);
        }
        Icon::Folder => {
            // Rounded Lucide-style folder silhouette.
            let mut pts = Vec::with_capacity(36);
            push_arc(
                &mut pts,
                p(5.0, 7.0),
                r(2.0),
                std::f32::consts::PI,
                std::f32::consts::FRAC_PI_2 * 3.0,
                5,
            );
            pts.push(p(9.2, 5.0));
            pts.push(p(11.0, 7.5));
            push_arc(
                &mut pts,
                p(19.0, 9.5),
                r(2.0),
                -std::f32::consts::FRAC_PI_2,
                0.0,
                5,
            );
            push_arc(
                &mut pts,
                p(19.0, 17.0),
                r(2.0),
                0.0,
                std::f32::consts::FRAC_PI_2,
                5,
            );
            push_arc(
                &mut pts,
                p(5.0, 17.0),
                r(2.0),
                std::f32::consts::FRAC_PI_2,
                std::f32::consts::PI,
                5,
            );
            closed(pts);
        }
        Icon::Settings => {
            // Clean precision gear with 6 sculpted teeth and center ring.
            let center = p(12.0, 12.0);
            painter.circle_stroke(center, r(3.0), st);
            let mut pts = Vec::with_capacity(48);
            let teeth = 6;
            for i in 0..teeth {
                let base = i as f32 * std::f32::consts::TAU / teeth as f32;
                let step = std::f32::consts::TAU / teeth as f32;
                for &(frac, rad) in &[
                    (0.08, 6.4),
                    (0.22, 9.0),
                    (0.42, 9.0),
                    (0.56, 6.4),
                    (0.82, 6.4),
                ] {
                    let a = base + step * frac;
                    pts.push(center + Vec2::new(a.cos(), a.sin()) * r(rad));
                }
            }
            closed(pts);
        }
        Icon::Plus => {
            line(vec![p(5.5, 12.0), p(18.5, 12.0)]);
            line(vec![p(12.0, 5.5), p(12.0, 18.5)]);
        }
        Icon::Search => {
            painter.circle_stroke(p(10.8, 10.8), r(6.2), st);
            line(vec![p(15.4, 15.4), p(19.8, 19.8)]);
        }
        Icon::Send => {
            // Mainstream 2026 AI agent ArrowUp send icon (crisp & optically centered).
            let arrow_st = Stroke::new((stroke * 1.15).max(1.7), color);
            painter.add(Shape::line(vec![p(12.0, 18.5), p(12.0, 5.8)], arrow_st));
            painter.add(Shape::line(
                vec![p(6.5, 11.2), p(12.0, 5.7), p(17.5, 11.2)],
                arrow_st,
            ));
        }
        Icon::Stop => {
            let sq = Rect::from_center_size(p(12.0, 12.0), Vec2::splat(r(10.0)));
            painter.rect_filled(sq, corner(2.2), color);
        }
        Icon::Copy => {
            // Overlapping rounded sheets (Lucide copy).
            let front = Rect::from_min_max(p(9.0, 9.0), p(19.5, 19.5));
            painter.rect_stroke(front, corner(2.2), st, StrokeKind::Middle);
            let mut back = Vec::with_capacity(16);
            back.push(p(6.2, 15.0));
            push_arc(
                &mut back,
                p(6.5, 13.0),
                r(2.0),
                std::f32::consts::FRAC_PI_2,
                std::f32::consts::PI,
                4,
            );
            push_arc(
                &mut back,
                p(6.5, 6.5),
                r(2.0),
                std::f32::consts::PI,
                std::f32::consts::FRAC_PI_2 * 3.0,
                4,
            );
            push_arc(
                &mut back,
                p(13.0, 6.5),
                r(2.0),
                -std::f32::consts::FRAC_PI_2,
                0.0,
                4,
            );
            line(back);
        }
        Icon::Branch => {
            // Smooth curved GitBranch icon with 3 hollow circular nodes.
            painter.circle_stroke(p(7.0, 6.0), r(2.2), st);
            painter.circle_stroke(p(7.0, 18.0), r(2.2), st);
            painter.circle_stroke(p(17.0, 8.5), r(2.2), st);
            line(vec![p(7.0, 8.2), p(7.0, 15.8)]);
            let mut curve = Vec::with_capacity(12);
            push_quad(&mut curve, p(7.0, 15.6), p(7.2, 11.4), p(14.8, 9.2), 10);
            line(curve);
        }
        Icon::Trash => {
            // Clean rounded lid + tapered bin + two interior lines.
            line(vec![p(4.5, 6.8), p(19.5, 6.8)]);
            let mut handle = Vec::with_capacity(10);
            handle.push(p(9.0, 6.8));
            push_arc(
                &mut handle,
                p(10.2, 5.2),
                r(1.2),
                std::f32::consts::PI,
                std::f32::consts::FRAC_PI_2 * 3.0,
                3,
            );
            push_arc(
                &mut handle,
                p(13.8, 5.2),
                r(1.2),
                -std::f32::consts::FRAC_PI_2,
                0.0,
                3,
            );
            handle.push(p(15.0, 6.8));
            line(handle);
            let mut body = Vec::with_capacity(16);
            body.push(p(6.4, 6.8));
            body.push(p(7.3, 18.2));
            push_arc(
                &mut body,
                p(9.0, 18.2),
                r(1.7),
                std::f32::consts::PI,
                std::f32::consts::FRAC_PI_2,
                4,
            );
            push_arc(
                &mut body,
                p(15.0, 18.2),
                r(1.7),
                std::f32::consts::FRAC_PI_2,
                0.0,
                4,
            );
            body.push(p(17.6, 6.8));
            line(body);
            line(vec![p(10.2, 10.5), p(10.4, 16.0)]);
            line(vec![p(13.8, 10.5), p(13.6, 16.0)]);
        }
        Icon::Eye | Icon::EyeOff => {
            let mut upper = Vec::with_capacity(17);
            let mut lower = Vec::with_capacity(17);
            push_quad(&mut upper, p(2.8, 12.0), p(12.0, 4.2), p(21.2, 12.0), 14);
            push_quad(&mut lower, p(2.8, 12.0), p(12.0, 19.8), p(21.2, 12.0), 14);
            line(upper);
            line(lower);
            painter.circle_stroke(p(12.0, 12.0), r(2.8), st);
            if icon == Icon::EyeOff {
                line(vec![p(4.0, 20.0), p(20.0, 4.0)]);
            }
        }
        Icon::Edit => {
            // Crisp diagonal Lucide pen.
            let mut body = Vec::with_capacity(10);
            body.push(p(4.2, 19.8));
            body.push(p(5.4, 15.2));
            body.push(p(15.6, 5.0));
            body.push(p(19.0, 8.4));
            body.push(p(8.8, 18.6));
            closed(body);
            line(vec![p(13.6, 7.0), p(17.0, 10.4)]);
        }
        Icon::Refresh => {
            let center = p(12.0, 12.0);
            let mut arc = Vec::with_capacity(28);
            push_arc(
                &mut arc,
                center,
                r(7.2),
                -std::f32::consts::FRAC_PI_4,
                -std::f32::consts::FRAC_PI_4 + std::f32::consts::TAU * 0.78,
                24,
            );
            line(arc);
            let tip = p(17.1, 6.9);
            line(vec![p(13.4, 7.2), tip, p(16.8, 10.6)]);
        }
        Icon::Undo => {
            // Lucide RotateCcw counter-clockwise arc + arrowhead.
            let center = p(12.0, 12.2);
            let mut arc = Vec::with_capacity(28);
            push_arc(
                &mut arc,
                center,
                r(7.0),
                -std::f32::consts::FRAC_PI_4 * 3.0,
                std::f32::consts::FRAC_PI_2 * 2.0 + std::f32::consts::FRAC_PI_4,
                24,
            );
            line(arc);
            let tip = p(7.0, 7.3);
            line(vec![p(7.0, 3.8), tip, p(10.6, 7.3)]);
        }
        Icon::Close => {
            line(vec![p(6.5, 6.5), p(17.5, 17.5)]);
            line(vec![p(17.5, 6.5), p(6.5, 17.5)]);
        }
        Icon::ChevronDown => {
            line(vec![p(6.5, 9.2), p(12.0, 14.8), p(17.5, 9.2)]);
        }
        Icon::ChevronRight => {
            line(vec![p(9.2, 6.5), p(14.8, 12.0), p(9.2, 17.5)]);
        }
        Icon::ArrowLeft => {
            line(vec![p(18.5, 12.0), p(5.8, 12.0)]);
            line(vec![p(11.2, 6.5), p(5.7, 12.0), p(11.2, 17.5)]);
        }
        Icon::ArrowDown => {
            line(vec![p(12.0, 5.5), p(12.0, 18.2)]);
            line(vec![p(6.8, 13.0), p(12.0, 18.3), p(17.2, 13.0)]);
        }
        Icon::Check => {
            line(vec![p(5.2, 12.4), p(9.8, 17.0), p(19.0, 7.4)]);
        }
        Icon::Sun => {
            let center = p(12.0, 12.0);
            painter.circle_stroke(center, r(4.0), st);
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::TAU / 8.0;
                let dir = Vec2::new(a.cos(), a.sin());
                line(vec![center + dir * r(6.6), center + dir * r(9.2)]);
            }
        }
        Icon::Moon => {
            // Seamless closed crescent moon (outer + inner arcs meet cleanly).
            let mut pts = Vec::with_capacity(34);
            let outer_c = p(12.2, 12.2);
            push_arc(
                &mut pts,
                outer_c,
                r(7.6),
                0.32,
                std::f32::consts::TAU - 1.32,
                20,
            );
            let first = pts[0];
            let last = *pts.last().unwrap_or(&first);
            push_quad(&mut pts, last, p(10.5, 13.5), first, 12);
            closed(pts);
        }
        Icon::Sidebar => {
            let frame = Rect::from_min_max(p(3.5, 4.5), p(20.5, 19.5));
            painter.rect_stroke(frame, corner(2.4), st, StrokeKind::Middle);
            line(vec![p(9.2, 4.5), p(9.2, 19.5)]);
        }
        Icon::Warning => {
            let mut tri = Vec::with_capacity(16);
            push_quad(&mut tri, p(10.8, 4.8), p(12.0, 3.0), p(13.2, 4.8), 4);
            push_quad(&mut tri, p(19.6, 17.2), p(20.6, 19.2), p(18.4, 19.2), 4);
            push_quad(&mut tri, p(5.6, 19.2), p(3.4, 19.2), p(4.4, 17.2), 4);
            closed(tri);
            line(vec![p(12.0, 9.2), p(12.0, 13.8)]);
            painter.circle_filled(p(12.0, 16.5), r(1.0).max(1.0), color);
        }
        Icon::Shield => {
            // Smooth Lucide shield silhouette.
            let mut pts = Vec::with_capacity(24);
            pts.push(p(12.0, 3.2));
            pts.push(p(19.2, 6.2));
            pts.push(p(19.2, 11.4));
            push_quad(&mut pts, p(19.2, 11.4), p(19.0, 17.2), p(12.0, 20.8), 8);
            push_quad(&mut pts, p(12.0, 20.8), p(5.0, 17.2), p(4.8, 11.4), 8);
            pts.push(p(4.8, 6.2));
            closed(pts);
        }
        Icon::Sliders => {
            // Three horizontal slider tracks with crisp circular knobs.
            for &(y, knob_x) in &[(6.5, 9.0), (12.0, 15.2), (17.5, 10.5)] {
                line(vec![p(4.0, y), p(knob_x - 2.0, y)]);
                line(vec![p(knob_x + 2.0, y), p(20.0, y)]);
                painter.circle_stroke(p(knob_x, y), r(2.0), st);
            }
        }
        Icon::Cpu => {
            // Precision chip/model icon.
            let outer = Rect::from_min_max(p(6.5, 6.5), p(17.5, 17.5));
            painter.rect_stroke(outer, corner(2.0), st, StrokeKind::Middle);
            let inner = Rect::from_min_max(p(10.0, 10.0), p(14.0, 14.0));
            painter.rect_stroke(inner, corner(0.8), st, StrokeKind::Middle);
            for offset in [9.5, 14.5] {
                line(vec![p(offset, 3.5), p(offset, 6.5)]);
                line(vec![p(offset, 17.5), p(offset, 20.5)]);
                line(vec![p(3.5, offset), p(6.5, offset)]);
                line(vec![p(17.5, offset), p(20.5, offset)]);
            }
        }
        Icon::Terminal => {
            // Rounded terminal frame with `>_` prompt.
            let frame = Rect::from_min_max(p(3.5, 4.5), p(20.5, 19.5));
            painter.rect_stroke(frame, corner(2.4), st, StrokeKind::Middle);
            line(vec![p(7.5, 9.2), p(10.6, 12.2), p(7.5, 15.2)]);
            line(vec![p(12.2, 15.2), p(16.6, 15.2)]);
        }
        Icon::Code => {
            // Crisp `</>` brackets.
            line(vec![p(8.2, 7.6), p(3.8, 12.0), p(8.2, 16.4)]);
            line(vec![p(15.8, 7.6), p(20.2, 12.0), p(15.8, 16.4)]);
            line(vec![p(13.6, 5.8), p(10.4, 18.2)]);
        }
        Icon::Wrench => {
            // Clean diagonal wrench.
            let mut head = Vec::with_capacity(18);
            push_arc(
                &mut head,
                p(15.8, 8.2),
                r(4.4),
                0.75,
                std::f32::consts::TAU - 0.85,
                14,
            );
            line(head);
            line(vec![p(13.2, 6.8), p(15.6, 9.2), p(18.6, 6.2)]);
            line(vec![p(12.6, 11.4), p(5.6, 18.4)]);
            painter.circle_stroke(p(5.4, 18.6), r(1.3), st);
        }
        Icon::Compass => {
            painter.circle_stroke(p(12.0, 12.0), r(8.2), st);
            closed(vec![
                p(15.8, 8.2),
                p(13.4, 13.4),
                p(8.2, 15.8),
                p(10.6, 10.6),
            ]);
        }
        Icon::Info => {
            painter.circle_stroke(p(12.0, 12.0), r(8.2), st);
            line(vec![p(12.0, 11.2), p(12.0, 16.2)]);
            painter.circle_filled(p(12.0, 8.2), r(1.0).max(1.0), color);
        }
        Icon::Plug => {
            // Clean API/connector plug icon.
            line(vec![p(9.0, 3.8), p(9.0, 8.0)]);
            line(vec![p(15.0, 3.8), p(15.0, 8.0)]);
            let mut body = Vec::with_capacity(16);
            body.push(p(6.5, 8.0));
            body.push(p(17.5, 8.0));
            body.push(p(17.5, 11.2));
            push_arc(
                &mut body,
                p(12.0, 11.2),
                r(5.5),
                0.0,
                std::f32::consts::PI,
                12,
            );
            closed(body);
            line(vec![p(12.0, 16.7), p(12.0, 20.5)]);
        }
        Icon::Pin => {
            // Crisp diagonal pushpin on 24x24 optical grid.
            line(vec![p(12.0, 17.0), p(12.0, 21.5)]);
            closed(vec![
                p(9.0, 4.0),
                p(15.0, 4.0),
                p(14.5, 10.5),
                p(18.0, 14.0),
                p(18.0, 16.5),
                p(6.0, 16.5),
                p(6.0, 14.0),
                p(9.5, 10.5),
            ]);
        }
    }
}

/// Paint a tiny crisp vector ring gauge (used for context window usage meter).
pub fn paint_ring_gauge(
    painter: &Painter,
    center: Pos2,
    radius: f32,
    fraction: f32,
    track: Color32,
    fill: Color32,
) {
    painter.circle_stroke(center, radius, Stroke::new(1.5, track));
    let clamped = fraction.clamp(0.0, 1.0);
    if clamped > 0.01 {
        let mut pts = Vec::with_capacity(20);
        let start = -std::f32::consts::FRAC_PI_2;
        push_arc(
            &mut pts,
            center,
            radius,
            start,
            start + std::f32::consts::TAU * clamped,
            18,
        );
        painter.add(Shape::line(pts, Stroke::new(1.7, fill)));
    }
}

fn push_quad(pts: &mut Vec<Pos2>, start: Pos2, ctrl: Pos2, end: Pos2, steps: usize) {
    #[allow(clippy::cast_precision_loss)]
    for step in 0..=steps {
        let ratio = step as f32 / steps as f32;
        let inv = 1.0 - ratio;
        let px = inv * inv * start.x + 2.0 * inv * ratio * ctrl.x + ratio * ratio * end.x;
        let py = inv * inv * start.y + 2.0 * inv * ratio * ctrl.y + ratio * ratio * end.y;
        pts.push(pos2(px, py));
    }
}

fn push_arc(pts: &mut Vec<Pos2>, center: Pos2, radius: f32, start: f32, end: f32, steps: usize) {
    #[allow(clippy::cast_precision_loss)]
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let angle = start + (end - start) * t;
        pts.push(center + Vec2::new(angle.cos(), angle.sin()) * radius);
    }
}

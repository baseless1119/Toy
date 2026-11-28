use super::*;
use eframe::egui;

#[test]
fn title_elision_respects_pixels_and_keeps_unicode_valid() {
    let context = egui::Context::default();
    let mut output = context.run_ui(egui::RawInput::default(), |ui| {
        let font = FontId::proportional(crate::theme::TEXT_UI);
        for width in [0.0, 5.0, 48.0, 120.0, 500.0] {
            for title in [
                "项目名称与会话标题测试",
                "WWW vs iii — a long project name",
                "短",
            ] {
                let fitted = fit_text(ui, title, width, &font);
                let size = ui
                    .painter()
                    .layout_no_wrap(fitted.clone(), font.clone(), Color32::WHITE)
                    .size();
                assert!(size.x <= width + 0.1, "{fitted:?}: {size:?} > {width}");
                assert!(title == fitted || fitted.is_empty() || fitted.ends_with('…'));
            }
        }
    });
    output.textures_delta.clear();
}

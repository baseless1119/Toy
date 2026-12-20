#![cfg_attr(all(target_os = "windows", not(test)), windows_subsystem = "windows")]

mod app;
mod client;
mod context_capacity;
mod fonts;
mod icon;
mod markdown;
mod projects;
mod prompt_history;
mod session_state;
mod settings;
#[cfg(test)]
mod test_support;
mod theme;
mod tray;
mod ui;
mod updater;
mod worker;

fn main() -> eframe::Result<()> {
    updater::cleanup_old_binary();
    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_inner_size([1280.0, 820.0])
        .with_min_inner_size([900.0, 560.0])
        .with_title("Toy");
    if let Some(icon) = icon::load_window_icon() {
        viewport = viewport.with_icon(std::sync::Arc::new(icon));
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "Toy",
        options,
        Box::new(|cc| Ok(Box::new(app::ToyApp::new(cc)))),
    )
}

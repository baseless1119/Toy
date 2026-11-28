use super::*;
use eframe::App;

#[test]
fn hidden_ui_logic_drains_canonical_completion_and_finishes_exit() {
    let project = Project::new();
    let mut app = app(&project);
    let tx = task(&mut app, &project.0, "seed");
    app.request_exit();
    let mut tree = completed(app.session_tree.clone().expect("tree"));
    let expected = runtime::save_session_state(&project.0, "seed", &mut tree).expect("worker save");
    tx.send(UiEvent::SessionFinished {
        tree: Some(tree.clone()),
        error: None,
        save_error: None,
    })
    .expect("completion");
    let context = egui::Context::default();
    let mut frame = eframe::Frame::_new_kittest();
    // No call to App::ui: hidden windows must still consume completion.
    app.logic(&context, &mut frame);
    assert!(app.turns.is_empty());
    assert!(!app.running);
    assert_eq!(app.session, Some(expected.clone()));
    assert_eq!(
        runtime::load_session_state(&project.0, "seed").expect("disk"),
        (expected, tree)
    );
    assert!(app.try_finish_exit().expect("saved exit"));
}

#[test]
fn actual_app_ui_draws_chat_and_settings_with_the_new_font_stack() {
    let project = Project::new();
    let mut app = app(&project);
    app.remember_workspace(&project.0);
    let second = Project::new();
    app.remember_workspace(&second.0);
    let context = egui::Context::default();
    crate::theme::apply(&context, app.settings.theme);
    // Install system CJK fonts when available, exactly as the product does;
    // a headless runner is not required to have a particular language pack.
    let _ = crate::fonts::install(&context);
    let mut frame = eframe::Frame::_new_kittest();
    for settings in [false, true] {
        app.settings_open = settings;
        let mut output = context.run_ui(egui::RawInput::default(), |ui| {
            app.logic(ui.ctx(), &mut frame);
            app.ui(ui, &mut frame);
        });
        // This headless test has no GPU texture uploader.
        output.textures_delta.clear();
        assert!(!output.shapes.is_empty(), "settings screen: {settings}");
        assert!(app.error.is_none(), "{:?}", app.error);
    }
}

#[test]
fn project_dialog_stays_centered_on_reopen_and_viewport_resize() {
    let project = Project::new();
    let mut app = app(&project);
    let context = egui::Context::default();
    crate::theme::apply(&context, app.settings.theme);
    for size in [egui::vec2(1280.0, 820.0), egui::vec2(1000.0, 680.0)] {
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
        app.open_project_open = false;
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(rect),
                ..Default::default()
            },
            |ui| crate::ui::dialogs::show(&mut app, ui.ctx()),
        );
        output.textures_delta.clear();
        app.open_project_dialog();
        for _ in 0..3 {
            let mut output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(rect),
                    ..Default::default()
                },
                |ui| crate::ui::dialogs::show(&mut app, ui.ctx()),
            );
            output.textures_delta.clear();
        }
        let dialog = context
            .memory(|memory| memory.area_rect(egui::Id::new("open_project_dialog")))
            .expect("dialog");
        assert!(
            dialog.center().distance(rect.center()) < 3.0,
            "{dialog:?} vs {rect:?}"
        );
    }
}

#[test]
fn project_removal_waits_for_confirmation_and_escape_preserves_the_project() {
    let project = Project::new();
    let mut app = app(&project);
    app.remember_workspace(&project.0);
    app.input = "unsent draft".into();
    let tx = task(&mut app, &project.0, "seed");
    app.pending_remove_project = Some(project.0.clone());
    let context = egui::Context::default();
    for escape in [false, false, true] {
        let mut input = egui::RawInput::default();
        if escape {
            input.events.push(egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            });
        }
        let mut output = context.run_ui(input, |ui| {
            crate::ui::dialogs::show(&mut app, ui.ctx());
        });
        output.textures_delta.clear();
        assert_eq!(app.pending_remove_project.is_none(), escape);
        assert_eq!(app.projects.len(), 1);
        assert_eq!(app.project_root.as_ref(), Some(&project.0));
        assert_eq!(app.current_id.as_deref(), Some("seed"));
        assert_eq!(app.input, "unsent draft");
        assert!(!app.turns[&(project.0.clone(), "seed".into())]
            .cancel
            .load(Ordering::Acquire));
    }
    drop(tx);
}

#[test]
fn screenshot_event_hands_pixels_back_to_app_then_closes_without_tray_hiding() {
    let project = Project::new();
    let mut app = app(&project);
    let path = project.0.join("shot.png");
    app.shot_path = Some(path.clone());
    app.shot_frames = 23;
    let context = egui::Context::default();
    let mut output = context.run_ui(egui::RawInput::default(), |ui| {
        app.capture_if_requested(ui.ctx());
    });
    output.textures_delta.clear();
    assert!(output
        .viewport_output
        .values()
        .flat_map(|viewport| &viewport.commands)
        .any(|command| matches!(command, egui::ViewportCommand::Screenshot(_))));
    assert!(app.shot_requested);
    assert!(!path.exists());
    let input = egui::RawInput {
        events: vec![egui::Event::Screenshot {
            viewport_id: egui::ViewportId::ROOT,
            user_data: egui::UserData::default(),
            image: Arc::new(egui::ColorImage::filled([2, 2], egui::Color32::GREEN)),
        }],
        ..Default::default()
    };
    let mut output = context.run_ui(input, |ui| {
        app.capture_if_requested(ui.ctx());
    });
    output.textures_delta.clear();
    assert!(app.shot_path.is_none());
    assert!(app.quit_from_tray);
    assert!(output
        .viewport_output
        .values()
        .flat_map(|viewport| &viewport.commands)
        .any(|command| matches!(command, egui::ViewportCommand::Close)));
    let decoder = png::Decoder::new(std::io::BufReader::new(
        std::fs::File::open(path).expect("PNG file"),
    ));
    let reader = decoder.read_info().expect("PNG");
    assert_eq!((reader.info().width, reader.info().height), (2, 2));
}

fn text_bounds(shape: &egui::Shape, texts: &mut Vec<(String, egui::Rect)>) {
    match shape {
        egui::Shape::Text(text) => texts.push((
            text.galley.job.text.clone(),
            egui::Rect::from_min_size(text.pos, text.galley.size()),
        )),
        egui::Shape::Vec(shapes) => {
            for shape in shapes {
                text_bounds(shape, texts);
            }
        }
        _ => {}
    }
}

#[test]
fn minimum_window_keeps_controls_visible_with_long_titles_and_model_names() {
    let project = Project::new();
    let mut app = app(&project);
    app.remember_workspace(&project.0);
    app.session.as_mut().expect("session").meta.title =
        Some("Long session title 中文标题 ".repeat(20));
    app.settings.model = "Long provider model name ".repeat(20);
    app.status = "A long status message ".repeat(100);
    app.error = Some("A long error message ".repeat(100));
    app.last_usage.input_tokens = 25_000;
    app.last_usage.output_tokens = 1000;
    let mut frame = eframe::Frame::_new_kittest();
    for theme in [
        crate::settings::ThemeMode::Light,
        crate::settings::ThemeMode::Dark,
    ] {
        for sidebar in [None, Some(true), Some(false)] {
            let context = egui::Context::default();
            crate::theme::apply(&context, theme);
            app.settings.theme = theme;
            app.sidebar_open = sidebar;
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 560.0));
            for pass in 0..3 {
                let mut output = context.run_ui(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ui| app.ui(ui, &mut frame),
                );
                output.textures_delta.clear();
                // Panels use the previous pass to settle their height.
                if pass < 2 {
                    continue;
                }
                let mut texts = Vec::new();
                for shape in output.shapes {
                    text_bounds(&shape.shape, &mut texts);
                }
                let command = texts
                    .iter()
                    .find(|(text, _)| text.contains("命令"))
                    .expect("command button");
                assert!(screen.contains_rect(command.1), "{sidebar:?}: {command:?}");
                for label in ["更多", "详情", "复制"] {
                    let matches = texts
                        .iter()
                        .filter(|(text, _)| text == label)
                        .collect::<Vec<_>>();
                    assert!(
                        !matches.is_empty(),
                        "missing {label}, sidebar {sidebar:?}: {texts:?}"
                    );
                    for (_, rect) in matches {
                        assert!(screen.contains_rect(*rect), "{label}: {rect:?}");
                    }
                }
                assert_eq!(
                    crate::ui::sidebar::expanded(&app, &context),
                    sidebar.unwrap_or(false)
                );
            }
        }
    }
}

#[test]
fn search_shortcut_reveals_a_collapsed_sidebar() {
    let project = Project::new();
    let mut app = app(&project);
    app.sidebar_open = Some(false);
    let context = egui::Context::default();
    let modifiers = egui::Modifiers {
        ctrl: true,
        command: true,
        ..Default::default()
    };
    let mut output = context.run_ui(
        egui::RawInput {
            events: vec![
                egui::Event::ModifiersChanged(modifiers),
                egui::Event::Key {
                    key: egui::Key::F,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers,
                },
            ],
            ..Default::default()
        },
        |ui| app.handle_shortcuts(ui.ctx()),
    );
    output.textures_delta.clear();
    assert_eq!(app.sidebar_open, Some(true));
    assert!(app.focus_session_search);
}

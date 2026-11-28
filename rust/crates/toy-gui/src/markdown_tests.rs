use super::*;

fn paragraph_text(block: &Block) -> String {
    let Block::Paragraph(spans) = block else {
        panic!("expected paragraph: {block:?}")
    };
    spans.iter().map(|span| span.text.as_str()).collect()
}

#[test]
fn list_markers_preserve_kind_start_and_nested_numbering() {
    let blocks = parse("- 无序一\n- 无序二\n\n7. 编号七\n8. 编号八\n   - 内层\n9. 编号九");
    let lines = blocks.iter().map(paragraph_text).collect::<Vec<_>>();
    assert_eq!(
        lines,
        [
            "• 无序一",
            "• 无序二",
            "7. 编号七",
            "8. 编号八",
            "    • 内层",
            "9. 编号九"
        ]
    );
}

#[test]
fn table_preserves_columns_alignment_inline_styles_and_empty_cells() {
    let blocks = parse("| 名称 | 文档 | 数量 |\n| :--- | :---: | ---: |\n| **Toy** | [说明](https://example.com) | 2 |\n| 空 | | 0 |");
    let [Block::Table(table)] = blocks.as_slice() else {
        panic!("{blocks:?}")
    };
    assert_eq!(
        table.alignments,
        [Alignment::Left, Alignment::Center, Alignment::Right]
    );
    assert_eq!(table.header.len(), 3);
    assert_eq!(table.rows.len(), 2);
    assert!(table.rows[0][0][0].strong);
    assert_eq!(
        table.rows[0][1][0].link.as_deref(),
        Some("https://example.com")
    );
    assert!(table.rows[1][1].is_empty());
}

#[test]
fn table_header_and_cells_are_painted_inside_their_clip() {
    let ctx = egui::Context::default();
    let theme = crate::theme::tokens(crate::settings::ThemeMode::Light);
    for pass in 0..3 {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.add_space(120.0);
            egui::ScrollArea::vertical().show(ui, |ui| {
                render(
                    ui,
                    "| Name | Value |\n| --- | --- |\n| alpha | beta |",
                    &theme,
                );
            });
        });
        output.textures_delta.clear();
        if pass == 2 {
            for expected in ["Name", "Value", "alpha", "beta"] {
                assert!(
                    output.shapes.iter().any(|shape| {
                        if let egui::Shape::Text(text) = &shape.shape {
                            text.galley.job.text == expected
                                && shape.clip_rect.intersects(text.visual_bounding_rect())
                        } else {
                            false
                        }
                    }),
                    "table text clipped: {expected}"
                );
            }
        }
    }
}

#[test]
fn inline_code_does_not_leak_into_the_text_after_it() {
    let blocks = parse("`one` `two` normal [中文](https://example.com)");
    let Block::Paragraph(spans) = &blocks[0] else {
        panic!("{blocks:?}")
    };
    assert!(spans
        .iter()
        .any(|span| span.text.contains("normal") && !span.code));
    let text: String = spans.iter().map(|span| span.text.as_str()).collect();
    let start = text.find("中文").expect("link label");
    let char_index = text[..start].chars().count();
    assert_eq!(link_at(spans, char_index), Some("https://example.com"));
    assert_eq!(link_at(spans, char_index + 2), None);
    assert!(!openable_url("javascript:alert(1)"));
    assert!(!openable_url("data:text/html,hello"));
}

#[test]
fn links_open_only_the_clicked_target_with_real_pointer_events() {
    for url in ["https://example.com/docs", "javascript:alert(1)"] {
        let context = egui::Context::default();
        let t = crate::theme::tokens(crate::settings::ThemeMode::Light);
        crate::theme::apply(&context, crate::settings::ThemeMode::Light);
        let spans = vec![Span {
            text: "Open documentation".into(),
            link: Some(url.into()),
            ..Span::default()
        }];
        let mut rect = egui::Rect::NOTHING;
        for _ in 0..2 {
            let mut output = context.run_ui(egui::RawInput::default(), |ui| {
                rect = render_spans(ui, &spans, None, egui::Align::LEFT, &t).rect;
            });
            output.textures_delta.clear();
        }
        let mut opened = Vec::new();
        for pressed in [true, false] {
            let pos = rect.left_top() + egui::vec2(4.0, rect.height() / 2.0);
            let mut output = context.run_ui(
                egui::RawInput {
                    events: vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                    ..Default::default()
                },
                |ui| {
                    render_spans(ui, &spans, None, egui::Align::LEFT, &t);
                },
            );
            output.textures_delta.clear();
            for command in output.platform_output.commands {
                if let egui::OutputCommand::OpenUrl(request) = command {
                    opened.push(request.url);
                }
            }
        }
        if openable_url(url) {
            assert_eq!(opened, [url]);
        } else {
            assert_eq!(opened, Vec::<String>::new());
        }
    }
}

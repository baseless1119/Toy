use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use eframe::egui::{self, Align, Color32, CornerRadius, Layout, Margin, RichText, Stroke};

use crate::markdown::hash_str;
use crate::theme::{self, Tokens};

pub(super) const MAX_CHAT_PARSE_CACHE_ENTRIES: usize = 256;

#[derive(Clone)]
pub(super) enum CachedMemoryBody {
    Markdown(Arc<str>),
    PrettyJson(Arc<str>),
}

#[derive(Clone)]
pub(super) struct ParsedDiffPreview {
    path: String,
    added: usize,
    removed: usize,
    lines: Vec<(DiffLineKind, String)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DiffLineKind {
    Removed,
    Added,
}

type DiffCacheMap = HashMap<u64, (String, String, Option<Arc<ParsedDiffPreview>>)>;

thread_local! {
    static MEMORY_BODY_CACHE: RefCell<HashMap<u64, (String, CachedMemoryBody)>> =
        RefCell::new(HashMap::new());
    static DIFF_PREVIEW_CACHE: RefCell<DiffCacheMap> = RefCell::new(HashMap::new());
}

fn diff_cache_key(tool_name: &str, input: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    tool_name.hash(&mut hasher);
    input.hash(&mut hasher);
    hasher.finish()
}

pub(super) fn cached_diff_preview(tool_name: &str, input: &str) -> Option<Arc<ParsedDiffPreview>> {
    if !matches!(tool_name, "edit_file" | "write_file") {
        return None;
    }
    let key = diff_cache_key(tool_name, input);
    DIFF_PREVIEW_CACHE.with(|cache| {
        if let Some((cached_tool, cached_input, preview)) = cache.borrow().get(&key) {
            if cached_tool == tool_name && cached_input == input {
                return preview.clone();
            }
        }
        let parsed = parse_diff_preview(tool_name, input).map(Arc::new);
        let mut cache = cache.borrow_mut();
        if cache.len() >= MAX_CHAT_PARSE_CACHE_ENTRIES {
            cache.clear();
        }
        cache.insert(
            key,
            (tool_name.to_owned(), input.to_owned(), parsed.clone()),
        );
        parsed
    })
}

fn parse_diff_preview(tool_name: &str, input: &str) -> Option<ParsedDiffPreview> {
    const MAX_DIFF_PREVIEW_LINES: usize = 80;
    let value = serde_json::from_str::<serde_json::Value>(input).ok()?;
    let path = ["path", "file_path", "filePath"]
        .iter()
        .find_map(|key| value.get(key).and_then(serde_json::Value::as_str))
        .unwrap_or("(未指定路径)")
        .to_string();
    let mut lines = Vec::new();
    let mut removed = 0usize;
    let mut added = 0usize;
    if tool_name == "edit_file" {
        let old_str = value
            .get("old_string")
            .or_else(|| value.get("oldString"))
            .and_then(serde_json::Value::as_str)?;
        let new_str = value
            .get("new_string")
            .or_else(|| value.get("newString"))
            .and_then(serde_json::Value::as_str)?;
        for line in old_str.lines() {
            removed += 1;
            if lines.len() < MAX_DIFF_PREVIEW_LINES {
                lines.push((DiffLineKind::Removed, line.to_string()));
            }
        }
        for line in new_str.lines() {
            added += 1;
            if lines.len() < MAX_DIFF_PREVIEW_LINES {
                lines.push((DiffLineKind::Added, line.to_string()));
            }
        }
    } else if tool_name == "write_file" {
        let content = value.get("content").and_then(serde_json::Value::as_str)?;
        for line in content.lines() {
            added += 1;
            if lines.len() < MAX_DIFF_PREVIEW_LINES {
                lines.push((DiffLineKind::Added, line.to_string()));
            }
        }
    } else {
        return None;
    }
    Some(ParsedDiffPreview {
        path,
        added,
        removed,
        lines,
    })
}

pub(super) fn render_diff_card(ui: &mut egui::Ui, diff: &ParsedDiffPreview, t: &Tokens) {
    let added_bg = Color32::from_rgba_unmultiplied(63, 185, 80, 28);
    let removed_bg = Color32::from_rgba_unmultiplied(248, 81, 73, 28);
    egui::Frame::new()
        .fill(t.code_bg)
        .stroke(Stroke::new(1.0, t.border))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(&diff.path)
                        .monospace()
                        .size(theme::TEXT_SMALL)
                        .strong()
                        .color(t.text),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if diff.removed > 0 {
                        ui.label(
                            RichText::new(format!("-{}", diff.removed))
                                .monospace()
                                .size(theme::TEXT_SMALL)
                                .color(t.danger),
                        );
                    }
                    if diff.added > 0 {
                        ui.label(
                            RichText::new(format!("+{}", diff.added))
                                .monospace()
                                .size(theme::TEXT_SMALL)
                                .color(t.success),
                        );
                    }
                });
            });
            ui.add_space(4.0);
            egui::ScrollArea::vertical()
                .id_salt(("diff_preview", &diff.path, diff.added, diff.removed))
                .max_height(220.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    for (kind, line) in &diff.lines {
                        let (prefix, bg, fg) = match kind {
                            DiffLineKind::Removed => ("-", removed_bg, t.danger),
                            DiffLineKind::Added => ("+", added_bg, t.success),
                        };
                        egui::Frame::new()
                            .fill(bg)
                            .inner_margin(Margin::symmetric(6, 1))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(format!("{prefix} {line}"))
                                            .monospace()
                                            .size(theme::TEXT_SMALL)
                                            .color(fg),
                                    )
                                    .wrap(),
                                );
                            });
                    }
                    let total = diff.added + diff.removed;
                    if total > diff.lines.len() {
                        ui.add_space(3.0);
                        ui.label(
                            RichText::new(format!(
                                "… 还有 {} 行变更（切换「参数」或点击「查看完整内容」阅读全部）",
                                total - diff.lines.len()
                            ))
                            .size(theme::TEXT_SMALL)
                            .color(t.text_faint),
                        );
                    }
                });
        });
}

pub(super) fn cached_memory_body(text: &str) -> CachedMemoryBody {
    let key = hash_str(text);
    MEMORY_BODY_CACHE.with(|cache| {
        if let Some((cached_input, body)) = cache.borrow().get(&key) {
            if cached_input == text {
                return body.clone();
            }
        }
        let body = match serde_json::from_str::<serde_json::Value>(text) {
            Ok(serde_json::Value::String(body)) => CachedMemoryBody::Markdown(Arc::from(body)),
            Ok(value) if value.is_object() || value.is_array() => CachedMemoryBody::PrettyJson(
                Arc::from(serde_json::to_string_pretty(&value).unwrap_or_default()),
            ),
            _ => CachedMemoryBody::Markdown(Arc::from(text)),
        };
        let mut cache = cache.borrow_mut();
        if cache.len() >= MAX_CHAT_PARSE_CACHE_ENTRIES {
            cache.clear();
        }
        cache.insert(key, (text.to_owned(), body.clone()));
        body
    })
}

/// 将任意长文本折叠空白并截取前 `max_chars` 个字符，避免对大参数先全量 `split_whitespace().collect()`。
pub(super) fn compact_preview_chars(input: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity(max_chars.min(input.len()));
    let mut count = 0usize;
    let mut need_space = false;
    let mut truncated = false;

    for ch in input.chars() {
        if ch.is_whitespace() {
            if count > 0 {
                need_space = true;
            }
            continue;
        }
        if need_space {
            if count >= max_chars {
                truncated = true;
                break;
            }
            out.push(' ');
            count += 1;
            need_space = false;
        }
        if count >= max_chars {
            truncated = true;
            break;
        }
        out.push(ch);
        count += 1;
    }

    if truncated {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::cached_diff_preview;

    #[test]
    fn diff_preview_cache_keys_on_tool_name_and_input() {
        let payload = r#"{"path":"a.rs","old_string":"old","new_string":"new","content":"hello"}"#;
        let edit = cached_diff_preview("edit_file", payload).expect("edit diff");
        let write = cached_diff_preview("write_file", payload).expect("write diff");
        assert_eq!(edit.removed, 1);
        assert_eq!(edit.added, 1);
        assert_eq!(write.removed, 0);
        assert_eq!(write.added, 1);
    }
}

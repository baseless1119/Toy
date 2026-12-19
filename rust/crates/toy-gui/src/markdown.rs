use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use eframe::egui::{self, Color32, FontId, Stroke, TextStyle};
use pulldown_cmark::{Alignment, CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

use crate::theme::Tokens;

const MAX_MARKDOWN_LEN: usize = 360_000;
const MAX_MARKDOWN_CACHE_ENTRIES: usize = 256;
const MAX_HIGHLIGHT_CACHE_ENTRIES: usize = 1024;

#[cfg(test)]
#[path = "markdown_tests.rs"]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum HighlightLang {
    Plain,
    Bash,
    PowerShell,
    Json,
    Generic,
}

#[derive(Clone, Copy)]
enum HighlightToken {
    Comment,
    String,
    Number,
    Keyword,
}

struct CachedMarkdown {
    text: String,
    blocks: Arc<[Block]>,
    last_used: u64,
}

struct CachedHighlight {
    line: String,
    tokens: Arc<[(usize, usize, HighlightToken)]>,
    last_used: u64,
}

#[derive(Default)]
struct MarkdownCacheState {
    tick: u64,
    entries: HashMap<u64, CachedMarkdown>,
}

#[derive(Default)]
struct HighlightCacheState {
    tick: u64,
    entries: HashMap<(HighlightLang, u64), CachedHighlight>,
}

struct StreamingMarkdownEntry {
    key: u64,
    text: String,
    blocks: Arc<[Block]>,
}

thread_local! {
    static MARKDOWN_CACHE: RefCell<MarkdownCacheState> = RefCell::new(MarkdownCacheState::default());
    static STREAMING_MARKDOWN_CACHE: RefCell<Option<StreamingMarkdownEntry>> =
        const { RefCell::new(None) };
    static HIGHLIGHT_CACHE: RefCell<HighlightCacheState> =
        RefCell::new(HighlightCacheState::default());
}

pub(crate) fn hash_str(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

fn evict_oldest_quarter<K: Eq + Hash + Clone, V>(
    entries: &mut HashMap<K, V>,
    max_entries: usize,
    last_used: impl Fn(&V) -> u64,
) {
    if entries.len() < max_entries {
        return;
    }
    let remove_count = (max_entries / 4).max(1);
    let mut ages: Vec<(u64, K)> = entries
        .iter()
        .map(|(k, v)| (last_used(v), k.clone()))
        .collect();
    ages.sort_unstable_by_key(|(stamp, _)| *stamp);
    for (_, key) in ages.into_iter().take(remove_count) {
        entries.remove(&key);
    }
}

fn parse_cached(text: &str) -> Arc<[Block]> {
    let key = hash_str(text);
    MARKDOWN_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        cache.tick = cache.tick.wrapping_add(1);
        let now = cache.tick;
        if let Some(entry) = cache.entries.get_mut(&key) {
            if entry.text == text {
                entry.last_used = now;
                return Arc::clone(&entry.blocks);
            }
        }
        let blocks: Arc<[Block]> = parse(text).into();
        evict_oldest_quarter(&mut cache.entries, MAX_MARKDOWN_CACHE_ENTRIES, |entry| {
            entry.last_used
        });
        cache.entries.insert(
            key,
            CachedMarkdown {
                text: text.to_owned(),
                blocks: Arc::clone(&blocks),
                last_used: now,
            },
        );
        blocks
    })
}

fn parse_streaming_cached(text: &str) -> Arc<[Block]> {
    let key = hash_str(text);
    STREAMING_MARKDOWN_CACHE.with(|cache| {
        let mut slot = cache.borrow_mut();
        if let Some(entry) = slot.as_ref() {
            if entry.key == key && entry.text == text {
                return Arc::clone(&entry.blocks);
            }
        }
        let blocks: Arc<[Block]> = parse(text).into();
        *slot = Some(StreamingMarkdownEntry {
            key,
            text: text.to_owned(),
            blocks: Arc::clone(&blocks),
        });
        blocks
    })
}

pub fn render(ui: &mut egui::Ui, text: &str, t: &Tokens) {
    render_with_trailing_space(ui, text, t, 3.0);
}

/// Render live streaming text using a dedicated 1-slot cache so rapidly growing
/// prefixes do not pollute or flush the historical `MARKDOWN_CACHE`.
pub fn render_streaming(ui: &mut egui::Ui, text: &str, t: &Tokens) {
    if text.trim().is_empty() {
        return;
    }
    if text.len() > MAX_MARKDOWN_LEN {
        ui.add(egui::Label::new(egui::RichText::new(text).color(t.text)).wrap());
        return;
    }
    let blocks = parse_streaming_cached(text);
    render_blocks(ui, &blocks, t, 3.0);
}

/// `trailing_space` 为末尾留白；工具卡紧跟在正文后时可传 0 让两者贴在一起。
pub fn render_with_trailing_space(ui: &mut egui::Ui, text: &str, t: &Tokens, trailing_space: f32) {
    if text.trim().is_empty() {
        return;
    }
    if text.len() > MAX_MARKDOWN_LEN {
        ui.add(egui::Label::new(egui::RichText::new(text).color(t.text)).wrap());
        return;
    }
    let blocks = parse_cached(text);
    render_blocks(ui, &blocks, t, trailing_space);
}

fn render_blocks(ui: &mut egui::Ui, blocks: &[Block], t: &Tokens, trailing_space: f32) {
    let render_id = ui.next_auto_id();
    ui.push_id(render_id, |ui| {
        let blocks_len = blocks.len();
        for (index, block) in blocks.iter().enumerate() {
            ui.push_id(("markdown_block", index), |ui| match block {
                Block::Paragraph(spans) => {
                    render_spans(ui, spans, None, egui::Align::LEFT, t);
                }
                Block::Heading(level, spans) => {
                    let size = TextStyle::Body.resolve(ui.style()).size
                        + if *level == 1 { 1.0 } else { 0.0 };
                    render_spans(ui, spans, Some(size), egui::Align::LEFT, t);
                }
                Block::Code { lang, text } => render_code_block(ui, lang, text, t),
                Block::Table(table) => render_table(ui, table, t),
                Block::Rule => {
                    ui.separator();
                }
            });
            let is_last = index + 1 == blocks_len;
            ui.add_space(if is_last { trailing_space } else { 3.0 });
        }
    });
}

fn highlight_lang(lang: &str) -> HighlightLang {
    match lang {
        "纯文本" | "text" | "plaintext" | "txt" => HighlightLang::Plain,
        "Bash" => HighlightLang::Bash,
        "PowerShell" => HighlightLang::PowerShell,
        "JSON" => HighlightLang::Json,
        _ => HighlightLang::Generic,
    }
}

fn highlight_tokens_cached(
    code: &str,
    lang: HighlightLang,
) -> Arc<[(usize, usize, HighlightToken)]> {
    static TOKENS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#""(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|//[^\n]*|\#[^\n]*|\b(?:if|else|for|while|return|fn|def|class|let|mut|const|import|from|use|pub|async|await|function|var|true|false|null|None|True|False|match|struct|impl|new|in|do|done|then|fi|echo|exit)\b|\b[0-9]+(?:\.[0-9]+)?\b"#).expect("valid code token pattern")
    });
    static SHELL: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#""(?:\\.|[^"\\])*"|'[^']*'|\#[^\n]*|\$[\w:]+|(?:^|[ \t])--?[\w-]+|\b(?:cd|ls|grep|git|echo|export|if|then|fi|for|do|done|exit|while|sudo)\b|\b\d+\b"#).expect("valid shell token pattern")
    });
    static PS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
            r#""[^"]*"|'[^']*'|\#[^\n]*|\$[\w:]+|\b[A-Za-z]+-[A-Za-z]+\b|-[A-Za-z]+|\b\d+\b"#,
        )
        .expect("valid powershell token pattern")
    });
    static JSON: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#""(?:\\.|[^"\\])*"|-?\b\d+(?:\.\d+)?\b|\b(?:true|false|null)\b"#)
            .expect("valid json token pattern")
    });

    if lang == HighlightLang::Plain || code.is_empty() {
        return Arc::from([]);
    }
    let key = (lang, hash_str(code));
    HIGHLIGHT_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        cache.tick = cache.tick.wrapping_add(1);
        let now = cache.tick;
        if let Some(entry) = cache.entries.get_mut(&key) {
            if entry.line == code {
                entry.last_used = now;
                return Arc::clone(&entry.tokens);
            }
        }
        let pattern = match lang {
            HighlightLang::Bash => &*SHELL,
            HighlightLang::PowerShell => &*PS,
            HighlightLang::Json => &*JSON,
            HighlightLang::Generic | HighlightLang::Plain => &*TOKENS,
        };
        let tokens: Arc<[(usize, usize, HighlightToken)]> = pattern
            .find_iter(code)
            .map(|token| {
                let kind = match token.as_str().as_bytes()[0] {
                    b'#' | b'/' => HighlightToken::Comment,
                    b'"' | b'\'' => HighlightToken::String,
                    b'0'..=b'9' => HighlightToken::Number,
                    _ => HighlightToken::Keyword,
                };
                (token.start(), token.end(), kind)
            })
            .collect();
        evict_oldest_quarter(&mut cache.entries, MAX_HIGHLIGHT_CACHE_ENTRIES, |entry| {
            entry.last_used
        });
        cache.entries.insert(
            key,
            CachedHighlight {
                line: code.to_owned(),
                tokens: Arc::clone(&tokens),
                last_used: now,
            },
        );
        tokens
    })
}

pub(crate) fn highlight_code(
    code: &str,
    lang: &str,
    t: &Tokens,
    base: Color32,
    size: f32,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let mut append = |s: &str, color| {
        if !s.is_empty() {
            job.append(
                s,
                0.0,
                egui::TextFormat {
                    font_id: FontId::monospace(size),
                    color,
                    ..Default::default()
                },
            );
        }
    };
    let mut end = 0;
    let tokens = highlight_tokens_cached(code, highlight_lang(lang));
    for &(start, token_end, kind) in tokens.iter() {
        append(&code[end..start], base);
        let color = match kind {
            HighlightToken::Comment => t.text_dim,
            HighlightToken::String => t.success,
            HighlightToken::Number => t.danger,
            HighlightToken::Keyword => t.accent,
        };
        append(&code[start..token_end], color);
        end = token_end;
    }
    if end < code.len() || code.is_empty() {
        job.append(
            &code[end..],
            0.0,
            egui::TextFormat {
                font_id: FontId::monospace(size),
                color: base,
                ..Default::default()
            },
        );
    }
    job
}

fn render_code_block(ui: &mut egui::Ui, lang: &str, code: &str, t: &Tokens) {
    code_panel(ui, lang, code, code, t);
}

pub(crate) fn code_panel(ui: &mut egui::Ui, lang: &str, preview: &str, full: &str, t: &Tokens) {
    code_panel_inner(ui, lang, preview, full, t, false);
}

/// Virtualized code panel for large full-output viewer dialogs: uses `show_rows`
/// so multi-thousand-line payloads only highlight and lay out visible lines.
pub(crate) fn code_panel_virtualized(
    ui: &mut egui::Ui,
    lang: &str,
    preview: &str,
    full: &str,
    t: &Tokens,
) {
    code_panel_inner(ui, lang, preview, full, t, true);
}

#[allow(clippy::too_many_lines)]
fn code_panel_inner(
    ui: &mut egui::Ui,
    lang: &str,
    preview: &str,
    full: &str,
    t: &Tokens,
    virtualized: bool,
) {
    let id = ui.next_auto_id().with("syntax");
    let default = match lang {
        "bash" | "sh" | "shell" | "zsh" => "Bash",
        "powershell" | "ps1" | "pwsh" => "PowerShell",
        "json" => "JSON",
        "text" | "plaintext" | "txt" => "纯文本",
        "" => "通用代码",
        other => other,
    };
    let saved_mode = ui.data(|d| d.get_temp::<String>(id));
    let mut mode = saved_mode.clone().unwrap_or_else(|| default.into());
    let terminal = matches!(mode.as_str(), "Bash" | "PowerShell");
    let mut palette = *t;
    if terminal {
        palette.code_bg = Color32::from_rgb(12, 16, 21);
        palette.text = Color32::from_rgb(223, 228, 234);
        palette.text_dim = Color32::from_rgb(147, 158, 174);
        palette.success = Color32::from_rgb(165, 219, 153);
        palette.accent = Color32::from_rgb(131, 198, 255);
        palette.danger = Color32::from_rgb(244, 192, 126);
    }
    egui::Frame::new()
        .fill(palette.code_bg)
        .corner_radius(7)
        .inner_margin(8)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                egui::menu::MenuButton::from_button(
                    egui::Button::new(
                        egui::RichText::new(&mode)
                            .size(crate::theme::TEXT_SMALL)
                            .color(palette.text_dim),
                    )
                    .frame(false),
                )
                .ui(ui, |ui| {
                    let options = ["通用代码", "Bash", "PowerShell", "JSON", "纯文本"];
                    for name in std::iter::once(default)
                        .filter(|s| !options.contains(s))
                        .chain(options)
                    {
                        if ui.selectable_label(mode == name, name).clicked() {
                            mode = name.into();
                            ui.close();
                        }
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if crate::ui::icon_button_sized(
                        ui,
                        crate::ui::icons::Icon::Copy,
                        22.0,
                        &palette,
                    )
                    .on_hover_text("复制原文")
                    .clicked()
                    {
                        ui.ctx().copy_text(full.to_owned());
                    }
                });
            });
            if saved_mode.as_deref() != Some(mode.as_str()) {
                ui.data_mut(|d| d.insert_temp(id, mode.clone()));
            }
            let size = TextStyle::Monospace.resolve(ui.style()).size;
            let line_count = preview.bytes().filter(|&b| b == b'\n').count() + 1;
            let digits = (line_count.checked_ilog10().unwrap_or(0) as usize) + 1;
            if virtualized {
                let lines: Vec<&str> = preview.split('\n').collect();
                let row_height = ui.text_style_height(&TextStyle::Monospace).max(size + 3.0);
                egui::ScrollArea::both()
                    .id_salt("full_output_rows")
                    .auto_shrink([false, false])
                    .show_rows(ui, row_height, lines.len(), |ui, row_range| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for index in row_range {
                            let line = lines[index];
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(format!("{:>digits$}", index + 1))
                                            .monospace()
                                            .size(size)
                                            .color(palette.text_dim),
                                    )
                                    .selectable(false),
                                );
                                let job = highlight_code(line, &mode, &palette, palette.text, size);
                                ui.add(egui::Label::new(job).extend().selectable(true));
                            });
                        }
                    });
            } else {
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for (index, line) in preview.split('\n').enumerate() {
                        ui.horizontal_top(|ui| {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(format!("{:>digits$}", index + 1))
                                        .monospace()
                                        .size(size)
                                        .color(palette.text_dim),
                                )
                                .selectable(false),
                            );
                            let mut job = highlight_code(line, &mode, &palette, palette.text, size);
                            job.wrap.max_width = ui.available_width().max(1.0);
                            ui.add(egui::Label::new(job).wrap().selectable(true));
                        });
                    }
                });
            }
        });
}

fn render_spans(
    ui: &mut egui::Ui,
    spans: &[Span],
    size: Option<f32>,
    align: egui::Align,
    t: &Tokens,
) -> egui::Response {
    let mut job = build_job(ui, spans, size, t);
    job.halign = align;
    let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
    let has_links = spans.iter().any(|span| span.link.is_some());
    let label = egui::Label::new(galley.clone()).wrap().halign(align);
    let response = if has_links {
        ui.add(label.sense(egui::Sense::click()).selectable(true))
    } else {
        ui.add(label)
    };
    if let Some(pointer) = response.hover_pos().filter(|_| has_links) {
        let local = pointer - response.rect.min;
        let cursor = galley.cursor_from_pos(local);
        let caret = galley.pos_from_cursor(cursor);
        let index = if caret.left() > local.x {
            cursor.index.saturating_sub(1)
        } else {
            cursor.index
        };
        if let Some(url) = link_at(spans, index.into()) {
            if response.clicked() && openable_url(url) {
                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            }
            response
                .clone()
                .on_hover_cursor(if openable_url(url) {
                    egui::CursorIcon::PointingHand
                } else {
                    egui::CursorIcon::Default
                })
                .on_hover_text(url);
        }
    }
    response
}

fn link_at(spans: &[Span], index: usize) -> Option<&str> {
    let mut offset = 0;
    for span in spans {
        let end = offset + span.text.chars().count();
        if index < end {
            return span.link.as_deref();
        }
        offset = end;
    }
    None
}

fn openable_url(url: &str) -> bool {
    ["https://", "http://", "mailto:"].iter().any(|scheme| {
        url.get(..scheme.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(scheme))
    })
}

fn render_table(ui: &mut egui::Ui, table: &Table, t: &Tokens) {
    let columns = table.alignments.len();
    if columns == 0 {
        return;
    }
    #[allow(clippy::cast_precision_loss)]
    let column_width = ((ui.available_width() - 20.0) / columns as f32 - 12.0).clamp(90.0, 240.0);
    let stripe = t.bg_elevated;
    egui::Frame::new()
        .stroke(Stroke::new(1.0, t.border))
        .corner_radius(egui::CornerRadius::same(7))
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            egui::ScrollArea::horizontal()
                .id_salt("table_scroll")
                .show(ui, |ui| {
                    egui::Grid::new("table")
                        .num_columns(columns)
                        .with_row_color(move |row, _| (row % 2 == 0).then_some(stripe))
                        .spacing(egui::vec2(12.0, 8.0))
                        .show(ui, |ui| {
                            for row in std::iter::once(&table.header).chain(&table.rows) {
                                for (column, alignment) in table.alignments.iter().enumerate() {
                                    ui.vertical(|ui| {
                                        ui.set_width(column_width);
                                        let spans = row.get(column).map_or(&[][..], Vec::as_slice);
                                        let align = match alignment {
                                            Alignment::Center => egui::Align::Center,
                                            Alignment::Right => egui::Align::RIGHT,
                                            Alignment::None | Alignment::Left => egui::Align::LEFT,
                                        };
                                        egui::Frame::new()
                                            .inner_margin(egui::Margin::symmetric(6, 3))
                                            .show(ui, |ui| {
                                                render_spans(ui, spans, None, align, t);
                                            });
                                    });
                                }
                                ui.end_row();
                            }
                        });
                });
        });
}

fn build_job(
    ui: &egui::Ui,
    spans: &[Span],
    heading_size: Option<f32>,
    t: &Tokens,
) -> egui::text::LayoutJob {
    let body_size = heading_size.unwrap_or_else(|| TextStyle::Body.resolve(ui.style()).size);
    let mono_size = TextStyle::Monospace.resolve(ui.style()).size;
    let needs_bold_font = spans
        .iter()
        .any(|span| (heading_size.is_some() || span.strong) && !span.code);
    let bold_family = needs_bold_font.then(|| {
        static HEADING_BOLD: std::sync::LazyLock<egui::FontFamily> =
            std::sync::LazyLock::new(|| egui::FontFamily::Name("heading-bold".into()));
        let id = egui::Id::new("markdown_has_heading_bold");
        let has_bold = if let Some(cached) = ui.data(|data| data.get_temp::<bool>(id)) {
            cached
        } else {
            let present = ui.fonts(|fonts| fonts.families().contains(&HEADING_BOLD));
            ui.data_mut(|data| data.insert_temp(id, present));
            present
        };
        has_bold.then(|| HEADING_BOLD.clone())
    });
    let bold_family = bold_family.flatten();

    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = ui.available_width();
    for span in spans {
        let base_size = if span.code { mono_size } else { body_size };
        let size = if span.strong && heading_size.is_none() {
            base_size + 0.5
        } else {
            base_size
        };
        let family = if span.code {
            egui::FontFamily::Monospace
        } else if (heading_size.is_some() || span.strong) && bold_family.is_some() {
            bold_family.clone().expect("checked is_some")
        } else {
            egui::FontFamily::Proportional
        };
        let is_openable_link = span.link.as_deref().is_some_and(openable_url);
        let mut format = egui::TextFormat {
            font_id: FontId::new(size, family),
            color: if span.weak { t.text_dim } else { t.text },
            background: if span.code {
                t.code_bg
            } else {
                Color32::TRANSPARENT
            },
            italics: span.emphasis,
            strikethrough: if span.strike {
                Stroke::new(1.0_f32, t.text_dim)
            } else {
                Stroke::NONE
            },
            underline: if is_openable_link {
                Stroke::new(1.0_f32, t.accent)
            } else {
                Stroke::NONE
            },
            ..Default::default()
        };
        if is_openable_link && !span.code {
            format.color = t.accent;
        }
        job.append(&span.text, 0.0, format);
    }
    job
}

#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Default)]
struct Span {
    text: String,
    code: bool,
    strong: bool,
    emphasis: bool,
    strike: bool,
    link: Option<String>,
    weak: bool,
}

impl Span {
    fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone)]
enum Block {
    Paragraph(Vec<Span>),
    Heading(u8, Vec<Span>),
    Code { lang: String, text: String },
    Rule,
    Table(Table),
}

#[derive(Debug, Clone, Default)]
struct Table {
    alignments: Vec<Alignment>,
    header: Vec<Vec<Span>>,
    rows: Vec<Vec<Vec<Span>>>,
}

#[derive(Default)]
struct InlineState {
    strong: u32,
    emphasis: u32,
    strike: u32,
    links: Vec<String>,
    code: bool,
}

impl InlineState {
    fn push(&mut self, spans: &mut Vec<Span>, text: &str) {
        if text.is_empty() {
            return;
        }
        let owns_code = self.code;
        if let Some(last) = spans.last_mut() {
            if last.code == owns_code
                && last.strong == (self.strong > 0)
                && last.emphasis == (self.emphasis > 0)
                && last.strike == (self.strike > 0)
                && last.link.as_ref() == self.links.last()
            {
                last.text.push_str(text);
                self.code = false;
                return;
            }
        }
        spans.push(Span {
            text: text.to_string(),
            code: owns_code,
            strong: self.strong > 0,
            emphasis: self.emphasis > 0,
            strike: self.strike > 0,
            link: self.links.last().cloned(),
            weak: false,
        });
        self.code = false;
    }
}

#[derive(Default)]
struct Builder {
    blocks: Vec<Block>,
    spans: Vec<Span>,
    mode: Mode,
    in_code_block: bool,
    code_text: String,
    code_lang: String,
    quote_depth: usize,
    lists: Vec<Option<u64>>,
    counters: Vec<u64>,
    item_prefix: Option<String>,
    table: Option<Table>,
    table_row: Vec<Vec<Span>>,
    inline: InlineState,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Mode {
    #[default]
    None,
    Paragraph,
    Heading(u8),
}

impl Builder {
    fn flush(&mut self) {
        let spans = std::mem::take(&mut self.spans);
        if spans.is_empty() {
            self.mode = Mode::None;
            return;
        }
        let mut spans = spans;
        if self.quote_depth > 0 {
            spans.insert(0, Span::plain("▏ ".repeat(self.quote_depth)));
        }
        if let Some(prefix) = self.item_prefix.clone() {
            spans.insert(0, Span::plain(prefix));
        }
        match self.mode {
            Mode::Heading(level) => self.blocks.push(Block::Heading(level, spans)),
            _ => self.blocks.push(Block::Paragraph(spans)),
        }
        self.mode = Mode::None;
    }

    fn handle(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) => {
                if self.in_code_block {
                    self.code_text.push_str(&text);
                } else {
                    self.inline.push(&mut self.spans, &text);
                }
            }
            Event::Code(text) => {
                self.inline.code = true;
                self.inline.push(&mut self.spans, &text);
            }
            Event::Html(text) | Event::InlineHtml(text) => {
                if !self.in_code_block {
                    self.inline.push(&mut self.spans, &text);
                }
            }
            Event::SoftBreak | Event::HardBreak => {
                if !self.in_code_block {
                    self.inline.push(&mut self.spans, "\n");
                }
            }
            Event::Rule => {
                self.flush();
                self.blocks.push(Block::Rule);
            }
            Event::TaskListMarker(checked) => {
                self.inline
                    .push(&mut self.spans, if checked { "☑ " } else { "☐ " });
            }
            _ => {}
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Paragraph => {
                self.flush();
                self.mode = Mode::Paragraph;
            }
            Tag::Heading { level, .. } => {
                self.flush();
                self.mode = Mode::Heading(match level {
                    pulldown_cmark::HeadingLevel::H1 => 1,
                    pulldown_cmark::HeadingLevel::H2 => 2,
                    pulldown_cmark::HeadingLevel::H3 => 3,
                    pulldown_cmark::HeadingLevel::H4 => 4,
                    pulldown_cmark::HeadingLevel::H5 => 5,
                    pulldown_cmark::HeadingLevel::H6 => 6,
                });
            }
            Tag::CodeBlock(kind) => {
                self.flush();
                self.in_code_block = true;
                self.code_text.clear();
                self.code_lang = match kind {
                    CodeBlockKind::Fenced(lang) => lang.trim().to_string(),
                    CodeBlockKind::Indented => String::new(),
                };
            }
            Tag::BlockQuote(_) => {
                self.flush();
                self.quote_depth += 1;
            }
            Tag::List(start) => {
                self.flush();
                self.lists.push(start);
                self.counters.push(start.unwrap_or(1));
            }
            Tag::Item => {
                self.flush();
                let ordered = self.lists.last().copied().flatten();
                let indent = "    ".repeat(self.lists.len().saturating_sub(1));
                if let (Some(_), Some(counter)) = (ordered, self.counters.last_mut()) {
                    let number = *counter;
                    *counter += 1;
                    self.item_prefix = Some(format!("{indent}{number}. "));
                } else {
                    self.item_prefix = Some(format!("{indent}• "));
                }
            }
            Tag::Emphasis => self.inline.emphasis += 1,
            Tag::Strong => self.inline.strong += 1,
            Tag::Strikethrough => self.inline.strike += 1,
            Tag::Link { dest_url, .. } => self.inline.links.push(dest_url.into_string()),
            Tag::Table(alignments) => {
                self.flush();
                self.table = Some(Table {
                    alignments,
                    ..Table::default()
                });
            }
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::CodeBlock => {
                self.in_code_block = false;
                self.blocks.push(Block::Code {
                    lang: std::mem::take(&mut self.code_lang),
                    text: self.code_text.trim_end().to_string(),
                });
            }
            TagEnd::BlockQuote(_) => {
                self.flush();
                self.quote_depth = self.quote_depth.saturating_sub(1);
            }
            TagEnd::List(_) => {
                self.flush();
                self.item_prefix = None;
                self.lists.pop();
                self.counters.pop();
            }
            TagEnd::Item => {
                self.flush();
                self.item_prefix = None;
            }
            TagEnd::Emphasis => self.inline.emphasis = self.inline.emphasis.saturating_sub(1),
            TagEnd::Strong => self.inline.strong = self.inline.strong.saturating_sub(1),
            TagEnd::Strikethrough => self.inline.strike = self.inline.strike.saturating_sub(1),
            TagEnd::Link => {
                self.inline.links.pop();
            }
            TagEnd::TableCell => self.table_row.push(std::mem::take(&mut self.spans)),
            TagEnd::TableHead => {
                if let Some(table) = &mut self.table {
                    let mut header = std::mem::take(&mut self.table_row);
                    for cell in &mut header {
                        for span in cell {
                            span.strong = true;
                        }
                    }
                    table.header = header;
                }
            }
            TagEnd::TableRow => {
                if let Some(table) = &mut self.table {
                    table.rows.push(std::mem::take(&mut self.table_row));
                }
            }
            TagEnd::Table => {
                if let Some(table) = self.table.take() {
                    self.blocks.push(Block::Table(table));
                }
            }
            TagEnd::Paragraph | TagEnd::Heading(_) => self.flush(),
            _ => {}
        }
    }
}

fn parse(text: &str) -> Vec<Block> {
    let mut options = Options::empty();
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_TASKLISTS);
    let mut builder = Builder::default();
    for event in Parser::new_ext(text, options) {
        builder.handle(event);
    }
    builder.flush();
    builder.blocks
}

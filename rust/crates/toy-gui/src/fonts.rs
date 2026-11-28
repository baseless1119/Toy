use std::sync::Arc;

use eframe::egui::{self, FontData, FontDefinitions, FontFamily};

#[cfg(windows)]
const CANDIDATES: &[&str] = &[
    "C:\\Windows\\Fonts\\msyh.ttc",
    "C:\\Windows\\Fonts\\msyh.ttf",
    "C:\\Windows\\Fonts\\simhei.ttf",
    "C:\\Windows\\Fonts\\Deng.ttf",
];

#[cfg(not(windows))]
const CANDIDATES: &[&str] = &[
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
    "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
];

/// 补充 emoji 字形：egui 内置的 `NotoEmoji` 缺不少新版 emoji（如 🥳）。
/// Windows 的 Segoe UI Emoji 带有等宽轮廓字形，可被 egui 以文字颜色渲染。
#[cfg(windows)]
const EMOJI_CANDIDATES: &[&str] = &["C:\\Windows\\Fonts\\seguiemj.ttf"];

#[cfg(not(windows))]
const EMOJI_CANDIDATES: &[&str] = &[];

/// Load a CJK-capable font so Chinese text renders on both Windows and Linux.
/// Reads primary CJK, bold heading, and emoji font files in parallel to cut cold-start I/O.
pub fn install(ctx: &egui::Context) -> Option<String> {
    const BOLD_CANDIDATES: &[&str] = &[
        r"C:\Windows\Fonts\msyhbd.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
    ];
    let (primary, bold_bytes, emoji_bytes) = std::thread::scope(|scope| {
        let bold_handle = scope.spawn(|| first_readable_bytes(BOLD_CANDIDATES));
        let emoji_handle = scope.spawn(|| first_readable_bytes(EMOJI_CANDIDATES));
        let primary = first_readable_with_path(CANDIDATES);
        (
            primary,
            bold_handle.join().ok().flatten(),
            emoji_handle.join().ok().flatten(),
        )
    });
    let (path, bytes) = primary?;
    let mut fonts = FontDefinitions::default();
    fonts
        .font_data
        .insert("cjk".to_owned(), Arc::new(FontData::from_owned(bytes)));
    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, "cjk".to_owned());
    fonts
        .families
        .entry(FontFamily::Monospace)
        .or_default()
        .push("cjk".to_owned());
    if let Some(bytes) = emoji_bytes {
        fonts
            .font_data
            .insert("emoji".to_owned(), Arc::new(FontData::from_owned(bytes)));
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            fonts
                .families
                .entry(family)
                .or_default()
                .push("emoji".to_owned());
        }
    }
    if let Some(bytes) = bold_bytes {
        fonts
            .font_data
            .insert("heading-bold".into(), Arc::new(FontData::from_owned(bytes)));
        let mut names = fonts.families[&FontFamily::Proportional].clone();
        names.insert(0, "heading-bold".into());
        fonts
            .families
            .insert(FontFamily::Name("heading-bold".into()), names);
    }
    ctx.set_fonts(fonts);
    Some(path.to_string())
}

fn first_readable_with_path(candidates: &[&'static str]) -> Option<(&'static str, Vec<u8>)> {
    for &path in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            return Some((path, bytes));
        }
    }
    None
}

fn first_readable_bytes(candidates: &[&str]) -> Option<Vec<u8>> {
    for &path in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            return Some(bytes);
        }
    }
    None
}

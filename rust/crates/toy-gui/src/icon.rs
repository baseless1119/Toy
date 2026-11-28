use std::path::PathBuf;

use eframe::egui;

#[cfg(test)]
#[path = "../build_icon.rs"]
#[allow(dead_code)] // 这里只复用 build_icon 的测试，exe 图标生成路径由 build.rs 调用。
mod build_icon;

/// 窗口图标：优先读取 assets/toy-icon.png，缺失时使用内置的蓝色兜底图标。
#[allow(clippy::unnecessary_wraps)]
pub fn load_window_icon() -> Option<egui::IconData> {
    let (rgba, width, height) = if let Some((rgba, width, height)) = load_png("toy-icon.png") {
        (rgba, width, height)
    } else {
        fallback_rgba(64)
    };
    Some(egui::IconData {
        rgba,
        width,
        height,
    })
}

/// 托盘图标：优先读取 assets/toy-tray.png，其次从窗口图标缩放，最后使用兜底图标。
#[allow(dead_code)]
pub fn load_tray_rgba() -> (Vec<u8>, u32, u32) {
    if let Some((rgba, width, height)) = load_png("toy-tray.png") {
        return resize_rgba(rgba, width, height, 32);
    }
    if let Some((rgba, width, height)) = load_png("toy-icon.png") {
        return resize_rgba(rgba, width, height, 32);
    }
    fallback_rgba(32)
}

fn asset_candidates(name: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            paths.push(dir.join("assets").join(name));
            paths.push(dir.join(name));
        }
    }
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    paths.push(manifest.join("assets").join(name));
    paths.push(manifest.join("../../../assets").join(name));
    paths
}

fn load_png(name: &str) -> Option<(Vec<u8>, u32, u32)> {
    let bytes = asset_candidates(name)
        .into_iter()
        .find_map(|path| std::fs::read(path).ok())?;
    decode_png(&bytes)
}

#[allow(clippy::chunks_exact_to_as_chunks)]
fn decode_png(bytes: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    // 用户提供的图标可能是索引色（调色板）PNG，先统一展开成 8 位 RGB/RGBA。
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut buffer = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buffer).ok()?;
    let data = &buffer[..info.buffer_size()];
    let (color_type, bit_depth) = reader.output_color_type();
    if bit_depth != png::BitDepth::Eight {
        return None;
    }
    let rgba = match color_type {
        png::ColorType::Rgba => data.to_vec(),
        png::ColorType::Rgb => {
            let mut out = Vec::with_capacity(data.len() / 3 * 4);
            for pixel in data.chunks_exact(3) {
                out.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
            }
            out
        }
        png::ColorType::Grayscale => {
            let mut out = Vec::with_capacity(data.len() * 4);
            for gray in data {
                out.extend_from_slice(&[*gray, *gray, *gray, 255]);
            }
            out
        }
        png::ColorType::GrayscaleAlpha => {
            let mut out = Vec::with_capacity(data.len() / 2 * 4);
            for pixel in data.chunks_exact(2) {
                out.extend_from_slice(&[pixel[0], pixel[0], pixel[0], pixel[1]]);
            }
            out
        }
        // EXPAND 后不会再有索引色输出。
        png::ColorType::Indexed => return None,
    };
    Some((rgba, info.width, info.height))
}

#[allow(
    dead_code,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)]
fn resize_rgba(rgba: Vec<u8>, width: u32, height: u32, target: u32) -> (Vec<u8>, u32, u32) {
    if width <= target && height <= target {
        return (rgba, width, height);
    }
    let scale = width.max(height) as f32 / target as f32;
    let mut out = vec![0u8; (target * target * 4) as usize];
    for y in 0..target {
        for x in 0..target {
            let src_x = (x as f32 * scale).min((width - 1) as f32) as u32;
            let src_y = (y as f32 * scale).min((height - 1) as f32) as u32;
            let source = ((src_y * width + src_x) * 4) as usize;
            let target_index = ((y * target + x) * 4) as usize;
            out[target_index..target_index + 4].copy_from_slice(&rgba[source..source + 4]);
        }
    }
    (out, target, target)
}

pub fn ui_icon_texture(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let key = egui::Id::new("toy-window-icon");
    if let Some(handle) = ctx.data(|data| data.get_temp::<egui::TextureHandle>(key)) {
        return Some(handle);
    }
    let icon = load_window_icon()?;
    let image = egui::ColorImage::from_rgba_unmultiplied(
        [icon.width as usize, icon.height as usize],
        &icon.rgba,
    );
    let handle = ctx.load_texture("toy-window-icon", image, egui::TextureOptions::LINEAR);
    ctx.data_mut(|data| data.insert_temp(key, handle.clone()));
    Some(handle)
}

/// 蓝色圆角方块 + 白色 T，作为没有提供素材时的占位图标。
#[allow(clippy::cast_precision_loss)]
fn fallback_rgba(size: u32) -> (Vec<u8>, u32, u32) {
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    let center = (size as f32 - 1.0) / 2.0;
    let radius = size as f32 * 0.46;
    let bar_top = size as f32 * 0.28;
    let bar_height = size as f32 * 0.1;
    let bar_left = size as f32 * 0.28;
    let bar_right = size as f32 * 0.72;
    let stem_left = size as f32 * 0.45;
    let stem_right = size as f32 * 0.55;
    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 - center;
            let dy = y as f32 - center;
            if dx * dx + dy * dy > radius * radius {
                continue;
            }
            let index = ((y * size + x) * 4) as usize;
            let fx = x as f32;
            let fy = y as f32;
            let in_bar =
                fy >= bar_top && fy <= bar_top + bar_height && fx >= bar_left && fx <= bar_right;
            let in_stem =
                fx >= stem_left && fx <= stem_right && fy >= bar_top && fy <= size as f32 * 0.74;
            let color = if in_bar || in_stem {
                [255, 255, 255, 255]
            } else {
                [78, 140, 255, 255]
            };
            rgba[index..index + 4].copy_from_slice(&color);
        }
    }
    (rgba, size, size)
}

#[cfg(test)]
mod tests {
    #[test]
    fn decodes_provided_icon_assets() {
        // toy-icon.png 是索引色（调色板）PNG，必须能正常解码，否则窗口图标会退回字母 T。
        let icon = super::load_png("toy-icon.png").expect("toy-icon.png 应该能解码");
        assert_eq!((icon.1, icon.2), (512, 512));
    }
}

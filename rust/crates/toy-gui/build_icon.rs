#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::chunks_exact_to_as_chunks
)]

const ICO_SIZES: [u32; 7] = [16, 24, 32, 48, 64, 128, 256];

/// 把 `assets/toy-icon.png` 转成多尺寸 Windows ICO（exe 资源用）。
/// 每个尺寸都是 32 位 BGRA、自下而上的 BMP，并附带 AND 掩码。
pub fn ico_from_png(png_bytes: &[u8]) -> Option<Vec<u8>> {
    let (rgba, width, height) = decode_png(png_bytes)?;
    let mut images = Vec::with_capacity(ICO_SIZES.len());
    for size in ICO_SIZES {
        images.push((size, dib_image(&resize(&rgba, width, height, size), size)?));
    }

    let count = u16::try_from(images.len()).ok()?;
    let mut ico = Vec::new();
    ico.extend_from_slice(&0_u16.to_le_bytes());
    ico.extend_from_slice(&1_u16.to_le_bytes());
    ico.extend_from_slice(&count.to_le_bytes());

    let mut offset = 6 + 16 * images.len();
    for (size, data) in &images {
        // ICO 用 0 表示 256。
        let dimension = u8::try_from(*size).unwrap_or(0);
        ico.extend_from_slice(&[dimension, dimension, 0, 0]);
        ico.extend_from_slice(&1_u16.to_le_bytes());
        ico.extend_from_slice(&32_u16.to_le_bytes());
        ico.extend_from_slice(&u32::try_from(data.len()).ok()?.to_le_bytes());
        ico.extend_from_slice(&u32::try_from(offset).ok()?.to_le_bytes());
        offset += data.len();
    }
    for (_, data) in &images {
        ico.extend_from_slice(data);
    }
    Some(ico)
}

fn decode_png(bytes: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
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
        png::ColorType::Rgb => data
            .chunks_exact(3)
            .flat_map(|pixel| [pixel[0], pixel[1], pixel[2], 255])
            .collect(),
        png::ColorType::Grayscale => data
            .iter()
            .flat_map(|gray| [*gray, *gray, *gray, 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => data
            .chunks_exact(2)
            .flat_map(|pixel| [pixel[0], pixel[0], pixel[0], pixel[1]])
            .collect(),
        png::ColorType::Indexed => return None,
    };
    if rgba.len() != usize::try_from(info.width).ok()? * usize::try_from(info.height).ok()? * 4 {
        return None;
    }
    Some((rgba, info.width, info.height))
}

/// 面积平均缩放，RGB 按 alpha 加权，避免缩小时透明边缘发黑。
fn resize(rgba: &[u8], width: u32, height: u32, size: u32) -> Vec<u8> {
    let mut out = vec![0_u8; (size * size * 4) as usize];
    for y in 0..size {
        let y0 = y * height / size;
        let y1 = ((y + 1) * height / size).max(y0 + 1).min(height);
        for x in 0..size {
            let x0 = x * width / size;
            let x1 = ((x + 1) * width / size).max(x0 + 1).min(width);
            let mut weighted = [0_u64; 3];
            let mut alpha_sum = 0_u64;
            let mut count = 0_u64;
            for sy in y0..y1 {
                for sx in x0..x1 {
                    let index = ((sy * width + sx) * 4) as usize;
                    let alpha = u64::from(rgba[index + 3]);
                    for channel in 0..3 {
                        weighted[channel] += u64::from(rgba[index + channel]) * alpha;
                    }
                    alpha_sum += alpha;
                    count += 1;
                }
            }
            let target = ((y * size + x) * 4) as usize;
            if alpha_sum > 0 && count > 0 {
                for channel in 0..3 {
                    out[target + channel] = (weighted[channel] / alpha_sum) as u8;
                }
                out[target + 3] = (alpha_sum / count) as u8;
            }
        }
    }
    out
}

fn dib_image(rgba: &[u8], size: u32) -> Option<Vec<u8>> {
    let pixel_bytes = usize::try_from(size * size * 4).ok()?;
    let mask_row_bytes = usize::try_from(size.div_ceil(32) * 4).ok()?;
    let mask_bytes = mask_row_bytes * usize::try_from(size).ok()?;
    let mut data = Vec::with_capacity(40 + pixel_bytes + mask_bytes);

    // BITMAPINFOHEADER：高度写两倍，包含 XOR 位图与 AND 掩码。
    data.extend_from_slice(&40_u32.to_le_bytes());
    data.extend_from_slice(&i32::try_from(size).ok()?.to_le_bytes());
    data.extend_from_slice(&i32::try_from(size * 2).ok()?.to_le_bytes());
    data.extend_from_slice(&1_u16.to_le_bytes());
    data.extend_from_slice(&32_u16.to_le_bytes());
    data.extend_from_slice(&0_u32.to_le_bytes());
    data.extend_from_slice(&u32::try_from(pixel_bytes).ok()?.to_le_bytes());
    data.extend_from_slice(&0_u32.to_le_bytes());
    data.extend_from_slice(&0_u32.to_le_bytes());
    data.extend_from_slice(&0_u32.to_le_bytes());
    data.extend_from_slice(&0_u32.to_le_bytes());

    // XOR 位图：BGRA，自下而上。
    for y in 0..size {
        let row = size - 1 - y;
        for x in 0..size {
            let index = ((row * size + x) * 4) as usize;
            data.extend_from_slice(&[
                rgba[index + 2],
                rgba[index + 1],
                rgba[index],
                rgba[index + 3],
            ]);
        }
    }

    // AND 掩码：alpha 为 0 的像素标记为透明，自下而上、每行按 4 字节对齐。
    let mut mask = vec![0_u8; mask_bytes];
    for y in 0..size {
        let row = size - 1 - y;
        for x in 0..size {
            if rgba[((row * size + x) * 4 + 3) as usize] == 0 {
                mask[y as usize * mask_row_bytes + (x / 8) as usize] |= 0x80 >> (x % 8);
            }
        }
    }
    data.extend_from_slice(&mask);
    Some(data)
}

/// Generate Toy's simple blue-and-white T icon without embedding external art.
/// ICO contains one 32-bit, bottom-up BMP and its transparency mask.
pub fn generate_ico() -> Vec<u8> {
    let mut bitmap = Vec::new();
    for value in [40_u32, 32, 64] {
        bitmap.extend_from_slice(&value.to_le_bytes());
    }
    bitmap.extend_from_slice(&1_u16.to_le_bytes());
    bitmap.extend_from_slice(&32_u16.to_le_bytes());
    for value in [0_u32, 32 * 32 * 4, 0, 0, 0, 0] {
        bitmap.extend_from_slice(&value.to_le_bytes());
    }
    let mut mask = vec![255_u8; 32 * 4];
    for row in 0_i32..32 {
        let y = 31 - row;
        for x in 0_i32..32 {
            let inside = (2 * x - 31).pow(2) + (2 * y - 31).pow(2) <= 30 * 30;
            let letter = ((9..=12).contains(&y) && (9..=23).contains(&x))
                || ((9..=23).contains(&y) && (14..=17).contains(&x));
            let pixel = if !inside {
                [0, 0, 0, 0]
            } else if letter {
                [255, 255, 255, 255]
            } else {
                [255, 140, 78, 255] // BGRA
            };
            bitmap.extend_from_slice(&pixel);
            if inside {
                let index = usize::try_from(row * 4 + x / 8).expect("bounded mask index");
                mask[index] &= !(0x80 >> (x % 8));
            }
        }
    }
    bitmap.extend_from_slice(&mask);
    let mut ico = vec![0, 0, 1, 0, 1, 0, 32, 32, 0, 0, 1, 0, 32, 0];
    ico.extend_from_slice(
        &u32::try_from(bitmap.len())
            .expect("bounded icon")
            .to_le_bytes(),
    );
    ico.extend_from_slice(&22_u32.to_le_bytes());
    ico.extend_from_slice(&bitmap);
    ico
}

#[cfg(test)]
mod tests {
    #[test]
    fn generated_icon_has_valid_dimensions_pixels_and_mask() {
        let icon = super::generate_ico();
        assert_eq!(icon, super::generate_ico());
        assert_eq!(icon.len(), 22 + 40 + 32 * 32 * 4 + 128);
        assert_eq!(&icon[..6], &[0, 0, 1, 0, 1, 0]);
        assert_eq!(&icon[6..8], &[32, 32]);
        assert_eq!(&icon[22..26], &40_u32.to_le_bytes());
        assert_eq!(&icon[26..30], &32_u32.to_le_bytes());
        assert_eq!(&icon[30..34], &64_u32.to_le_bytes());
        let pixels = &icon[62..62 + 4096];
        assert_eq!(&pixels[..4], &[0, 0, 0, 0]);
        let white = (21 * 32 + 16) * 4;
        assert_eq!(&pixels[white..white + 4], &[255, 255, 255, 255]);
        let blue = (15 * 32 + 6) * 4;
        assert_eq!(&pixels[blue..blue + 4], &[255, 140, 78, 255]);
        assert_eq!(icon[62 + 4096] & 0x80, 0x80, "transparent corner mask");
    }
}

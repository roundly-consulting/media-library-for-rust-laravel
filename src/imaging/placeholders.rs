//! `ThumbHash` and `BlurHash` placeholders: the PHP twin's encoders, ported operation for operation so
//! the same pixels give the same strings (pinned by `placeholders.json`).

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::many_single_char_names,
    clippy::similar_names
)] // numeric ports of the PHP encoders: every cast mirrors PHP's int/float juggling

use std::f64::consts::PI;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use crate::data::Placeholders;

/// An RGBA image: `width × height` pixels, 4 bytes each.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbaImage {
    /// Width in pixels.
    pub width: usize,
    /// Height in pixels.
    pub height: usize,
    /// `R, G, B, A` per pixel, row by row.
    pub pixels: Vec<u8>,
}

fn pixel(pixels: &[u8], index: usize) -> f64 {
    f64::from(pixels.get(index).copied().unwrap_or(0))
}

fn php_round(value: f64) -> i64 {
    (value + 0.5).floor() as i64
}

/// The `ThumbHash` of `image`, base64.
pub fn thumbhash(image: &RgbaImage) -> String {
    STANDARD.encode(thumbhash_bytes(image))
}

/// The `ThumbHash` bytes of `image`.
pub fn thumbhash_bytes(image: &RgbaImage) -> Vec<u8> {
    let (w, h, rgba) = (image.width, image.height, &image.pixels);
    let count = w * h;
    let (mut avg_r, mut avg_g, mut avg_b, mut avg_a) = (0.0, 0.0, 0.0, 0.0);
    for i in 0..count {
        let j = i * 4;
        let alpha = pixel(rgba, j + 3) / 255.0;
        avg_r += alpha / 255.0 * pixel(rgba, j);
        avg_g += alpha / 255.0 * pixel(rgba, j + 1);
        avg_b += alpha / 255.0 * pixel(rgba, j + 2);
        avg_a += alpha;
    }
    if avg_a > 0.0 {
        avg_r /= avg_a;
        avg_g /= avg_a;
        avg_b /= avg_a;
    }
    let has_alpha = avg_a < count as f64;
    let l_limit = if has_alpha { 5.0 } else { 7.0 };
    let longest = w.max(h) as f64;
    let lx = ((l_limit * w as f64 / longest).round() as i64).max(1);
    let ly = ((l_limit * h as f64 / longest).round() as i64).max(1);
    let mut l = Vec::with_capacity(count);
    let mut p = Vec::with_capacity(count);
    let mut q = Vec::with_capacity(count);
    let mut a = Vec::with_capacity(count);
    for i in 0..count {
        let j = i * 4;
        let alpha = pixel(rgba, j + 3) / 255.0;
        let r = avg_r * (1.0 - alpha) + alpha / 255.0 * pixel(rgba, j);
        let g = avg_g * (1.0 - alpha) + alpha / 255.0 * pixel(rgba, j + 1);
        let b = avg_b * (1.0 - alpha) + alpha / 255.0 * pixel(rgba, j + 2);
        l.push((r + g + b) / 3.0);
        p.push(f64::midpoint(r, g) - b);
        q.push(r - g);
        a.push(alpha);
    }
    let (l_dc, l_ac, l_scale) = encode_channel(&l, lx.max(3) as usize, ly.max(3) as usize, w, h);
    let (p_dc, p_ac, p_scale) = encode_channel(&p, 3, 3, w, h);
    let (q_dc, q_ac, q_scale) = encode_channel(&q, 3, 3, w, h);
    let (a_dc, a_ac, a_scale) = if has_alpha {
        encode_channel(&a, 5, 5, w, h)
    } else {
        (0.0, Vec::new(), 0.0)
    };
    let is_landscape = w > h;
    let header24 = php_round(63.0 * l_dc)
        | (php_round(31.5 + 31.5 * p_dc) << 6)
        | (php_round(31.5 + 31.5 * q_dc) << 12)
        | (php_round(31.0 * l_scale) << 18)
        | (i64::from(has_alpha) << 23);
    let header16 = (if is_landscape { ly } else { lx })
        | (php_round(63.0 * p_scale) << 3)
        | (php_round(63.0 * q_scale) << 9)
        | (i64::from(is_landscape) << 15);
    let mut hash: Vec<i64> = vec![
        header24 & 255,
        (header24 >> 8) & 255,
        header24 >> 16,
        header16 & 255,
        header16 >> 8,
    ];
    if has_alpha {
        hash.push(php_round(15.0 * a_dc) | (php_round(15.0 * a_scale) << 4));
    }
    let ac_start = if has_alpha { 6 } else { 5 };
    let mut ac_index = 0_usize;
    let channels: Vec<&Vec<f64>> = if has_alpha {
        vec![&l_ac, &p_ac, &q_ac, &a_ac]
    } else {
        vec![&l_ac, &p_ac, &q_ac]
    };
    for ac in channels {
        for f in ac {
            let byte_index = ac_start + (ac_index >> 1);
            if hash.len() <= byte_index {
                hash.resize(byte_index + 1, 0);
            }
            hash[byte_index] |= php_round(15.0 * f) << ((ac_index & 1) << 2);
            ac_index += 1;
        }
    }
    hash.into_iter().map(|byte| (byte & 255) as u8).collect()
}

fn encode_channel(channel: &[f64], nx: usize, ny: usize, w: usize, h: usize) -> (f64, Vec<f64>, f64) {
    let mut dc = 0.0;
    let mut ac = Vec::new();
    let mut scale: f64 = 0.0;
    let mut fx = vec![0.0; w];
    for cy in 0..ny {
        let mut cx = 0;
        while cx * ny < nx * (ny - cy) {
            let mut f = 0.0;
            for (x, slot) in fx.iter_mut().enumerate() {
                *slot = (PI / w as f64 * cx as f64 * (x as f64 + 0.5)).cos();
            }
            for y in 0..h {
                let fy = (PI / h as f64 * cy as f64 * (y as f64 + 0.5)).cos();
                for (x, factor) in fx.iter().enumerate() {
                    f += channel.get(x + y * w).copied().unwrap_or(0.0) * factor * fy;
                }
            }
            f /= (w * h) as f64;
            if cx > 0 || cy > 0 {
                ac.push(f);
                scale = scale.max(f.abs());
            } else {
                dc = f;
            }
            cx += 1;
        }
    }
    if scale > 0.0 {
        for value in &mut ac {
            *value = 0.5 + 0.5 / scale * *value;
        }
    }
    (dc, ac, scale)
}

/// Decodes a `ThumbHash` to an image of at most 32×32 pixels.
pub fn thumbhash_to_rgba(hash: &str) -> RgbaImage {
    let bytes = STANDARD.decode(hash).unwrap_or_default();
    let byte = |index: usize| i64::from(bytes.get(index).copied().unwrap_or(0));
    let header24 = byte(0) | (byte(1) << 8) | (byte(2) << 16);
    let header16 = byte(3) | (byte(4) << 8);
    let l_dc = (header24 & 63) as f64 / 63.0;
    let p_dc = ((header24 >> 6) & 63) as f64 / 31.5 - 1.0;
    let q_dc = ((header24 >> 12) & 63) as f64 / 31.5 - 1.0;
    let l_scale = ((header24 >> 18) & 31) as f64 / 31.0;
    let has_alpha = (header24 >> 23) & 1 == 1;
    let p_scale = ((header16 >> 3) & 63) as f64 / 63.0;
    let q_scale = ((header16 >> 9) & 63) as f64 / 63.0;
    let is_landscape = (header16 >> 15) & 1 == 1;
    let alpha_limit = if has_alpha { 5 } else { 7 };
    let lx = (if is_landscape { alpha_limit } else { header16 & 7 }).max(3) as usize;
    let ly = (if is_landscape { header16 & 7 } else { alpha_limit }).max(3) as usize;
    let (mut a_dc, mut a_scale) = (1.0, 0.0);
    if has_alpha {
        a_dc = (byte(5) & 15) as f64 / 15.0;
        a_scale = ((byte(5) >> 4) & 15) as f64 / 15.0;
    }
    let ac_start = if has_alpha { 6 } else { 5 };
    let mut ac_index = 0_usize;
    let mut decode_channel = |nx: usize, ny: usize, scale: f64| -> Vec<f64> {
        let mut ac = Vec::new();
        for cy in 0..ny {
            let mut cx = usize::from(cy == 0);
            while cx * ny < nx * (ny - cy) {
                let value = byte(ac_start + (ac_index >> 1));
                ac.push((((value >> ((ac_index & 1) << 2)) & 15) as f64 / 7.5 - 1.0) * scale);
                ac_index += 1;
                cx += 1;
            }
        }
        ac
    };
    let l_ac = decode_channel(lx, ly, l_scale);
    let p_ac = decode_channel(3, 3, p_scale * 1.25);
    let q_ac = decode_channel(3, 3, q_scale * 1.25);
    let a_ac = if has_alpha {
        decode_channel(5, 5, a_scale)
    } else {
        Vec::new()
    };
    let ratio = {
        let rx = if is_landscape { alpha_limit } else { header16 & 7 };
        let ry = if is_landscape { header16 & 7 } else { alpha_limit };
        if rx > 0 && ry > 0 { rx as f64 / ry as f64 } else { 1.0 }
    };
    let w = ((if ratio > 1.0 { 32.0 } else { 32.0 * ratio }).round() as usize).max(1);
    let h = ((if ratio > 1.0 { 32.0 / ratio } else { 32.0 }).round() as usize).max(1);
    let mut pixels = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            let l = channel_value(l_dc, &l_ac, lx, ly, x, y, w, h);
            let p = channel_value(p_dc, &p_ac, 3, 3, x, y, w, h);
            let q = channel_value(q_dc, &q_ac, 3, 3, x, y, w, h);
            let alpha = if has_alpha {
                channel_value(a_dc, &a_ac, 5, 5, x, y, w, h)
            } else {
                1.0
            };
            let b = l - 2.0 / 3.0 * p;
            let r = f64::midpoint(3.0 * l - b, q);
            let g = r - q;
            pixels.extend([clamp_byte(r), clamp_byte(g), clamp_byte(b), clamp_byte(alpha)]);
        }
    }
    RgbaImage {
        width: w,
        height: h,
        pixels,
    }
}

#[allow(clippy::too_many_arguments)] // the PHP twin's signature
fn channel_value(dc: f64, ac: &[f64], nx: usize, ny: usize, x: usize, y: usize, w: usize, h: usize) -> f64 {
    let mut value = dc;
    let mut index = 0;
    for cy in 0..ny {
        let fy = (PI / h as f64 * (y as f64 + 0.5) * cy as f64).cos();
        let mut cx = usize::from(cy == 0);
        while cx * ny < nx * (ny - cy) {
            let fx = (PI / w as f64 * (x as f64 + 0.5) * cx as f64).cos();
            value += ac.get(index).copied().unwrap_or(0.0) * fx * fy * 2.0;
            index += 1;
            cx += 1;
        }
    }
    value
}

fn clamp_byte(value: f64) -> u8 {
    (255.0 * value.min(1.0)).max(0.0) as u8
}

const BASE83: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz#$%*+,-.:;=?@[]^_{|}~";

/// The `BlurHash` of `image` with 4×3 components.
pub fn blurhash(image: &RgbaImage) -> String {
    blurhash_with(image, 4, 3)
}

/// The `BlurHash` of `image` with `components_x × components_y` components (each 1–9).
pub fn blurhash_with(image: &RgbaImage, components_x: usize, components_y: usize) -> String {
    let components_x = components_x.clamp(1, 9);
    let components_y = components_y.clamp(1, 9);
    let (width, height, pixels) = (image.width, image.height, &image.pixels);
    let mut factors: Vec<[f64; 3]> = Vec::new();
    let mut max_ac: f64 = 0.0;
    for y in 0..components_y {
        for x in 0..components_x {
            let normalisation = if x == 0 && y == 0 { 1.0 } else { 2.0 };
            let (mut r, mut g, mut b) = (0.0, 0.0, 0.0);
            for py in 0..height {
                for px in 0..width {
                    let basis = normalisation
                        * (PI * x as f64 * px as f64 / width as f64).cos()
                        * (PI * y as f64 * py as f64 / height as f64).cos();
                    let offset = (py * width + px) * 4;
                    r += basis * srgb_to_linear(pixels.get(offset).copied().unwrap_or(0));
                    g += basis * srgb_to_linear(pixels.get(offset + 1).copied().unwrap_or(0));
                    b += basis * srgb_to_linear(pixels.get(offset + 2).copied().unwrap_or(0));
                }
            }
            let scale = 1.0 / (width * height) as f64;
            let factor = [r * scale, g * scale, b * scale];
            if x != 0 || y != 0 {
                max_ac = max_ac.max(factor[0].abs()).max(factor[1].abs()).max(factor[2].abs());
            }
            factors.push(factor);
        }
    }
    let dc = factors.first().copied().unwrap_or([0.0; 3]);
    let ac_count = factors.len().saturating_sub(1);
    let mut hash = encode_base83(((components_x - 1) + (components_y - 1) * 9) as u64, 1);
    let maximum_value = if ac_count > 0 {
        let quantised_max = ((max_ac * 166.0 - 0.5).floor() as i64).clamp(0, 82);
        hash.push_str(&encode_base83(quantised_max as u64, 1));
        (quantised_max + 1) as f64 / 166.0
    } else {
        hash.push_str(&encode_base83(0, 1));
        1.0
    };
    let encoded_dc = (u64::from(linear_to_srgb(dc[0])) << 16)
        + (u64::from(linear_to_srgb(dc[1])) << 8)
        + u64::from(linear_to_srgb(dc[2]));
    hash.push_str(&encode_base83(encoded_dc, 4));
    for factor in factors.iter().skip(1) {
        let value = quantise_ac(factor[0], maximum_value) * 19 * 19
            + quantise_ac(factor[1], maximum_value) * 19
            + quantise_ac(factor[2], maximum_value);
        hash.push_str(&encode_base83(value, 2));
    }
    hash
}

/// Decodes a `BlurHash` to a `width × height` image.
pub fn blurhash_to_rgba(hash: &str, width: usize, height: usize) -> RgbaImage {
    let size_flag = decode_base83(hash.get(0..1).unwrap_or_default());
    let components_x = (size_flag % 9) as usize + 1;
    let components_y = (size_flag / 9) as usize + 1;
    let quantised_max = decode_base83(hash.get(1..2).unwrap_or_default());
    let maximum_value = (quantised_max + 1) as f64 / 166.0;
    let mut colors: Vec<[f64; 3]> = Vec::new();
    for i in 0..components_x * components_y {
        if i == 0 {
            let value = decode_base83(hash.get(2..6).unwrap_or_default());
            colors.push([
                srgb_to_linear(((value >> 16) & 0xFF) as u8),
                srgb_to_linear(((value >> 8) & 0xFF) as u8),
                srgb_to_linear((value & 0xFF) as u8),
            ]);
        } else {
            let start = 4 + i * 2;
            let value = decode_base83(hash.get(start..start + 2).unwrap_or_default());
            let (r, g, b) = (value / (19 * 19), (value / 19) % 19, value % 19);
            colors.push([
                sign_pow((r as f64 - 9.0) / 9.0, 2.0) * maximum_value,
                sign_pow((g as f64 - 9.0) / 9.0, 2.0) * maximum_value,
                sign_pow((b as f64 - 9.0) / 9.0, 2.0) * maximum_value,
            ]);
        }
    }
    let mut pixels = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        for x in 0..width {
            let (mut r, mut g, mut b) = (0.0, 0.0, 0.0);
            for cy in 0..components_y {
                for cx in 0..components_x {
                    let basis = (PI * x as f64 * cx as f64 / width as f64).cos()
                        * (PI * y as f64 * cy as f64 / height as f64).cos();
                    let color = colors.get(cy * components_x + cx).copied().unwrap_or([0.0; 3]);
                    r += color[0] * basis;
                    g += color[1] * basis;
                    b += color[2] * basis;
                }
            }
            pixels.extend([linear_to_srgb(r), linear_to_srgb(g), linear_to_srgb(b), 255]);
        }
    }
    RgbaImage { width, height, pixels }
}

fn quantise_ac(component: f64, maximum_value: f64) -> u64 {
    let signed = sign_pow(component / maximum_value, 0.5);
    ((signed * 9.0 + 9.5).floor() as i64).clamp(0, 18) as u64
}

fn sign_pow(value: f64, exponent: f64) -> f64 {
    (if value < 0.0 { -1.0 } else { 1.0 }) * value.abs().powf(exponent)
}

fn srgb_to_linear(value: u8) -> f64 {
    let v = f64::from(value) / 255.0;
    if v <= 0.040_45 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(value: f64) -> u8 {
    let v = value.clamp(0.0, 1.0);
    let srgb = if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    ((srgb * 255.0 + 0.5) as i64).clamp(0, 255) as u8
}

fn encode_base83(value: u64, length: u32) -> String {
    let mut result = String::new();
    for i in 1..=length {
        let divisor = 83_u64.pow(length - i);
        let digit = (value / divisor) % 83;
        result.push(char::from(BASE83.get(digit as usize).copied().unwrap_or(b'0')));
    }
    result
}

fn decode_base83(value: &str) -> u64 {
    value.bytes().fold(0, |result, byte| {
        result * 83 + BASE83.iter().position(|&known| known == byte).unwrap_or(0) as u64
    })
}

/// Both placeholders for `image`, as configured.
pub fn for_pixels(image: &RgbaImage, thumbhash_on: bool, blurhash_on: bool) -> Placeholders {
    Placeholders {
        thumbhash: thumbhash_on.then(|| thumbhash(image)),
        blurhash: blurhash_on.then(|| blurhash(image)),
    }
}

/// The decoded placeholder as pixels: the `ThumbHash`, else a 32×32 `BlurHash`.
pub fn decoded(placeholders: &Placeholders) -> Option<RgbaImage> {
    if let Some(hash) = placeholders.thumbhash.as_deref().filter(|hash| !hash.is_empty()) {
        return Some(thumbhash_to_rgba(hash));
    }
    placeholders
        .blurhash
        .as_deref()
        .filter(|hash| !hash.is_empty())
        .map(|hash| blurhash_to_rgba(hash, 32, 32))
}

/// A `data:image/png;base64,…` URI of the decoded placeholder.
pub fn data_uri(placeholders: &Placeholders) -> Option<String> {
    let decoded = decoded(placeholders)?;
    let width = u32::try_from(decoded.width.max(1)).ok()?;
    let height = u32::try_from(decoded.height.max(1)).ok()?;
    let buffer = image::RgbaImage::from_raw(width, height, decoded.pixels)?;
    let mut png = std::io::Cursor::new(Vec::new());
    buffer.write_to(&mut png, image::ImageFormat::Png).ok()?;
    Some(format!("data:image/png;base64,{}", STANDARD.encode(png.into_inner())))
}

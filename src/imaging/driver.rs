//! The image driver: decode (guarded), orient, fit, encode. The default runs on the `image`
//! crate (jpeg, png, gif, webp); a host may swap in its own [`ImageDriver`].

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)] // pixel geometry mirrors the PHP twin's float-to-int rounding

use std::io::Cursor;

use image::imageops::FilterType;
use image::{DynamicImage, GenericImageView, ImageFormat, Rgba, RgbaImage as Buffer};

use crate::error::{MediaError, VariantProblem};
use crate::imaging::exif;
use crate::imaging::placeholders::RgbaImage;
use crate::variants::{Fit, Manipulations};

/// The raster types the package decodes (the PHP twin's decode guard). Of these, the built-in
/// driver reads jpeg, png, gif and webp; the others are stored without variants or placeholders.
pub const DECODED_TYPES: &[&str] = &[
    "image/jpeg",
    "image/png",
    "image/gif",
    "image/webp",
    "image/avif",
    "image/bmp",
    "image/x-ms-bmp",
    "image/tiff",
    "image/heic",
    "image/heif",
    "image/vnd.microsoft.icon",
    "image/x-icon",
];

/// Whether the decode guard lets `mime_type` through.
pub fn decodes(mime_type: Option<&str>) -> bool {
    mime_type.is_some_and(|mime| DECODED_TYPES.contains(&mime))
}

/// Renders variants and samples pixels. Swap the default with
/// `app.instance_as(Arc::new(MyDriver) as Arc<dyn ImageDriver>)`.
pub trait ImageDriver: Send + Sync {
    /// The driver's name, as in error messages.
    fn name(&self) -> &'static str;

    /// Whether it can write `format` (`jpg`, `png`, `webp`, `gif`, `avif`).
    fn supports_format(&self, format: &str) -> bool;

    /// The display dimensions (after EXIF orientation) of `bytes`.
    ///
    /// # Errors
    ///
    /// When the image can't be decoded or is over the pixel cap.
    fn dimensions(
        &self,
        bytes: &[u8],
        mime_type: Option<&str>,
        max_pixels: Option<u64>,
    ) -> Result<(u32, u32), MediaError>;

    /// Applies `manipulations` to `bytes` and encodes the result.
    ///
    /// # Errors
    ///
    /// When the image can't be decoded or the format can't be written.
    fn render(
        &self,
        bytes: &[u8],
        mime_type: Option<&str>,
        max_pixels: Option<u64>,
        manipulations: &Manipulations,
    ) -> Result<Vec<u8>, MediaError>;

    /// The image scaled to fit `max_size × max_size`, as RGBA pixels (for placeholders).
    ///
    /// # Errors
    ///
    /// When the image can't be decoded.
    fn pixels(
        &self,
        bytes: &[u8],
        mime_type: Option<&str>,
        max_pixels: Option<u64>,
        max_size: u32,
    ) -> Result<RgbaImage, MediaError>;
}

/// The built-in driver on the `image` crate.
#[derive(Debug, Clone, Copy, Default)]
pub struct BuiltinDriver;

impl BuiltinDriver {
    fn format(mime_type: Option<&str>) -> Result<ImageFormat, MediaError> {
        let mime = mime_type.unwrap_or_default();
        if !decodes(mime_type) {
            return Err(MediaError::InvalidVariant {
                problem: VariantProblem::NotRaster {
                    mime_type: mime.to_owned(),
                },
            });
        }
        match mime {
            "image/jpeg" => Ok(ImageFormat::Jpeg),
            "image/png" => Ok(ImageFormat::Png),
            "image/gif" => Ok(ImageFormat::Gif),
            "image/webp" => Ok(ImageFormat::WebP),
            _ => Err(undecodable("the built-in image driver cannot read this type")),
        }
    }

    fn load(bytes: &[u8], mime_type: Option<&str>, max_pixels: Option<u64>) -> Result<DynamicImage, MediaError> {
        let format = Self::format(mime_type)?;
        let reader = image::ImageReader::with_format(Cursor::new(bytes), format);
        let (width, height) = reader
            .into_dimensions()
            .map_err(|_| undecodable("its dimensions cannot be read"))?;
        if width < 1 || height < 1 {
            return Err(undecodable("its dimensions cannot be read"));
        }
        if let Some(max) = max_pixels
            && u64::from(width) * u64::from(height) > max
        {
            return Err(MediaError::InvalidVariant {
                problem: VariantProblem::TooManyPixels {
                    width,
                    height,
                    max_pixels: max,
                },
            });
        }
        let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
        reader.no_limits();
        let image = reader.decode().map_err(|error| undecodable(&error.to_string()))?;
        Ok(orient(image, exif::from_bytes(bytes)))
    }
}

fn undecodable(reason: &str) -> MediaError {
    MediaError::InvalidVariant {
        problem: VariantProblem::Undecodable {
            reason: reason.to_owned(),
        },
    }
}

fn orient(image: DynamicImage, orientation: u8) -> DynamicImage {
    match orientation {
        2 => image.fliph(),
        3 => image.rotate180(),
        4 => image.flipv(),
        5 => image.rotate90().fliph(),
        6 => image.rotate90(),
        7 => image.rotate270().fliph(),
        8 => image.rotate270(),
        _ => image,
    }
}

impl ImageDriver for BuiltinDriver {
    fn name(&self) -> &'static str {
        "image"
    }

    fn supports_format(&self, format: &str) -> bool {
        matches!(format, "jpg" | "jpeg" | "png" | "webp" | "gif")
    }

    /// Reads the size from the header alone (the PHP twin's `getimagesize`): no decode and no
    /// pixel cap, so a bucket's dimension rules see images too large to render.
    fn dimensions(
        &self,
        bytes: &[u8],
        mime_type: Option<&str>,
        _max_pixels: Option<u64>,
    ) -> Result<(u32, u32), MediaError> {
        let format = Self::format(mime_type)?;
        let (width, height) = image::ImageReader::with_format(Cursor::new(bytes), format)
            .into_dimensions()
            .map_err(|_| undecodable("its dimensions cannot be read"))?;
        if width < 1 || height < 1 {
            return Err(undecodable("its dimensions cannot be read"));
        }
        // EXIF orientations 5–8 turn the image a quarter: what a viewer sees is the other way.
        Ok(if (5..=8).contains(&exif::from_bytes(bytes)) {
            (height, width)
        } else {
            (width, height)
        })
    }

    fn render(
        &self,
        bytes: &[u8],
        mime_type: Option<&str>,
        max_pixels: Option<u64>,
        manipulations: &Manipulations,
    ) -> Result<Vec<u8>, MediaError> {
        if !self.supports_format(&manipulations.format) {
            return Err(MediaError::InvalidVariant {
                problem: VariantProblem::UnsupportedFormat {
                    driver: self.name().to_owned(),
                    format: manipulations.format.clone(),
                },
            });
        }
        let image = Self::load(bytes, mime_type, max_pixels)?;
        let background = background_rgb(&manipulations.background);
        let image = fit(
            &image,
            manipulations.fit,
            manipulations.width,
            manipulations.height,
            background,
        );
        let image = if manipulations.sharpen > 0 {
            image.unsharpen(manipulations.sharpen as f32 / 10.0, 0)
        } else {
            image
        };
        encode(&image, &manipulations.format, manipulations.quality, background)
    }

    fn pixels(
        &self,
        bytes: &[u8],
        mime_type: Option<&str>,
        max_pixels: Option<u64>,
        max_size: u32,
    ) -> Result<RgbaImage, MediaError> {
        let image = Self::load(bytes, mime_type, max_pixels)?;
        let (width, height) = image.dimensions();
        let (target_width, target_height) =
            scale_keeping_ratio(Some(max_size.min(width)), Some(max_size.min(height)), width, height);
        let sampled = image
            .resize_exact(target_width, target_height, FilterType::Triangle)
            .to_rgba8();
        Ok(RgbaImage {
            width: target_width as usize,
            height: target_height as usize,
            pixels: sampled.into_raw(),
        })
    }
}

fn fit(image: &DynamicImage, mode: Fit, width: Option<u32>, height: Option<u32>, background: [u8; 3]) -> DynamicImage {
    let (source_width, source_height) = image.dimensions();
    let target_width = width.unwrap_or(source_width).max(1);
    let target_height = height.unwrap_or(source_height).max(1);
    match mode {
        Fit::Stretch => image.resize_exact(target_width, target_height, FilterType::Triangle),
        Fit::Contain => {
            let (w, h) = scale_keeping_ratio(Some(target_width), Some(target_height), source_width, source_height);
            image.resize_exact(w, h, FilterType::Triangle)
        }
        Fit::Cover | Fit::Crop => {
            let scale = (f64::from(target_width) / f64::from(source_width))
                .max(f64::from(target_height) / f64::from(source_height));
            let scaled_width = (f64::from(source_width) * scale).ceil();
            let scaled_height = (f64::from(source_height) * scale).ceil();
            let offset_x = ((scaled_width - f64::from(target_width)) / 2.0 / scale) as u32;
            let offset_y = ((scaled_height - f64::from(target_height)) / 2.0 / scale) as u32;
            let crop_width = ((f64::from(target_width) / scale) as u32).clamp(1, source_width);
            let crop_height = ((f64::from(target_height) / scale) as u32).clamp(1, source_height);
            image
                .crop_imm(offset_x, offset_y, crop_width, crop_height)
                .resize_exact(target_width, target_height, FilterType::Triangle)
        }
        Fit::Fill => {
            let (w, h) = scale_keeping_ratio(Some(target_width), Some(target_height), source_width, source_height);
            let scaled = image.resize_exact(w, h, FilterType::Triangle).to_rgba8();
            let mut canvas = Buffer::from_pixel(
                target_width,
                target_height,
                Rgba([background[0], background[1], background[2], 255]),
            );
            image::imageops::overlay(
                &mut canvas,
                &scaled,
                i64::from((target_width - w) / 2),
                i64::from((target_height - h) / 2),
            );
            DynamicImage::ImageRgba8(canvas)
        }
    }
}

/// The PHP twin's `scaleKeepingRatio`.
pub(crate) fn scale_keeping_ratio(
    width: Option<u32>,
    height: Option<u32>,
    source_width: u32,
    source_height: u32,
) -> (u32, u32) {
    let (source_width_f, source_height_f) = (f64::from(source_width.max(1)), f64::from(source_height.max(1)));
    match (width, height) {
        (None, None) => (source_width, source_height),
        (None, Some(height)) => {
            let ratio = f64::from(height) / source_height_f;
            (((source_width_f * ratio).round() as u32).max(1), height)
        }
        (Some(width), None) => {
            let ratio = f64::from(width) / source_width_f;
            (width, ((source_height_f * ratio).round() as u32).max(1))
        }
        (Some(width), Some(height)) => {
            let ratio = (f64::from(width) / source_width_f).min(f64::from(height) / source_height_f);
            (
                ((source_width_f * ratio).round() as u32).max(1),
                ((source_height_f * ratio).round() as u32).max(1),
            )
        }
    }
}

fn background_rgb(color: &str) -> [u8; 3] {
    let hex = color.trim_start_matches('#');
    if hex.len() != 6 || !hex.is_ascii() {
        return [255, 255, 255];
    }
    let channel = |range: std::ops::Range<usize>| u8::from_str_radix(&hex[range], 16).unwrap_or(0);
    [channel(0..2), channel(2..4), channel(4..6)]
}

fn encode(image: &DynamicImage, format: &str, quality: u8, background: [u8; 3]) -> Result<Vec<u8>, MediaError> {
    let mut out = Cursor::new(Vec::new());
    let failed = |error: image::ImageError| undecodable(&error.to_string());
    match format {
        "png" => image.write_to(&mut out, ImageFormat::Png).map_err(failed)?,
        "gif" => image.write_to(&mut out, ImageFormat::Gif).map_err(failed)?,
        // The `image` crate's WebP encoder is lossless; quality doesn't apply.
        "webp" => DynamicImage::ImageRgba8(image.to_rgba8())
            .write_to(&mut out, ImageFormat::WebP)
            .map_err(failed)?,
        _ => {
            // JPEG has no alpha: flatten onto the background, as the PHP twin does.
            let rgba = image.to_rgba8();
            let mut flat = image::RgbImage::new(rgba.width(), rgba.height());
            for (x, y, pixel) in rgba.enumerate_pixels() {
                let alpha = u16::from(pixel[3]);
                let blend = |channel: u8, back: u8| {
                    ((u16::from(channel) * alpha + u16::from(back) * (255 - alpha)) / 255) as u8
                };
                flat.put_pixel(
                    x,
                    y,
                    image::Rgb([
                        blend(pixel[0], background[0]),
                        blend(pixel[1], background[1]),
                        blend(pixel[2], background[2]),
                    ]),
                );
            }
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality.clamp(1, 100))
                .encode_image(&flat)
                .map_err(failed)?;
        }
    }
    Ok(out.into_inner())
}

//! The built-in image driver: fits, formats, EXIF orientation and its limits.

mod common;

use common::{jpeg, png};
use media_library_for_rust_laravel::imaging::driver::{BuiltinDriver, ImageDriver, decodes};
use media_library_for_rust_laravel::imaging::exif;
use media_library_for_rust_laravel::{Fit, Format, MediaError, Variant};

fn render(bytes: &[u8], mime: &str, variant: &Variant) -> Result<image::DynamicImage, MediaError> {
    let manipulations = variant.manipulations("png", 80, "#336699");
    let rendered = BuiltinDriver.render(bytes, Some(mime), None, &manipulations)?;
    Ok(image::load_from_memory(&rendered).expect("the output decodes"))
}

fn size(image: &image::DynamicImage) -> (u32, u32) {
    (image.width(), image.height())
}

/// `jpeg` with an APP1 segment recording `orientation`, big- or little-endian.
fn oriented(jpeg: &[u8], orientation: u16, big_endian: bool) -> Vec<u8> {
    let u16b = |value: u16| {
        if big_endian {
            value.to_be_bytes()
        } else {
            value.to_le_bytes()
        }
    };
    let u32b = |value: u32| {
        if big_endian {
            value.to_be_bytes()
        } else {
            value.to_le_bytes()
        }
    };
    let mut tiff = Vec::new();
    tiff.extend_from_slice(if big_endian { b"MM" } else { b"II" });
    tiff.extend_from_slice(&u16b(42));
    tiff.extend_from_slice(&u32b(8));
    tiff.extend_from_slice(&u16b(1));
    tiff.extend_from_slice(&u16b(0x0112));
    tiff.extend_from_slice(&u16b(3));
    tiff.extend_from_slice(&u32b(1));
    tiff.extend_from_slice(&u16b(orientation));
    tiff.extend_from_slice(&[0, 0]);
    tiff.extend_from_slice(&u32b(0));
    let length = u16::try_from(2 + 6 + tiff.len()).expect("fits");
    let mut bytes = vec![0xFF, 0xD8, 0xFF, 0xE1];
    bytes.extend_from_slice(&length.to_be_bytes());
    bytes.extend_from_slice(b"Exif\0\0");
    bytes.extend_from_slice(&tiff);
    bytes.extend_from_slice(&jpeg[2..]);
    bytes
}

#[test]
fn every_fit_lands_in_its_box() {
    let source = png(40, 20);
    let boxed = |fit| Variant::new("v").width(10).height(10).fit(fit);
    assert_eq!(
        size(&render(&source, "image/png", &boxed(Fit::Contain)).expect("renders")),
        (10, 5)
    );
    assert_eq!(
        size(&render(&source, "image/png", &boxed(Fit::Cover)).expect("renders")),
        (10, 10)
    );
    assert_eq!(
        size(&render(&source, "image/png", &boxed(Fit::Crop)).expect("renders")),
        (10, 10)
    );
    assert_eq!(
        size(&render(&source, "image/png", &boxed(Fit::Fill)).expect("renders")),
        (10, 10)
    );
    assert_eq!(
        size(&render(&source, "image/png", &boxed(Fit::Stretch)).expect("renders")),
        (10, 10)
    );
    assert_eq!(
        size(&render(&source, "image/png", &Variant::new("w").width(20)).expect("renders")),
        (20, 10)
    );
    assert_eq!(
        size(&render(&source, "image/png", &Variant::new("h").height(5)).expect("renders")),
        (10, 5)
    );
    assert_eq!(
        size(&render(&source, "image/png", &Variant::new("same")).expect("renders")),
        (40, 20)
    );
}

#[test]
fn every_writable_format_renders() {
    let source = png(12, 12);
    for format in [Format::Jpg, Format::Png, Format::Webp, Format::Gif] {
        let variant = Variant::new("v").width(6).format(format).sharpen(5).background("#000");
        let manipulations = variant.manipulations("png", 70, "#ffffff");
        let bytes = BuiltinDriver
            .render(&source, Some("image/png"), None, &manipulations)
            .expect("renders");
        let guessed = image::guess_format(&bytes).expect("a known format");
        assert_eq!(
            guessed
                .extensions_str()
                .first()
                .copied()
                .map(|ext| ext.replace("jpeg", "jpg")),
            Some(format.to_string())
        );
    }
    let avif = Variant::new("v").format(Format::Avif).manipulations("png", 70, "#fff");
    assert!(!BuiltinDriver.supports_format("avif"));
    let refused = BuiltinDriver.render(&source, Some("image/png"), None, &avif);
    assert!(matches!(refused, Err(MediaError::InvalidVariant { .. })), "{refused:?}");
}

#[test]
fn exif_orientation_is_applied() {
    let source = jpeg(16, 8);
    assert_eq!(exif::from_bytes(&source), exif::UPRIGHT);
    for orientation in 1..=8_u16 {
        for big_endian in [true, false] {
            let bytes = oriented(&source, orientation, big_endian);
            assert_eq!(u16::from(exif::from_bytes(&bytes)), orientation);
            let expected = if exif::swaps_dimensions(u8::try_from(orientation).unwrap_or(1)) {
                (8, 16)
            } else {
                (16, 8)
            };
            assert_eq!(
                BuiltinDriver
                    .dimensions(&bytes, Some("image/jpeg"), None)
                    .expect("decodes"),
                expected,
                "{orientation}"
            );
        }
    }
    assert_eq!(exif::from_bytes(&oriented(&source, 9, true)), exif::UPRIGHT);
    assert_eq!(exif::from_bytes(b"not a jpeg"), exif::UPRIGHT);
    assert_eq!(exif::from_bytes(&[0xFF, 0xD8, 0xFF, 0xE1, 0x00, 0x01]), exif::UPRIGHT);
    let mut broken = oriented(&source, 6, true);
    broken[12] = b'X';
    assert_eq!(exif::from_bytes(&broken), exif::UPRIGHT);
}

#[test]
fn the_driver_refuses_what_it_cannot_read() {
    // Dimensions come from the header: the pixel cap guards decoding only.
    let header = BuiltinDriver.dimensions(&png(20, 20), Some("image/png"), Some(100));
    assert_eq!(header.ok(), Some((20, 20)));
    let too_big = BuiltinDriver.pixels(&png(20, 20), Some("image/png"), Some(100), 10);
    assert!(matches!(too_big, Err(MediaError::InvalidVariant { .. })), "{too_big:?}");
    let not_raster = BuiltinDriver.dimensions(b"%PDF", Some("application/pdf"), None);
    assert!(
        matches!(not_raster, Err(MediaError::InvalidVariant { .. })),
        "{not_raster:?}"
    );
    let broken = BuiltinDriver.dimensions(b"\x89PNG\r\n\x1a\nnope", Some("image/png"), None);
    assert!(matches!(broken, Err(MediaError::InvalidVariant { .. })), "{broken:?}");
    let pixels = BuiltinDriver
        .pixels(&png(300, 150), Some("image/png"), None, 100)
        .expect("samples");
    assert_eq!((pixels.width, pixels.height), (100, 50));
    assert!(
        decodes(Some("image/webp")) && decodes(Some("image/gif")) && !decodes(Some("image/svg+xml")) && !decodes(None)
    );
    assert_eq!(BuiltinDriver.name(), "image");
}

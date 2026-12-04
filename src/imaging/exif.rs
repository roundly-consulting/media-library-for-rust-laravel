//! The EXIF orientation of a JPEG: the PHP twin's `ExifOrientation`, byte for byte.

/// Upright: no rotation.
pub const UPRIGHT: u8 = 1;

const ORIENTATION_TAG: u32 = 0x0112;
const TYPE_SHORT: u32 = 3;

/// The orientation (1–8) a JPEG's APP1 segment records, or 1.
pub fn from_bytes(bytes: &[u8]) -> u8 {
    if !bytes.starts_with(&[0xFF, 0xD8]) {
        return UPRIGHT;
    }
    let mut offset = 2;
    while offset + 4 <= bytes.len() && bytes.get(offset) == Some(&0xFF) {
        let marker = bytes.get(offset + 1).copied().unwrap_or(0);
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        let Some(segment_length) = unsigned(true, bytes, offset + 2, 2) else {
            break;
        };
        if segment_length < 2 {
            break;
        }
        let segment_length = segment_length as usize;
        if marker == 0xE1 && bytes.get(offset + 4..offset + 10) == Some(b"Exif\0\0".as_slice()) {
            let end = (offset + 2 + segment_length).min(bytes.len());
            return from_tiff(bytes.get(offset + 10..end).unwrap_or_default());
        }
        offset += 2 + segment_length;
    }
    UPRIGHT
}

/// Whether the orientation swaps width and height (5–8).
pub const fn swaps_dimensions(orientation: u8) -> bool {
    orientation >= 5 && orientation <= 8
}

fn from_tiff(tiff: &[u8]) -> u8 {
    let big_endian = match tiff.get(0..2) {
        Some(b"MM") => true,
        Some(b"II") => false,
        _ => return UPRIGHT,
    };
    let Some(ifd) = unsigned(big_endian, tiff, 4, 4) else {
        return UPRIGHT;
    };
    let ifd = ifd as usize;
    let Some(entries) = unsigned(big_endian, tiff, ifd, 2) else {
        return UPRIGHT;
    };
    for i in 0..entries as usize {
        let entry = ifd + 2 + i * 12;
        if unsigned(big_endian, tiff, entry, 2) != Some(ORIENTATION_TAG) {
            continue;
        }
        let value = unsigned(big_endian, tiff, entry + 8, 2);
        return match (unsigned(big_endian, tiff, entry + 2, 2), value) {
            (Some(TYPE_SHORT), Some(value @ 1..=8)) => u8::try_from(value).unwrap_or(UPRIGHT),
            _ => UPRIGHT,
        };
    }
    UPRIGHT
}

fn unsigned(big_endian: bool, bytes: &[u8], offset: usize, size: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset.checked_add(size)?)?;
    Some(match (size, big_endian) {
        (2, true) => u32::from(u16::from_be_bytes([slice[0], slice[1]])),
        (2, false) => u32::from(u16::from_le_bytes([slice[0], slice[1]])),
        (4, true) => u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]),
        (4, false) => u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]),
        _ => return None,
    })
}

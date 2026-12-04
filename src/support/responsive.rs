//! Responsive image markup from the generated width ladder: the PHP twin's
//! `ResponsiveImageGenerator`. It only reads generated widths; it never renders files.

use std::collections::BTreeMap;

use crate::contract::MediaLibraryApi;
use crate::error::MediaError;
use crate::models::Media;
use crate::variants::{RESPONSIVE_PREFIX, responsive_name};

/// The generated responsive widths of `media`, ascending.
pub fn generated_widths(media: &Media) -> Vec<u32> {
    let mut widths: Vec<u32> = media
        .generated_variant_records()
        .into_iter()
        .filter_map(|(name, _)| name.strip_prefix(RESPONSIVE_PREFIX)?.parse().ok())
        .filter(|width| *width > 0)
        .collect();
    widths.sort_unstable();
    widths
}

/// `"…/responsive-320.webp 320w, …/responsive-640.webp 640w"`; empty without widths.
pub(crate) async fn srcset<A: MediaLibraryApi + ?Sized>(api: &A, media: &Media) -> Result<String, MediaError> {
    let mut entries = Vec::new();
    for width in generated_widths(media) {
        entries.push(format!("{} {width}w", api.url(media, &responsive_name(width)).await?));
    }
    Ok(entries.join(", "))
}

/// An `<img>` tag: `src` (the smallest width, else `base`), `srcset`, the `sizes`, `alt` and
/// `class` of `attributes`, and the placeholder as a blur-up background.
pub(crate) async fn image_tag<A: MediaLibraryApi + ?Sized>(
    api: &A,
    media: &Media,
    base: &str,
    attributes: &BTreeMap<String, String>,
) -> Result<String, MediaError> {
    if !media.is_image() {
        return Err(MediaError::MediaIsNotAnImage {
            uuid: media.uuid.to_string(),
        });
    }
    let srcset = srcset(api, media).await?;
    let src = match generated_widths(media).first() {
        Some(width) => api.url(media, &responsive_name(*width)).await?,
        None => api.url(media, base).await?,
    };
    let mut pairs: Vec<(&str, String)> = vec![("src", src)];
    if !srcset.is_empty() {
        pairs.push(("srcset", srcset));
    }
    for name in ["sizes", "alt", "class"] {
        if let Some(value) = attributes.get(name) {
            pairs.push((name, value.clone()));
        }
    }
    if let Some(uri) = media.placeholder_data_uri() {
        pairs.push(("style", format!("background-size:cover;background-image:url('{uri}')")));
    }
    let mut tag = String::from("<img");
    for (name, value) in pairs {
        tag.push(' ');
        tag.push_str(name);
        tag.push_str("=\"");
        tag.push_str(&escape(&value));
        tag.push('"');
    }
    tag.push('>');
    Ok(tag)
}

/// PHP's `htmlspecialchars($value, ENT_QUOTES)`.
fn escape(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#039;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            other => escaped.push(other),
        }
    }
    escaped
}

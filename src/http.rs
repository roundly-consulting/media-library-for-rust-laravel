//! The signed stream route: private media (and disks without public URLs) served by the app.

use laravel::http::{Query, StatusCode};
use laravel::routing::Params;
use laravel::storage::FileResponse;
use serde::Deserialize;

use crate::config;
use crate::models::Media;
use crate::support::{checksum, file_names, storage};

/// Types a browser may render inline; anything else downloads.
pub const INLINE_SAFE_TYPES: &[&str] = &[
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
    "image/x-icon",
    "image/vnd.microsoft.icon",
    "application/pdf",
    "text/plain",
];

/// Whether `mime_type` may be shown inline.
pub fn is_inline_safe(mime_type: Option<&str>) -> bool {
    let mime = mime_type
        .unwrap_or_default()
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    INLINE_SAFE_TYPES.contains(&mime.as_str()) || mime.starts_with("audio/") || mime.starts_with("video/")
}

/// The stream route's path parameters.
#[derive(Debug, Deserialize)]
pub struct StreamParams {
    /// The media's uuid.
    pub media: String,
    /// The variant, or none for the original.
    pub variant: Option<String>,
}

/// The stream route's query.
#[derive(Debug, Default)]
#[laravel::query]
pub struct StreamQuery {
    /// `1` to download.
    pub download: Option<String>,
    /// The file name to serve as.
    pub name: Option<String>,
}

/// `GET {prefix}/{media}/{variant?}`, behind `ValidateSignature`: streams a media's original or
/// variant, inline when its type is inline-safe, else as a download.
///
/// # Errors
///
/// `404` for an unknown media, a variant not generated or a missing file; the checksum error
/// when `MEDIA_VERIFY_CHECKSUM_ON_READ` finds the file changed.
pub async fn stream(
    Params(params): Params<StreamParams>,
    Query(query): Query<StreamQuery>,
) -> laravel::Result<FileResponse> {
    let not_found = || laravel::abort(StatusCode::NOT_FOUND);
    let uuid: laravel::str::Uuid = params.media.parse().map_err(|_| not_found())?;
    let media = Media::query()
        .filter(Media::uuid.eq(uuid))
        .filter(Media::deleted_at.is_null())
        .first()
        .await?
        .ok_or_else(not_found)?;
    let variant = params.variant.unwrap_or_default();
    if !variant.is_empty() && !media.has_generated_variant(&variant) {
        return Err(not_found());
    }
    let disk = media.disk_for(&variant);
    let path = if variant.is_empty() {
        media.original_path()
    } else {
        media.variant_path(&variant).unwrap_or_default()
    };
    if !storage::exists(&disk, &path).await {
        return Err(not_found());
    }
    let config = config::current();
    if config.verify_checksum_on_read
        && variant.is_empty()
        && let Some(recorded) = media.checksum.as_deref()
        && !checksum::matches_stored(config.checksum_algorithm, recorded, &disk, &path).await
    {
        return Err(crate::MediaError::ChecksumMismatch {
            uuid: media.uuid.to_string(),
        }
        .into());
    }
    let mime = mime_type(&media, &variant);
    let name = query
        .name
        .filter(|name| !name.is_empty())
        .map(|name| file_names::sanitize(&name));
    let file_name = name.clone().unwrap_or_else(|| {
        media
            .generated_variant(&variant)
            .map_or_else(|| media.file_name.clone(), |record| record.file_name)
    });
    let storage = storage::disk(&disk)?;
    let download = query
        .download
        .as_deref()
        .is_some_and(|value| value == "1" || value == "true")
        || !is_inline_safe(mime.as_deref());
    let response = if download {
        storage.download(&path)?
    } else {
        storage.response(&path)?
    };
    let response = response.name(file_name);
    Ok(match mime {
        Some(mime) => response.content_type(mime),
        None => response,
    })
}

/// The type a media (or variant) is served as.
pub fn mime_type(media: &Media, variant: &str) -> Option<String> {
    if let Some(record) = media.generated_variant(variant)
        && !record.format.is_empty()
    {
        return mime_guess::from_ext(&record.format)
            .first()
            .map(|mime| mime.essence_str().to_owned());
    }
    media.mime_type.clone().filter(|mime| !mime.is_empty())
}

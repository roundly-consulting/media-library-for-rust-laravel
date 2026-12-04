//! Media URLs: the PHP twin's `DefaultUrlGenerator`, `CdnUrlGenerator` and `MediaUrlResolver`.

use laravel::time::Moment;

use crate::config::{self, MediaConfig};
use crate::error::{MediaError, VariantProblem};
use crate::models::Media;
use crate::support::{file_names, storage};

/// The variant a URL points at: `""` (the original), a generated variant, or (with
/// `MEDIA_URL_FALLBACK_TO_ORIGINAL`) the original for one not generated yet.
fn target_variant(config: &MediaConfig, media: &Media, variant: &str) -> Result<String, MediaError> {
    if variant.is_empty() || media.has_generated_variant(variant) {
        return Ok(variant.to_owned());
    }
    if config.url_fallback_to_original {
        return Ok(String::new());
    }
    Err(MediaError::InvalidVariant {
        problem: VariantProblem::Unknown {
            name: variant.to_owned(),
        },
    })
}

fn path_of(media: &Media, variant: &str) -> String {
    if variant.is_empty() {
        media.original_path()
    } else {
        media.variant_path(variant).unwrap_or_else(|| media.original_path())
    }
}

/// The public URL of `media` (or one of its variants), CDN-rewritten when configured.
pub(crate) async fn url(media: &Media, variant: &str) -> Result<String, MediaError> {
    let config = config::current();
    let variant = target_variant(&config, media, variant)?;
    if media.is_private() {
        return Err(MediaError::MediaCannotBeStreamed);
    }
    let disk = media.disk_for(&variant);
    let url = storage::disk(&disk)?
        .url(&path_of(media, &variant))
        .await
        .map_err(|_| MediaError::DiskHasNoPublicUrl { disk: disk.clone() })?;
    Ok(cdn(&config, media, &disk, url))
}

fn cdn(config: &MediaConfig, media: &Media, disk: &str, url: String) -> String {
    // As the PHP twin: enabled without a base URL passes URLs through untouched.
    let Some(base) = config
        .cdn_base_url
        .as_deref()
        .map(str::trim)
        .filter(|base| config.cdn_enabled && !base.is_empty())
    else {
        return url;
    };
    if !config.cdn_disks.is_empty() && !config.cdn_disks.iter().any(|listed| listed == disk) {
        return url;
    }
    let (path, query) = match url::Url::parse(&url) {
        Ok(parsed) => (parsed.path().to_owned(), parsed.query().map(str::to_owned)),
        Err(_) => match url.split_once('?') {
            Some((path, query)) => (path.to_owned(), Some(query.to_owned())),
            None => (url.clone(), None),
        },
    };
    let mut rewritten = format!("{}{path}", base.trim_end_matches('/'));
    if let Some(query) = query.filter(|query| !query.is_empty()) {
        rewritten.push('?');
        rewritten.push_str(&query);
    }
    if config.cdn_cache_bust
        && let Some(updated) = media.updated_at
    {
        let separator = if rewritten.contains('?') { '&' } else { '?' };
        rewritten = format!("{rewritten}{separator}v={}", updated.as_second());
    }
    rewritten
}

/// Options for a temporary URL: force a download, name the file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TemporaryUrlOptions {
    /// Serve as an attachment.
    pub download: bool,
    /// The file name the browser shows.
    pub name: Option<String>,
}

/// A temporary URL of `media`: the disk's own presigned URL, else the signed stream route.
pub(crate) async fn temporary_url(
    media: &Media,
    variant: &str,
    expiry: Moment,
    options: &TemporaryUrlOptions,
) -> Result<String, MediaError> {
    let config = config::current();
    let variant = target_variant(&config, media, variant)?;
    let disk = media.disk_for(&variant);
    let storage = storage::disk(&disk)?;
    let wants_route = options.download || options.name.is_some();
    if !wants_route && let Ok(url) = storage.temporary_url(&path_of(media, &variant), expiry).await {
        return Ok(url);
    }
    if !config.stream_enabled {
        return Err(MediaError::TemporaryUrlNotSupported { disk });
    }
    let mut parameters: Vec<(String, String)> = vec![("media".to_owned(), media.uuid.to_string())];
    if !variant.is_empty() {
        parameters.push(("variant".to_owned(), variant.clone()));
    }
    if options.download {
        parameters.push(("download".to_owned(), "1".to_owned()));
    }
    if let Some(name) = &options.name {
        parameters.push(("name".to_owned(), file_names::sanitize(name)));
    }
    Ok(laravel::url::temporary_signed_route(
        crate::http::stream,
        expiry,
        parameters,
    )?)
}

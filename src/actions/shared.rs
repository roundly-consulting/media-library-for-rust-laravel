//! Steps several actions share: ordering, deduplication, single-file buckets, placeholders.
//! The PHP twin keeps them in `BucketGuard`, `Checksum`, `StoredFiles` and the scopes.

use laravel::db;
use package_toolkit_for_rust_laravel::reference::ModelRef;

use crate::buckets::MediaBucket;
use crate::config::{DeduplicateScope, MediaConfig};
use crate::data::{Placeholders, Visibility};
use crate::error::MediaError;
use crate::imaging::driver::{self, BuiltinDriver, ImageDriver};
use crate::imaging::placeholders;
use crate::models::Media;

/// The next `order_column` in `owner`'s `bucket` (global media: the global bucket).
pub(crate) async fn next_order_column(owner: Option<&ModelRef>, bucket: &str) -> Result<i64, MediaError> {
    let query = Media::query().filter(Media::bucket_name.eq(bucket));
    let query = match owner {
        Some(owner) => query
            .filter(Media::model_type.eq(owner.kind.as_str()))
            .filter(Media::model_id.eq(owner.id.to_string())),
        None => query
            .filter(Media::model_type.is_null())
            .filter(Media::model_id.is_null()),
    };
    let max: Option<i64> = query.max(Media::order_column).await?;
    Ok(max.unwrap_or(0) + 1)
}

/// The path prefix the `path_prefix` dedup scope compares: the directories above the media's
/// own `{uuid}` segment, ending in a slash, or empty.
pub(crate) fn path_prefix(media: &Media) -> String {
    let path = media.original_path();
    let uuid = media.uuid.to_string();
    let mut segments: Vec<&str> = path.trim_matches('/').split('/').collect();
    if let Some(own) = segments.iter().position(|segment| *segment == uuid) {
        segments.truncate(own);
    } else {
        segments.pop();
    }
    let segments: Vec<&str> = segments.into_iter().filter(|segment| !segment.is_empty()).collect();
    if segments.is_empty() {
        String::new()
    } else {
        format!("{}/", segments.join("/"))
    }
}

/// Whether `candidate` lies inside `media`'s dedup scope.
fn in_scope(scope: DeduplicateScope, candidate: &Media, media: &Media) -> bool {
    match scope {
        DeduplicateScope::Global => true,
        DeduplicateScope::Owner => {
            if media.draft_token.is_some() {
                return false;
            }
            match (&media.model_type, &media.model_id) {
                (Some(kind), Some(id)) => {
                    candidate.model_type.as_deref() == Some(kind) && candidate.model_id.as_deref() == Some(id)
                }
                _ => candidate.model_type.is_none() && candidate.model_id.is_none() && candidate.draft_token.is_none(),
            }
        }
        DeduplicateScope::PathPrefix => {
            let prefix = path_prefix(media);
            candidate.path.as_deref().is_some_and(|path| path.starts_with(&prefix))
        }
    }
}

/// The oldest row on `disk` with the same visibility and checksum inside `media`'s scope, whose
/// file still exists: the file `media` shares instead of writing its own.
pub(crate) async fn dedup_canonical(config: &MediaConfig, media: &Media) -> Result<Option<Media>, MediaError> {
    let Some(checksum) = media.checksum.as_deref() else {
        return Ok(None);
    };
    if !config.deduplicate {
        return Ok(None);
    }
    let candidates = Media::query()
        .filter(Media::disk.eq(media.disk.as_str()))
        .filter(Media::visibility.eq(media.visibility))
        .filter(Media::checksum.eq(checksum))
        .when(media.id > 0, |query| query.filter(Media::id.ne(media.id)))
        .order_by(Media::id)
        .limit(50)
        .get()
        .await?;
    for candidate in candidates {
        if !in_scope(config.deduplicate_scope, &candidate, media) {
            continue;
        }
        if crate::support::storage::exists(&candidate.disk, &candidate.original_path()).await {
            return Ok(Some(candidate));
        }
        return Ok(None);
    }
    Ok(None)
}

/// Persists the path a row resolves to before another row points at it, so reference counts
/// see the sharing. A plain update: no `updated_at` bump to change a CDN cache-bust.
pub(crate) async fn pin(media: &mut Media) -> Result<(), MediaError> {
    if media.path.as_deref().is_some_and(|path| !path.is_empty()) {
        return Ok(());
    }
    let path = media.original_path();
    if media.id > 0 {
        Media::query()
            .filter(Media::id.eq(media.id))
            .update()
            .path(Some(path.clone()))
            .updated_at(media.updated_at)
            .await?;
    }
    media.path = Some(path);
    Ok(())
}

/// Shares `canonical`'s original with a new row: locks the canonical row, checks it still holds
/// the same file (and, with `scope`, is still in scope), pins its path and runs `persist` with
/// it. `false` when the canonical row changed or vanished.
pub(crate) async fn share_original_of<F, Fut>(
    canonical: &Media,
    scope: Option<(DeduplicateScope, &Media)>,
    persist: F,
) -> Result<Option<Media>, MediaError>
where
    F: FnOnce(String) -> Fut + Send,
    Fut: Future<Output = Result<Media, MediaError>> + Send,
{
    let canonical = canonical.clone();
    let scope = scope.map(|(scope, media)| (scope, media.clone()));
    let mut persist = Some(persist);
    let result: Result<Option<Media>, MediaError> = transaction(async || {
        let Some(mut locked) = Media::query()
            .filter(Media::id.eq(canonical.id))
            .lock_for_update()
            .first()
            .await?
        else {
            return Ok(None);
        };
        if locked.disk != canonical.disk
            || locked.original_path() != canonical.original_path()
            || locked.checksum != canonical.checksum
            || scope
                .as_ref()
                .is_some_and(|(scope, media)| !in_scope(*scope, &locked, media))
        {
            return Ok(None);
        }
        pin(&mut locked).await?;
        let Some(persist) = persist.take() else {
            return Ok(None);
        };
        Ok(Some(persist(locked.original_path()).await?))
    })
    .await;
    result
}

/// Keeps one file in a single-file bucket: deletes `owner`'s other media in `bucket`.
pub(crate) async fn enforce_single_file(
    bucket: Option<&MediaBucket>,
    owner: &ModelRef,
    bucket_name: &str,
    keep: &Media,
) -> Result<(), MediaError> {
    if !bucket.is_some_and(MediaBucket::is_single_file) {
        return Ok(());
    }
    let owner = owner.clone();
    let bucket_name = bucket_name.to_owned();
    let keep_id = keep.id;
    let others: Vec<Media> = transaction(async || {
        crate::buckets::ensure_saved_owner(Some(&owner), true).await.ok();
        if !Media::query().filter(Media::id.eq(keep_id)).exists().await? {
            return Ok::<_, MediaError>(Vec::new());
        }
        Ok(Media::query()
            .filter(Media::model_type.eq(owner.kind.as_str()))
            .filter(Media::model_id.eq(owner.id.to_string()))
            .filter(Media::bucket_name.eq(bucket_name.as_str()))
            .filter(Media::id.ne(keep_id))
            .get()
            .await?)
    })
    .await?;
    for media in others {
        super::DeleteMedia::new().execute(&media).await?;
    }
    Ok(())
}

/// The image driver: the container's `dyn ImageDriver`, else the built-in one.
pub(crate) async fn image_driver() -> std::sync::Arc<dyn ImageDriver> {
    match laravel::resolve::<dyn ImageDriver>().await {
        Ok(driver) => driver.into(),
        Err(_) => std::sync::Arc::new(BuiltinDriver),
    }
}

/// The display dimensions of image bytes (EXIF orientation applied), when decodable.
pub(crate) async fn dimensions(config: &MediaConfig, bytes: &[u8], mime: Option<&str>) -> Option<(u32, u32)> {
    if !mime.is_some_and(|mime| mime.starts_with("image/")) {
        return None;
    }
    let driver = image_driver().await;
    let bytes = bytes.to_vec();
    let mime = mime.map(str::to_owned);
    let max_pixels = config.max_image_pixels.get();
    tokio::task::spawn_blocking(move || driver.dimensions(&bytes, mime.as_deref(), max_pixels).ok())
        .await
        .ok()
        .flatten()
}

/// ThumbHash/BlurHash placeholders of image bytes, per the config's switches; `None` when off
/// or undecodable.
pub(crate) async fn placeholders_for(config: &MediaConfig, bytes: &[u8], mime: Option<&str>) -> Option<Placeholders> {
    if !driver::decodes(mime) || !(config.placeholders_thumbhash || config.placeholders_blurhash) {
        return None;
    }
    let driver = image_driver().await;
    let bytes = bytes.to_vec();
    let mime = mime.map(str::to_owned);
    let max_pixels = config.max_image_pixels.get();
    let (thumbhash, blurhash) = (config.placeholders_thumbhash, config.placeholders_blurhash);
    tokio::task::spawn_blocking(move || {
        let pixels = driver.pixels(&bytes, mime.as_deref(), max_pixels, 100).ok()?;
        let computed = placeholders::for_pixels(&pixels, thumbhash, blurhash);
        (!computed.is_empty()).then_some(computed)
    })
    .await
    .ok()
    .flatten()
}

/// The visibility: the explicit one, the bucket's, else the config's default.
pub(crate) fn resolve_visibility(
    config: &MediaConfig,
    explicit: Option<Visibility>,
    bucket: Option<&MediaBucket>,
) -> Visibility {
    explicit
        .or_else(|| bucket.and_then(MediaBucket::visibility))
        .unwrap_or(config.default_visibility)
}

/// The original's disk: the explicit one, the bucket's, else `MEDIA_DISK`.
pub(crate) fn resolve_disk(config: &MediaConfig, explicit: Option<&str>, bucket: Option<&MediaBucket>) -> String {
    explicit
        .or_else(|| bucket.and_then(MediaBucket::disk))
        .unwrap_or(&config.disk)
        .to_owned()
}

/// The variants' disk: the explicit one, the bucket's, `MEDIA_VARIANTS_DISK`, else the original's.
pub(crate) fn resolve_variants_disk(
    config: &MediaConfig,
    explicit: Option<&str>,
    bucket: Option<&MediaBucket>,
    disk: &str,
) -> String {
    explicit
        .or_else(|| bucket.and_then(MediaBucket::variants_disk))
        .or(config.variants_disk.as_deref())
        .unwrap_or(disk)
        .to_owned()
}

/// Runs `work` in a database transaction, rolling back on its error and returning that error
/// as it was (the framework's transaction speaks `laravel::Error`).
pub(crate) async fn transaction<T, F>(work: F) -> Result<T, MediaError>
where
    F: AsyncFnOnce() -> Result<T, MediaError>,
{
    let mut failure: Option<MediaError> = None;
    let result = db::transaction(async |_tx| match work().await {
        Ok(value) => Ok(value),
        Err(error) => {
            failure = Some(error);
            Err(laravel::Error::msg("the media library rolled back its transaction"))
        }
    })
    .await;
    match result {
        Ok(value) => Ok(value),
        Err(error) => Err(failure.take().unwrap_or_else(|| error.into())),
    }
}

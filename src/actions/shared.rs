//! Steps several actions share: ordering, deduplication, single-file buckets, placeholders.
//! The PHP twin keeps them in `BucketGuard`, `Checksum`, `StoredFiles` and the scopes.

use laravel::db;
use package_toolkit_for_rust_laravel::reference::ModelRef;

use crate::buckets::MediaBucket;
use crate::config::MediaConfig;
use crate::data::{Placeholders, Visibility};
use crate::dedup;
use crate::error::MediaError;
use crate::imaging::driver::{self, BuiltinDriver, ImageDriver};
use crate::imaging::placeholders;
use crate::models::Media;

/// The next `order_column` in `owner`'s `bucket` (global media: the global bucket).
pub(crate) async fn next_order_column(owner: Option<&ModelRef>, bucket: &str) -> Result<i64, MediaError> {
    let query = Media::query()
        .filter(Media::bucket_name.eq(bucket))
        .filter(Media::deleted_at.is_null());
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

/// The oldest live row on `disk` with the same visibility and checksum inside `media`'s dedup
/// scope, whose file still exists: the file `media` shares instead of writing its own.
pub(crate) async fn dedup_canonical(config: &MediaConfig, media: &Media) -> Result<Option<Media>, MediaError> {
    let Some(checksum) = media.checksum.as_deref() else {
        return Ok(None);
    };
    if !config.deduplicate {
        return Ok(None);
    }
    let candidates = Media::not_trashed()
        .filter(Media::disk.eq(media.disk.as_str()))
        .filter(Media::visibility.eq(media.visibility))
        .filter(Media::checksum.eq(checksum))
        .when(media.id > 0, |query| query.filter(Media::id.ne(media.id)));
    let Some(candidates) = dedup::scope(config).await.constrain(candidates, media) else {
        return Ok(None);
    };
    let Some(candidate) = candidates.order_by(Media::id).first().await? else {
        return Ok(None);
    };
    if crate::support::storage::exists(&candidate.disk, &candidate.original_path()).await {
        Ok(Some(candidate))
    } else {
        Ok(None)
    }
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
/// the same file (and, with `scoped_for`, is still in that media's dedup scope), pins its path
/// and runs `persist` with it. `None` when the canonical row changed or vanished.
pub(crate) async fn share_original_of<F, Fut>(
    canonical: &Media,
    scoped_for: Option<&Media>,
    persist: F,
) -> Result<Option<Media>, MediaError>
where
    F: FnOnce(String) -> Fut + Send,
    Fut: Future<Output = Result<Media, MediaError>> + Send,
{
    let canonical = canonical.clone();
    let scoped_for = scoped_for.cloned();
    let mut persist = Some(persist);
    let result: Result<Option<Media>, MediaError> = transaction(async || {
        let Some(mut locked) = Media::not_trashed()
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
        {
            return Ok(None);
        }
        if let Some(media) = &scoped_for {
            let row = Media::not_trashed().filter(Media::id.eq(locked.id));
            match dedup::scope(&crate::config::current()).await.constrain(row, media) {
                Some(query) if query.exists().await? => {}
                _ => return Ok(None),
            }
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

/// Keeps one file in a single-file bucket: deletes `owner`'s other (live) media in `bucket`.
///
/// Serialized on the owner's row lock, with the deletes inside the locked transaction: of two
/// concurrent adds, the second entrant finds the first one's row gone and backs off, so exactly
/// one media is left, never none (the PHP twin's `BucketGuard::enforceSingleFile`).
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
    transaction(async || {
        if let Some(definition) = crate::buckets::definition_for(Some(&owner)).await {
            definition.exists(&owner.id.to_string(), true).await?;
        }
        if !Media::query()
            .filter(Media::id.eq(keep_id))
            .filter(Media::deleted_at.is_null())
            .exists()
            .await?
        {
            return Ok::<_, MediaError>(());
        }
        let others = Media::query()
            .filter(Media::model_type.eq(owner.kind.as_str()))
            .filter(Media::model_id.eq(owner.id.to_string()))
            .filter(Media::bucket_name.eq(bucket_name.as_str()))
            .filter(Media::id.ne(keep_id))
            .filter(Media::deleted_at.is_null())
            .get()
            .await?;
        for media in others {
            super::DeleteMedia::new().execute(&media).await?;
        }
        Ok(())
    })
    .await
}

/// The image driver: the container's `dyn ImageDriver`, else (also outside an application) the
/// built-in one.
pub(crate) async fn image_driver() -> std::sync::Arc<dyn ImageDriver> {
    match package_toolkit_for_rust_laravel::app::resolve::<dyn ImageDriver>().await {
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

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn outside_an_application_the_builtin_driver_is_used() {
        // `laravel::resolve` panics without an application; the toolkit's resolve errors instead.
        let driver = super::image_driver().await;
        assert_eq!(driver.name(), "image");
    }
}

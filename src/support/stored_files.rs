//! Which rows point at a stored file, and when a file may go: the PHP twin's `StoredFiles`.

use futures_util::StreamExt;
use laravel::db;

use crate::data::DirectUploadStatus;
use crate::error::MediaError;
use crate::models::{Media, MediaUpload};

/// Whether another row (trashed rows included) points at `disk:path`.
pub(crate) async fn is_referenced_by_others(disk: &str, path: &str, except: Option<i64>) -> Result<bool, MediaError> {
    let query = Media::query()
        .filter(Media::disk.eq(disk))
        .filter(Media::path.eq(path))
        .when_some(except, |query, id| query.filter(Media::id.ne(id)));
    Ok(query.exists().await?)
}

/// A path for `media`'s original on `disk` no other row uses: `{uuid}/{file_name}`, or a random
/// sub-directory when that is taken.
pub(crate) async fn free_path(media: &Media, disk: &str, preferred: Option<&str>) -> Result<String, MediaError> {
    let canonical = format!("{}{}", media.directory(), media.file_name);
    let mut candidates: Vec<String> = Vec::new();
    if let Some(preferred) = preferred.filter(|path| !path.is_empty()) {
        candidates.push(preferred.to_owned());
    }
    if !candidates.contains(&canonical) {
        candidates.push(canonical);
    }
    let except = (media.id > 0).then_some(media.id);
    for candidate in candidates {
        if !is_referenced_by_others(disk, &candidate, except).await? {
            return Ok(candidate);
        }
    }
    Ok(format!(
        "{}{}/{}",
        media.directory(),
        laravel::str::random(16).to_ascii_lowercase(),
        media.file_name
    ))
}

/// Deletes `disk:path` after the commit, unless a row still points at it.
pub(crate) async fn delete_after_commit(media: &Media, disk: &str, path: &str) -> Result<(), MediaError> {
    let media = media.clone();
    let disk = disk.to_owned();
    let path = path.to_owned();
    db::after_commit(async move || {
        release(&media, &disk, &path).await?;
        Ok(())
    })
    .await?;
    Ok(())
}

/// Deletes `files`, just written for `media`, should the transaction that saves its row roll the
/// row back: nothing would point at them any more (the PHP twin's `deleteAfterRollBack`).
/// Outside a transaction there is nothing to undo, and a commit keeps them.
///
/// The observer belongs to a savepoint on the media's own connection, released at once: its
/// outcome is the row's, whatever other connection's transaction encloses this call. The delete
/// runs in the background once that outcome is known; an unknown outcome, or a process that
/// exits first, leaves the files to `media:clean --orphans`.
pub(crate) async fn delete_after_rollback(media: &Media, files: Vec<(String, String)>) -> Result<(), MediaError> {
    if files.is_empty() || !db::in_transaction()? {
        return Ok(());
    }
    let observer = db::transaction(async |transaction| Ok(transaction.observe())).await?;
    let uuid = media.uuid;
    // Only while the application shuts down is the task refused: the sweep takes the files then.
    let _ = laravel::task::background(async move {
        if observer.wait().await == db::TransactionOutcome::RolledBack {
            Box::pin(release_rolled_back(uuid, files)).await?;
        }
        Ok(())
    });
    Ok(())
}

/// Deletes the files a rolled-back write left under media `uuid`, keeping each one a row stores
/// as its original or the row with that uuid records as a variant.
///
/// Locked like the writes that could reuse those paths: an adoption claims its ticket and a
/// replace locks its row before writing. So a retry either waits for this, or is seen here (its
/// ticket no longer pending, or its row recording the file) and keeps what it wrote.
async fn release_rolled_back(uuid: laravel::str::Uuid, files: Vec<(String, String)>) -> Result<(), MediaError> {
    crate::actions::shared::transaction(async || {
        let tickets = MediaUpload::query()
            .filter(MediaUpload::media_uuid.eq(uuid))
            .lock_for_update()
            .get()
            .await?;
        if tickets
            .iter()
            .any(|ticket| ticket.status != DirectUploadStatus::Pending)
        {
            return Ok(());
        }
        let row = Media::query()
            .filter(Media::uuid.eq(uuid))
            .lock_for_update()
            .first()
            .await?;
        for (disk, path) in &files {
            let recorded = row.as_ref().is_some_and(|media| {
                media.generated_variant_records().iter().any(|(name, record)| {
                    &record.disk == disk && media.variant_path(name).as_deref() == Some(path.as_str())
                })
            });
            if !recorded && !is_referenced_by_others(disk, path, None).await? {
                delete_quietly(disk, path).await;
            }
        }
        Ok(())
    })
    .await
}

/// Deletes the file unless referenced, skipping a file the media still records as a variant.
pub(crate) async fn release(media: &Media, disk: &str, path: &str) -> Result<bool, MediaError> {
    if is_referenced_by_others(disk, path, None).await? {
        return Ok(false);
    }
    let records_variant = media
        .generated_variant_records()
        .iter()
        .any(|(name, record)| record.disk == disk && media.variant_path(name).as_deref() == Some(path));
    if !records_variant {
        delete_quietly(disk, path).await;
    }
    Ok(true)
}

/// Deletes every generated variant file; returns the bytes they recorded.
pub(crate) async fn delete_variants(media: &Media) -> u64 {
    let mut freed = 0;
    for (name, record) in media.generated_variant_records() {
        if let Some(path) = media.variant_path(&name) {
            delete_quietly(&record.disk, &path).await;
        }
        freed += record.size.unwrap_or(0);
    }
    freed
}

/// Deletes the original unless another row shares it.
pub(crate) async fn delete_original_unless_shared(media: &Media) -> Result<(), MediaError> {
    let path = media.original_path();
    if !is_referenced_by_others(&media.disk, &path, Some(media.id)).await? {
        delete_quietly(&media.disk, &path).await;
    }
    Ok(())
}

/// Removes the media's now-empty directories.
pub(crate) async fn tidy_directories(media: &Media) -> Result<(), MediaError> {
    let mut disks: Vec<String> = vec![
        media.disk.clone(),
        media.variants_disk.clone().unwrap_or_else(|| media.disk.clone()),
    ];
    for (_, record) in media.generated_variant_records() {
        if !disks.contains(&record.disk) {
            disks.push(record.disk);
        }
    }
    disks.dedup();
    let uuid = media.uuid.to_string();
    let original = media.original_path();
    let mut candidates: Vec<(String, String)> = Vec::new();
    for disk in &disks {
        candidates.push((
            disk.clone(),
            media.variants_directory().trim_end_matches('/').to_owned(),
        ));
        if original.starts_with(&format!("{uuid}/")) {
            candidates.push((disk.clone(), uuid.clone()));
        }
    }
    if let Some((directory, _)) = original.rsplit_once('/') {
        candidates.push((media.disk.clone(), directory.to_owned()));
    }
    for (disk, directory) in candidates {
        tidy(&uuid, &disk, &directory).await?;
    }
    Ok(())
}

async fn tidy(uuid: &str, disk: &str, directory: &str) -> Result<(), MediaError> {
    if directory.is_empty() || directory == "." {
        return Ok(());
    }
    let Ok(storage) = laravel::storage::disk(disk) else {
        return Ok(());
    };
    if !storage.directory_exists(directory).await.unwrap_or(false) {
        return Ok(());
    }
    let mut remaining: Vec<String> = Vec::new();
    let mut entries = storage.all_files(directory);
    while let Some(entry) = entries.next().await {
        if let Ok(entry) = entry {
            remaining.push(entry);
        }
    }
    let own = directory.trim_matches('/').split('/').any(|segment| segment == uuid);
    if !remaining.is_empty() {
        if !own {
            return Ok(());
        }
        let referenced = Media::query()
            .filter(Media::disk.eq(disk))
            .filter(Media::path.is_in(remaining.clone()))
            .exists()
            .await?;
        if referenced {
            return Ok(());
        }
    }
    let _ = storage.delete_directory(directory).await;
    Ok(())
}

/// Deletes a file, ignoring a missing one.
pub(crate) async fn delete_quietly(disk: &str, path: &str) {
    if let Ok(storage) = laravel::storage::disk(disk) {
        let _ = storage.delete(path).await;
    }
}

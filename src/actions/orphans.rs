//! `SweepOrphanFiles` (Rust only): the files a rolled-back host transaction left behind.
//!
//! A file an add, a `replace` or an adoption stored inside a host transaction that later rolls
//! back is deleted once the rollback is known, as in the PHP twin, but from a background task
//! (Laravel Rust's transaction observers have no synchronous rollback hook). When the process
//! exits first, or the transaction's outcome is unknown, the file stays with no row recording it,
//! and this sweep removes it later.

use futures_util::StreamExt;
use laravel::str::Uuid;
use laravel::time::{Dates, ToSpan};

use crate::config;
use crate::data::{OrphanFile, OrphanFiles, OrphanSweep};
use crate::error::MediaError;
use crate::models::Media;
use crate::support::{storage, stored_files};

/// Finds, and unless it's a dry run deletes, files under the library's `{uuid}/` directories that
/// no media row (trashed ones included) records as its original, older than the sweep's age.
///
/// Conservative by design:
/// - only top-level directories named exactly like a media uuid are read, so other files on a
///   shared disk are never touched;
/// - a live media's `variants/` directory is left to `media:clean`'s variant pass;
/// - a file any row stores as its original (a shared, deduplicated file) stays;
/// - a file younger than the age, or whose age the disk can't tell, stays, so an add still inside
///   an open transaction is never taken for an orphan.
#[derive(Debug, Clone, Copy, Default)]
pub struct SweepOrphanFiles;

const MAX_AGE_MINUTES: u64 = 100 * 366 * 24 * 60;

impl SweepOrphanFiles {
    /// The action.
    pub fn new() -> Self {
        Self
    }

    /// Sweeps and returns the orphaned files.
    ///
    /// # Errors
    ///
    /// `DiskDoesNotExist` for a disk asked for that isn't configured; a failed query.
    pub async fn execute(&self, sweep: OrphanSweep) -> Result<OrphanFiles, MediaError> {
        let disks = if sweep.disks.is_empty() {
            library_disks().await?
        } else {
            for disk in &sweep.disks {
                storage::ensure_disk_exists(disk)?;
            }
            let mut disks = sweep.disks.clone();
            disks.sort();
            disks.dedup();
            disks
        };
        // A century at most: older than that, nothing on a disk qualifies anyway.
        let minutes = i64::try_from(sweep.older_than_minutes.min(MAX_AGE_MINUTES)).unwrap_or(0);
        let cutoff = laravel::now().minus(minutes.minutes()).timestamp().as_second();
        let cutoff = std::time::UNIX_EPOCH + std::time::Duration::from_secs(u64::try_from(cutoff).unwrap_or(0));
        let mut found = Vec::new();
        for disk in disks {
            let Ok(storage) = storage::disk(&disk) else {
                continue;
            };
            let mut directories = storage.directories("");
            let mut owned = Vec::new();
            while let Some(Ok(directory)) = directories.next().await {
                let name = directory.trim_matches('/').to_owned();
                if let Ok(uuid) = name.parse::<Uuid>()
                    && uuid.to_string() == name
                {
                    owned.push((uuid, name));
                }
            }
            for (uuid, directory) in owned {
                let orphans = sweep_directory(&storage, &disk, uuid, &directory, cutoff).await?;
                if orphans.is_empty() {
                    continue;
                }
                if !sweep.dry_run {
                    for path in &orphans {
                        stored_files::delete_quietly(&disk, path).await;
                    }
                    let mut left = storage.all_files(&directory);
                    if !matches!(left.next().await, Some(Ok(_))) {
                        let _ = storage.delete_directory(&directory).await;
                    }
                }
                found.extend(orphans.into_iter().map(|path| OrphanFile {
                    disk: disk.clone(),
                    path,
                }));
            }
        }
        Ok(OrphanFiles {
            files: found,
            dry_run: sweep.dry_run,
        })
    }
}

/// The configured disks, every disk a registered bucket names, and every disk a row uses.
async fn library_disks() -> Result<Vec<String>, MediaError> {
    let config = config::current();
    let mut disks = vec![config.disk.clone()];
    disks.extend(config.variants_disk.clone());
    disks.extend(crate::buckets::registry().await.bucket_disks());
    disks.extend(Media::query().pluck(Media::disk).await?);
    disks.extend(Media::query().pluck(Media::variants_disk).await?.into_iter().flatten());
    disks.sort();
    disks.dedup();
    Ok(disks)
}

/// The orphaned files in one `{uuid}/` directory.
async fn sweep_directory(
    storage: &laravel::storage::Disk,
    disk: &str,
    uuid: Uuid,
    directory: &str,
    cutoff: std::time::SystemTime,
) -> Result<Vec<String>, MediaError> {
    let owners = Media::query().filter(Media::uuid.eq(uuid)).get().await?;
    // A live media's own original (also when its `path` column is empty) and its variants stay.
    let originals: Vec<String> = owners
        .iter()
        .filter(|media| media.disk == disk)
        .map(Media::original_path)
        .collect();
    let variants = format!("{directory}/variants/");
    let mut candidates = Vec::new();
    let mut files = storage.all_files(directory);
    while let Some(Ok(path)) = files.next().await {
        if originals.contains(&path) || (!owners.is_empty() && path.starts_with(&variants)) {
            continue;
        }
        candidates.push(path);
    }
    let mut orphans = Vec::new();
    for path in candidates {
        let old = storage
            .last_modified(&path)
            .await
            .ok()
            .flatten()
            .is_some_and(|modified| modified <= cutoff);
        if old && !stored_files::is_referenced_by_others(disk, &path, None).await? {
            orphans.push(path);
        }
    }
    Ok(orphans)
}

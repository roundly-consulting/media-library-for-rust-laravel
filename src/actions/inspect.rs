//! Read-only inspection: storage usage and integrity.

use std::collections::BTreeSet;

use crate::config;
use crate::data::{Integrity, StorageUsage, UsageFilter};
use crate::error::MediaError;
use crate::models::Media;
use crate::support::{checksum, storage};

/// Measures the storage a set of media uses, each shared original counted once.
#[derive(Debug, Clone, Copy, Default)]
pub struct MeasureStorageUsage;

impl MeasureStorageUsage {
    /// The action.
    pub fn new() -> Self {
        Self
    }

    /// Measures the media `filter` selects.
    ///
    /// # Errors
    ///
    /// When a query fails.
    pub async fn execute(&self, filter: &UsageFilter) -> Result<StorageUsage, MediaError> {
        let mut usage = StorageUsage::default();
        let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
        let mut after = 0_i64;
        loop {
            let mut query = Media::query().filter(Media::id.gt(after));
            if let Some(owner) = &filter.owner {
                query = query
                    .filter(Media::model_type.eq(owner.kind.as_str()))
                    .filter(Media::model_id.eq(owner.id.to_string()));
            }
            if let Some(kind) = &filter.model_type {
                query = query.filter(Media::model_type.eq(kind.as_str()));
            }
            if let Some(disk) = &filter.disk {
                query = query.filter(Media::disk.eq(disk.as_str()));
            }
            if let Some(bucket) = &filter.bucket {
                query = query.filter(Media::bucket_name.eq(bucket.as_str()));
            }
            let chunk = query.order_by(Media::id).limit(1000).get().await?;
            let Some(last) = chunk.last() else {
                return Ok(usage);
            };
            after = last.id;
            for media in &chunk {
                let size = u64::try_from(media.size).unwrap_or(0);
                usage.referenced_original_bytes += size;
                let stored = match &media.path {
                    Some(path) => seen.insert((media.disk.clone(), path.clone())),
                    None => true,
                };
                if stored {
                    usage.original_bytes += size;
                }
                usage.variant_bytes += media.variants_size();
            }
        }
    }
}

/// Checks a media's original against its checksum baseline.
#[derive(Debug, Clone, Copy, Default)]
pub struct VerifyMedia;

impl VerifyMedia {
    /// The action.
    pub fn new() -> Self {
        Self
    }

    /// Verifies `media`'s original.
    ///
    /// # Errors
    ///
    /// `DiskDoesNotExist` for a disk the application no longer configures.
    pub async fn execute(&self, media: &Media) -> Result<Integrity, MediaError> {
        storage::ensure_disk_exists(&media.disk)?;
        let path = media.original_path();
        if !storage::exists(&media.disk, &path).await {
            return Ok(Integrity::Missing);
        }
        let Some(recorded) = media.checksum.as_deref().filter(|recorded| !recorded.is_empty()) else {
            return Ok(Integrity::Unchecked);
        };
        let algorithm = config::current().checksum_algorithm;
        if checksum::matches_stored(algorithm, recorded, &media.disk, &path).await {
            Ok(Integrity::Intact)
        } else {
            Ok(Integrity::Mismatched)
        }
    }
}

//! Attach, copy, move, replace, delete, drafts: the PHP twin's media lifecycle actions.

use laravel::db;
use laravel::model::update;
use laravel::time::Dates;
use package_toolkit_for_rust_laravel::reference::ModelRef;

use super::DispatchVariants;
use super::add_media::{self, insert};
use super::shared;
use super::variants::{ReconcileVariants, release_variants_after_commit};
use crate::buckets::{self, MediaBucket};
use crate::config;
use crate::data::{FileSource, GeneratedVariant, GeneratedVariants, MediaTarget};
use crate::error::MediaError;
use crate::events::{
    DraftMediaHasBeenBound, MediaHasBeenAdded, MediaHasBeenDeleted, MediaHasBeenMoved, MediaHasBeenReplaced,
    VariantsHaveBeenDeleted,
};
use crate::models::Media;
use crate::support::{checksum, file_names, storage, stored_files};

pub(crate) fn ensure_accepts_media(bucket: Option<&MediaBucket>, name: &str, media: &Media) -> Result<(), MediaError> {
    let dimensions = match (media.width, media.height) {
        (Some(width), Some(height)) => Some((
            u32::try_from(width).unwrap_or(u32::MAX),
            u32::try_from(height).unwrap_or(u32::MAX),
        )),
        _ => None,
    };
    MediaBucket::ensure_accepts(
        bucket,
        name,
        &config::current(),
        media.mime_type.as_deref(),
        u64::try_from(media.size).unwrap_or(0),
        dimensions,
    )
}

fn owner_columns(owner: Option<&ModelRef>) -> (Option<String>, Option<String>) {
    (
        owner.map(|owner| owner.kind.clone()),
        owner.map(|owner| owner.id.to_string()),
    )
}

fn not_found(media: &Media) -> MediaError {
    MediaError::FileDoesNotExist {
        path: media.original_path(),
        disk: Some(media.disk.clone()),
    }
}

/// Trashes a media (the PHP twin's soft delete): it leaves every read, and keeps its files so a
/// restore is lossless.
#[derive(Debug, Clone, Copy, Default)]
pub struct TrashMedia;

impl TrashMedia {
    /// The action.
    pub fn new() -> Self {
        Self
    }

    /// Trashes `media`; a trashed one stays as it is.
    ///
    /// # Errors
    ///
    /// When a query fails.
    pub async fn execute(&self, media: &Media) -> Result<Media, MediaError> {
        let now = laravel::now().timestamp();
        Media::query()
            .filter(Media::id.eq(media.id))
            .filter(Media::deleted_at.is_null())
            .update()
            .deleted_at(Some(now))
            .updated_at(Some(now))
            .await?;
        fresh(media).await
    }
}

/// Restores a trashed media.
#[derive(Debug, Clone, Copy, Default)]
pub struct RestoreMedia;

impl RestoreMedia {
    /// The action.
    pub fn new() -> Self {
        Self
    }

    /// Restores `media`; a live one stays as it is.
    ///
    /// # Errors
    ///
    /// When a query fails.
    pub async fn execute(&self, media: &Media) -> Result<Media, MediaError> {
        Media::query()
            .filter(Media::id.eq(media.id))
            .filter(!Media::deleted_at.is_null())
            .update()
            .deleted_at(None::<laravel::time::Timestamp>)
            .updated_at(Some(laravel::now().timestamp()))
            .await?;
        fresh(media).await
    }
}

async fn fresh(media: &Media) -> Result<Media, MediaError> {
    Media::query().find(media.id).await?.ok_or_else(|| not_found(media))
}

/// Deletes a media row for good (the PHP twin's `forceDelete()`) and, after the commit, every
/// file no other row shares.
#[derive(Debug, Clone, Copy, Default)]
pub struct DeleteMedia;

impl DeleteMedia {
    /// The action.
    pub fn new() -> Self {
        Self
    }

    /// Deletes `media` (trashed or not).
    ///
    /// # Errors
    ///
    /// When a query fails.
    pub async fn execute(&self, media: &Media) -> Result<(), MediaError> {
        Media::query().filter(Media::id.eq(media.id)).delete().await?;
        let deleted = media.clone();
        db::after_commit(async move || {
            let variants: Vec<String> = deleted
                .generated_variant_records()
                .into_iter()
                .map(|(name, _)| name)
                .collect();
            let freed = stored_files::delete_variants(&deleted).await;
            stored_files::delete_original_unless_shared(&deleted)
                .await
                .map_err(laravel::Error::from)?;
            stored_files::tidy_directories(&deleted)
                .await
                .map_err(laravel::Error::from)?;
            if !variants.is_empty() {
                VariantsHaveBeenDeleted {
                    media: deleted.clone(),
                    variants,
                    freed_bytes: freed,
                }
                .dispatch()
                .await?;
            }
            Ok(())
        })
        .await?;
        MediaHasBeenDeleted { media: media.clone() }.dispatch().await?;
        Ok(())
    }
}

/// Attaches an existing media to another owner (or as global media) as a new row sharing its
/// original file.
#[derive(Debug, Clone, Copy, Default)]
pub struct AttachMedia;

impl AttachMedia {
    /// The action.
    pub fn new() -> Self {
        Self
    }

    /// Attaches `source` to `target`.
    ///
    /// # Errors
    ///
    /// `MediaOwnerNotSaved`, `FileUnacceptableForBucket`, `FileDoesNotExist` when the source row
    /// changed underneath, or a database error.
    pub async fn execute(&self, source: &Media, target: &MediaTarget) -> Result<Media, MediaError> {
        let owner = target.owner.as_ref();
        buckets::ensure_saved_owner(owner, false).await?;
        let bucket = buckets::bucket_for(owner, &target.bucket).await;
        ensure_accepts_media(bucket.as_ref(), &target.bucket, source)?;
        let (model_type, model_id) = owner_columns(owner);
        let template = Media {
            uuid: laravel::str::uuid(),
            model_type,
            model_id,
            bucket_name: target.bucket.clone(),
            generated_variants: None,
            draft_token: None,
            draft_expires_at: None,
            order_column: Some(shared::next_order_column(owner, &target.bucket).await?),
            ..source.clone()
        };
        let media = shared::share_original_of(source, None, async move |path| insert(template, Some(path)).await)
            .await?
            .ok_or_else(|| not_found(source))?;
        if let Some(owner) = owner {
            shared::enforce_single_file(bucket.as_ref(), owner, &target.bucket, &media).await?;
        }
        MediaHasBeenAdded { media: media.clone() }.dispatch().await?;
        let variants = if media.is_image() {
            buckets::variants_for(&media).await
        } else {
            Vec::new()
        };
        DispatchVariants::new().execute(media, variants, None).await
    }
}

/// Copies a media to another owner, bucket or disk as a new row; the copy shares the original on
/// the same disk and gets its own file on another.
#[derive(Debug, Clone, Copy, Default)]
pub struct CopyMedia;

impl CopyMedia {
    /// The action.
    pub fn new() -> Self {
        Self
    }

    /// Copies `media` to `target`.
    ///
    /// # Errors
    ///
    /// `MediaOwnerNotSaved`, `DiskDoesNotExist`, `FileUnacceptableForBucket`, `FileDoesNotExist`,
    /// `FileCannotBeWritten`, or a database error.
    pub async fn execute(&self, media: &Media, target: &MediaTarget) -> Result<Media, MediaError> {
        let owner = target.owner.as_ref();
        buckets::ensure_saved_owner(owner, false).await?;
        let disk = target.disk.clone().unwrap_or_else(|| media.disk.clone());
        storage::ensure_disk_exists(&disk)?;
        let bucket = buckets::bucket_for(owner, &target.bucket).await;
        ensure_accepts_media(bucket.as_ref(), &target.bucket, media)?;
        let (model_type, model_id) = owner_columns(owner);
        let mut copy = Media {
            uuid: laravel::str::uuid(),
            model_type,
            model_id,
            bucket_name: target.bucket.clone(),
            disk: disk.clone(),
            variants_disk: if media.variants_disk.is_none() && disk != media.disk {
                Some(media.disk.clone())
            } else {
                media.variants_disk.clone()
            },
            draft_token: None,
            draft_expires_at: None,
            order_column: Some(shared::next_order_column(owner, &target.bucket).await?),
            ..media.clone()
        };
        let keep: Vec<String> = if copy.is_image() {
            buckets::variants_for(&copy)
                .await
                .into_iter()
                .map(|variant| variant.name)
                .collect()
        } else {
            Vec::new()
        };
        let mut records = GeneratedVariants::default();
        for (name, record) in media.generated_variant_records() {
            if !keep.contains(&name) {
                continue;
            }
            let from = format!("{}{}", media.variants_directory(), record.file_name);
            let to = format!("{}{}", copy.variants_directory(), record.file_name);
            if storage::copy(&record.disk, &from, &record.disk, &to).await.is_ok() {
                records.0.insert(name, record);
            }
        }
        copy.generated_variants = (!records.0.is_empty()).then_some(records);

        let copy = if disk == media.disk {
            let template = copy.clone();
            if let Some(copy) =
                shared::share_original_of(media, None, async move |path| insert(template, Some(path)).await).await?
            {
                copy
            } else {
                stored_files::delete_variants(&copy).await;
                return Err(not_found(media));
            }
        } else {
            let path = stored_files::free_path(&copy, &disk, Some(&media.original_path())).await?;
            storage::copy(&media.disk, &media.original_path(), &disk, &path).await?;
            insert(copy, Some(path)).await?
        };
        if let Some(owner) = owner {
            shared::enforce_single_file(bucket.as_ref(), owner, &target.bucket, &copy).await?;
        }
        MediaHasBeenAdded { media: copy.clone() }.dispatch().await?;
        ReconcileVariants::new().execute(copy).await
    }
}

/// Moves a media to another owner, bucket or disk, keeping its row.
#[derive(Debug, Clone, Copy, Default)]
pub struct MoveMedia;

impl MoveMedia {
    /// The action.
    pub fn new() -> Self {
        Self
    }

    /// Moves `media` to `target`; with `keep_owner`, only its disk changes.
    ///
    /// # Errors
    ///
    /// `MediaOwnerNotSaved`, `DiskDoesNotExist`, `FileUnacceptableForBucket`, `FileDoesNotExist`,
    /// `FileCannotBeWritten`, or a database error.
    pub async fn execute(&self, media: &Media, target: &MediaTarget, keep_owner: bool) -> Result<Media, MediaError> {
        let mut media = media.clone();
        let owner = target.owner.as_ref();
        let target_disk = target.disk.clone().unwrap_or_else(|| media.disk.clone());
        storage::ensure_disk_exists(&target_disk)?;
        let (model_type, model_id) = owner_columns(owner);
        let rehomed = !keep_owner
            && (media.bucket_name != target.bucket || media.model_type != model_type || media.model_id != model_id);
        let bucket = if rehomed {
            buckets::ensure_saved_owner(owner, false).await?;
            let bucket = buckets::bucket_for(owner, &target.bucket).await;
            ensure_accepts_media(bucket.as_ref(), &target.bucket, &media)?;
            bucket
        } else {
            None
        };
        let source_disk = media.disk.clone();
        let mut target_path = media.original_path();
        let mut cleanup: Vec<(String, String)> = Vec::new();
        let mut records = media.generated_variants.clone().unwrap_or_default();
        if target_disk != source_disk {
            target_path = stored_files::free_path(&media, &target_disk, Some(&media.original_path())).await?;
            let mut written: Vec<String> = Vec::new();
            let relocated: Result<(), MediaError> = async {
                storage::copy(&source_disk, &media.original_path(), &target_disk, &target_path).await?;
                written.push(target_path.clone());
                if !stored_files::is_referenced_by_others(&source_disk, &media.original_path(), Some(media.id)).await? {
                    cleanup.push((source_disk.clone(), media.original_path()));
                }
                if media.variants_disk.is_none() {
                    for (name, record) in media.generated_variant_records() {
                        if record.disk != source_disk {
                            continue;
                        }
                        let path = format!("{}{}", media.variants_directory(), record.file_name);
                        if storage::exists(&source_disk, &path).await {
                            storage::copy(&source_disk, &path, &target_disk, &path).await?;
                            written.push(path.clone());
                            cleanup.push((source_disk.clone(), path));
                        }
                        records.0.insert(
                            name,
                            GeneratedVariant {
                                disk: target_disk.clone(),
                                ..record
                            },
                        );
                    }
                }
                Ok(())
            }
            .await;
            if let Err(error) = relocated {
                for path in written {
                    stored_files::delete_quietly(&target_disk, &path).await;
                }
                return Err(error);
            }
        }
        let (model_type, model_id, bucket_name) = if rehomed {
            (model_type, model_id, target.bucket.clone())
        } else {
            (
                media.model_type.clone(),
                media.model_id.clone(),
                media.bucket_name.clone(),
            )
        };
        let (draft_token, draft_expires_at) = if rehomed {
            (None, None)
        } else {
            (media.draft_token.clone(), media.draft_expires_at)
        };
        let has_records = !records.0.is_empty();
        update!(media {
            model_type,
            model_id,
            bucket_name,
            draft_token,
            draft_expires_at,
            disk: target_disk,
            path: Some(target_path),
            generated_variants: has_records.then_some(records),
        })
        .await?;
        for (disk, path) in cleanup {
            stored_files::delete_after_commit(&media, &disk, &path).await?;
        }
        if rehomed {
            if let Some(owner) = owner {
                shared::enforce_single_file(bucket.as_ref(), owner, &target.bucket, &media).await?;
            }
            media = ReconcileVariants::new().execute(media).await?;
        }
        MediaHasBeenMoved { media: media.clone() }.dispatch().await?;
        Ok(media)
    }
}

/// Moves a media's variant files to another disk.
#[derive(Debug, Clone, Copy, Default)]
pub struct MoveMediaVariants;

impl MoveMediaVariants {
    /// The action.
    pub fn new() -> Self {
        Self
    }

    /// Moves every variant of `media` to `disk`.
    ///
    /// # Errors
    ///
    /// `DiskDoesNotExist`, `FileCannotBeWritten`, or a database error.
    pub async fn execute(&self, media: &Media, disk: &str) -> Result<Media, MediaError> {
        storage::ensure_disk_exists(disk)?;
        let mut media = media.clone();
        let mut records = media.generated_variants.clone().unwrap_or_default();
        let mut sources = Vec::new();
        let mut written: Vec<String> = Vec::new();
        for (name, record) in media.generated_variant_records() {
            if record.disk == disk {
                continue;
            }
            let path = format!("{}{}", media.variants_directory(), record.file_name);
            if storage::exists(&record.disk, &path).await {
                if let Err(error) = storage::copy(&record.disk, &path, disk, &path).await {
                    for path in written {
                        stored_files::delete_quietly(disk, &path).await;
                    }
                    return Err(error);
                }
                written.push(path.clone());
                sources.push((record.disk.clone(), path));
            }
            records.0.insert(
                name,
                GeneratedVariant {
                    disk: disk.to_owned(),
                    ..record
                },
            );
        }
        let variants_disk = (disk != media.disk).then(|| disk.to_owned());
        let has_records = !records.0.is_empty();
        update!(media {
            variants_disk,
            generated_variants: has_records.then_some(records),
        })
        .await?;
        for (source, path) in sources {
            stored_files::delete_after_commit(&media, &source, &path).await?;
        }
        MediaHasBeenMoved { media: media.clone() }.dispatch().await?;
        Ok(media)
    }
}

/// Replaces a media's file, keeping its row, uuid and owner; its variants are regenerated.
#[derive(Debug, Clone, Copy, Default)]
pub struct ReplaceMedia;

impl ReplaceMedia {
    /// The action.
    pub fn new() -> Self {
        Self
    }

    /// Replaces `media`'s file with `source`.
    #[allow(clippy::too_many_lines)] // one locked transaction, as in the PHP twin
    ///
    /// # Errors
    ///
    /// `FileDoesNotExist`, `InvalidBase64Data`, `Remote(..)`, `FileUnacceptableForBucket`,
    /// `FileCannotBeWritten`, or a database error.
    pub async fn execute(&self, media: &Media, source: &FileSource) -> Result<Media, MediaError> {
        let config = config::current();
        let file = add_media::load(&config, source).await?;
        let owner = media.owner();
        let bucket = buckets::bucket_for(owner.as_ref(), &media.bucket_name).await;
        let dimensions = shared::dimensions(&config, &file.bytes, file.mime_type.as_deref()).await;
        MediaBucket::ensure_accepts(
            bucket.as_ref(),
            &media.bucket_name,
            &config,
            file.mime_type.as_deref(),
            file.bytes.len() as u64,
            dimensions,
        )?;
        let new_checksum = checksum::digest(config.checksum_algorithm, &file.bytes);
        let placeholders = shared::placeholders_for(&config, &file.bytes, file.mime_type.as_deref()).await;
        let file_name = renamed_for(&media.file_name, file_names::extension_of(&file.file_name).as_deref());

        let id = media.id;
        // The bytes this replace writes, so a failed transaction can take them back with the row.
        let written: std::sync::Mutex<Option<(String, String)>> = std::sync::Mutex::new(None);
        let replaced = shared::transaction(async || {
            let Some(mut locked) = Media::query()
                .filter(Media::id.eq(id))
                .lock_for_update()
                .first()
                .await?
            else {
                return Err(not_found(media));
            };
            let old_disk = locked.disk.clone();
            let old_path = locked.original_path();
            let old_shared = stored_files::is_referenced_by_others(&old_disk, &old_path, Some(id)).await?;
            // The old variants go once this commits: a rollback restores their records.
            release_variants_after_commit(locked.clone(), locked.generated_variant_records()).await?;
            let mut candidate = Media {
                mime_type: file.mime_type.clone(),
                extension: file_names::extension_of(&file_name),
                file_name: file_name.clone(),
                size: i64::try_from(file.bytes.len()).unwrap_or(i64::MAX),
                checksum: Some(new_checksum.clone()),
                width: dimensions.map(|(width, _)| i64::from(width)),
                height: dimensions.map(|(_, height)| i64::from(height)),
                placeholders: placeholders.clone(),
                generated_variants: None,
                ..locked.clone()
            };
            let mut path = None;
            if let Some(canonical) = shared::dedup_canonical(&config, &candidate).await? {
                let mut pinned = canonical.clone();
                if Media::query()
                    .filter(Media::id.eq(canonical.id))
                    .lock_for_update()
                    .first()
                    .await?
                    .is_some_and(|row| row.checksum == canonical.checksum && row.disk == canonical.disk)
                {
                    shared::pin(&mut pinned).await?;
                    path = Some(pinned.original_path());
                }
            }
            let path = if let Some(path) = path {
                path
            } else {
                // Never over the old bytes: a rollback (this one or the host's) must find them
                // where the restored row points. The old file goes after the commit.
                candidate.path = None;
                let mut target = stored_files::free_path(&candidate, &candidate.disk, None).await?;
                if candidate.disk == old_disk && target == old_path {
                    target = format!(
                        "{}{}/{}",
                        candidate.directory(),
                        laravel::str::random(16).to_ascii_lowercase(),
                        candidate.file_name
                    );
                }
                storage::write(&candidate.disk, &target, file.bytes.clone()).await?;
                if let Ok(mut written) = written.lock() {
                    *written = Some((candidate.disk.clone(), target.clone()));
                }
                // A host's rollback restores the old row: the new bytes go then.
                stored_files::delete_after_rollback(&candidate, vec![(candidate.disk.clone(), target.clone())]).await?;
                target
            };
            update!(locked {
                mime_type: candidate.mime_type,
                extension: candidate.extension,
                file_name: candidate.file_name,
                size: candidate.size,
                checksum: candidate.checksum,
                width: candidate.width,
                height: candidate.height,
                placeholders: candidate.placeholders,
                generated_variants: None::<GeneratedVariants>,
                path: Some(path),
            })
            .await?;
            if !old_shared && (old_disk != locked.disk || old_path != locked.original_path()) {
                stored_files::delete_after_commit(&locked, &old_disk, &old_path).await?;
            }
            Ok(locked)
        })
        .await;
        let mut replaced = match replaced {
            Ok(replaced) => replaced,
            Err(error) => {
                let written = written.lock().ok().and_then(|mut written| written.take());
                if let Some((disk, path)) = written
                    && !stored_files::is_referenced_by_others(&disk, &path, None)
                        .await
                        .unwrap_or(true)
                {
                    stored_files::delete_quietly(&disk, &path).await;
                }
                return Err(error);
            }
        };
        let variants = if replaced.is_image() {
            buckets::variants_for(&replaced).await
        } else {
            Vec::new()
        };
        replaced = DispatchVariants::new().execute(replaced, variants, None).await?;
        MediaHasBeenReplaced {
            media: replaced.clone(),
        }
        .dispatch()
        .await?;
        Ok(replaced)
    }
}

fn renamed_for(file_name: &str, extension: Option<&str>) -> String {
    let current = file_names::extension_of(file_name);
    let Some(extension) = extension else {
        return file_name.to_owned();
    };
    if current.as_deref() == Some(extension) {
        return file_name.to_owned();
    }
    let stem = match &current {
        Some(current) => &file_name[..file_name.len() - current.len() - 1],
        None => file_name,
    };
    file_names::sanitize(&format!("{stem}.{extension}"))
}

/// Binds a draft (an unbound upload) to its owner and bucket by its bearer token.
#[derive(Debug, Clone, Copy, Default)]
pub struct BindDraftMedia;

impl BindDraftMedia {
    /// The action.
    pub fn new() -> Self {
        Self
    }

    /// Binds the draft `token` to `owner`'s `bucket`.
    ///
    /// # Errors
    ///
    /// `MediaOwnerNotSaved`, `DraftMediaNotFound`, `DraftMediaExpired`,
    /// `FileUnacceptableForBucket`, `FileCannotBeWritten`, or a database error.
    // The claim, the re-homing and the sweep in the PHP twin's order.
    #[allow(clippy::too_many_lines)]
    pub async fn execute(&self, token: &str, owner: &ModelRef, bucket_name: &str) -> Result<Media, MediaError> {
        buckets::ensure_saved_owner(Some(owner), false).await?;
        let not_found = || MediaError::DraftMediaNotFound {
            token: token.to_owned(),
        };
        let Some(draft) = Media::query()
            .filter(Media::draft_token.eq(token))
            .filter(Media::deleted_at.is_null())
            .first()
            .await?
        else {
            return Err(not_found());
        };
        if draft.draft_expires_at.is_some_and(|expires| expires.is_past()) {
            return Err(MediaError::DraftMediaExpired {
                token: token.to_owned(),
            });
        }
        let bucket = buckets::bucket_for(Some(owner), bucket_name).await;
        ensure_accepts_media(bucket.as_ref(), bucket_name, &draft)?;
        let config = config::current();
        let owner_ref = owner.clone();
        let token_owned = token.to_owned();
        let bucket_owned = bucket.clone();
        let bucket_label = bucket_name.to_owned();
        let (media, cleanup, dropped) = shared::transaction(async || {
            let claimed = Media::query()
                .filter(Media::id.eq(draft.id))
                .filter(Media::draft_token.eq(token_owned.as_str()))
                .update()
                .draft_token(None::<String>)
                .updated_at(draft.updated_at)
                .await?;
            if claimed == 0 {
                return Err(MediaError::DraftMediaNotFound {
                    token: token_owned.clone(),
                });
            }
            let mut media = draft.clone();
            let mut cleanup = Vec::new();
            let mut dropped = Vec::new();
            let (mut disk, mut path, mut visibility, mut variants_disk, mut records) = (
                media.disk.clone(),
                media.original_path(),
                media.visibility,
                media.variants_disk.clone(),
                media.generated_variants.clone(),
            );
            if let Some(bucket) = &bucket_owned {
                let target_disk = bucket.disk().map_or_else(|| media.disk.clone(), str::to_owned);
                let target_visibility = bucket.visibility().unwrap_or(media.visibility);
                let target_variants = shared::resolve_variants_disk(&config, None, Some(bucket), &target_disk);
                let target_variants = (target_variants != target_disk).then_some(target_variants);
                if target_disk != media.disk
                    || target_visibility != media.visibility
                    || target_variants != media.variants_disk
                {
                    storage::ensure_disk_exists(&target_disk)?;
                    if target_disk != media.disk {
                        let shared_original =
                            stored_files::is_referenced_by_others(&media.disk, &media.original_path(), Some(media.id))
                                .await?;
                        let new_path =
                            stored_files::free_path(&media, &target_disk, Some(&media.original_path())).await?;
                        storage::copy(&media.disk, &media.original_path(), &target_disk, &new_path).await?;
                        if !shared_original {
                            cleanup.push((media.disk.clone(), media.original_path()));
                        }
                        disk = target_disk;
                        path = new_path;
                    }
                    visibility = target_visibility;
                    dropped = media.generated_variant_records();
                    records = None;
                    variants_disk = target_variants;
                }
            }
            let (model_type, model_id) = owner_columns(Some(&owner_ref));
            update!(media {
                model_type,
                model_id,
                bucket_name: bucket_label.clone(),
                draft_token: None::<String>,
                draft_expires_at: None::<laravel::time::Timestamp>,
                disk,
                path: Some(path),
                visibility,
                variants_disk,
                generated_variants: records,
            })
            .await?;
            Ok::<_, MediaError>((media, cleanup, dropped))
        })
        .await?;
        for (disk, path) in cleanup {
            stored_files::delete_after_commit(&media, &disk, &path).await?;
        }
        release_variants_after_commit(media.clone(), dropped).await?;
        shared::enforce_single_file(bucket.as_ref(), owner, bucket_name, &media).await?;
        DraftMediaHasBeenBound { media: media.clone() }.dispatch().await?;
        ReconcileVariants::new().execute(media).await
    }
}

/// Deletes expired unbound drafts with their files.
#[derive(Debug, Clone, Copy, Default)]
pub struct PruneDrafts;

impl PruneDrafts {
    /// The action.
    pub fn new() -> Self {
        Self
    }

    /// Prunes and returns how many drafts it deleted.
    ///
    /// # Errors
    ///
    /// When a query fails.
    pub async fn execute(&self) -> Result<u64, MediaError> {
        let now = laravel::now().timestamp();
        let mut pruned = 0;
        loop {
            let batch = Media::query()
                .filter(!Media::draft_token.is_null())
                .filter(Media::model_type.is_null())
                .filter(Media::draft_expires_at.lt(now))
                .filter(Media::deleted_at.is_null())
                .order_by(Media::id)
                .limit(200)
                .get()
                .await?;
            if batch.is_empty() {
                return Ok(pruned);
            }
            for media in &batch {
                DeleteMedia::new().execute(media).await?;
                pruned += 1;
            }
        }
    }
}

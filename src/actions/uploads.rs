//! Direct uploads: the client sends the bytes straight to the disk through a presigned URL, and
//! adoption turns the object into a media row. The PHP twin's `IssueDirectUploadAction`,
//! `AdoptDirectUploadAction`, `AbortDirectUploadAction` and `PruneDirectUploadsAction`.
//! Single `PUT` only: see the port's owner questions for POST policies and multipart.

use std::collections::BTreeMap;

use futures_util::StreamExt;
use laravel::model::create;
use laravel::time::{Dates, ToSpan};
use package_toolkit_for_rust_laravel::reference::ModelRef;
use package_toolkit_for_rust_laravel::ulid;
use subtle::ConstantTimeEq;

use super::add_media::{self, AddMedia};
use crate::buckets::{self, MediaBucket};
use crate::config::{self, ChecksumAlgorithm};
use crate::data::{self, Adoption, DirectUpload, DirectUploadMethod, DirectUploadStatus};
use crate::error::{BucketRejection, IncompleteReason, MediaError, TargetMismatch};
use crate::events::{DirectUploadHasBeenAdopted, DirectUploadHasBeenRejected};
use crate::models::{Media, MediaUpload};
use crate::support::{checksum, storage, stored_files};

/// Minutes after which an `adopting` claim counts as abandoned.
const CLAIM_MINUTES: i64 = 10;

fn digest(secret: &str) -> String {
    checksum::digest(ChecksumAlgorithm::Sha256, secret.as_bytes())
}

/// The ticket a bearer token names, compared in constant time. With direct uploads off, no
/// ticket is found: the switch stops every ticket operation, as in the PHP twin.
async fn find(token: &str) -> Result<MediaUpload, MediaError> {
    if !config::current().direct_uploads_enabled {
        return Err(MediaError::DirectUploadsDisabled);
    }
    let Some((id, secret)) = token.split_once('.') else {
        return Err(MediaError::DirectUploadNotFound);
    };
    // One spelling per case at most, as before 0.2: a mixed-case id names no ticket.
    let Some(id) = ulid::parse_one_case(id) else {
        return Err(MediaError::DirectUploadNotFound);
    };
    if secret.is_empty() {
        return Err(MediaError::DirectUploadNotFound);
    }
    let Some(upload) = MediaUpload::query().find(id).await? else {
        return Err(MediaError::DirectUploadNotFound);
    };
    if bool::from(upload.token_hash.as_bytes().ct_eq(digest(secret).as_bytes())) {
        Ok(upload)
    } else {
        Err(MediaError::DirectUploadNotFound)
    }
}

async fn transition(
    upload: &MediaUpload,
    from: DirectUploadStatus,
    to: DirectUploadStatus,
    media_id: Option<i64>,
    failure_reason: Option<String>,
) -> Result<bool, MediaError> {
    let mut query = MediaUpload::query()
        .filter(MediaUpload::id.eq(upload.id))
        .filter(MediaUpload::status.eq(from))
        .update()
        .status(to)
        .failure_reason(failure_reason);
    if let Some(id) = media_id {
        query = query.media_id(Some(id));
    }
    if to == DirectUploadStatus::Pending {
        query = query.claimed_at(None::<laravel::time::Timestamp>);
    }
    Ok(query.await? == 1)
}

async fn discard_object(upload: &MediaUpload) {
    if !stored_files::is_referenced_by_others(&upload.disk, &upload.path, None)
        .await
        .unwrap_or(true)
    {
        stored_files::delete_quietly(&upload.disk, &upload.path).await;
    }
}

/// Issues a presigned single-`PUT` upload ticket.
#[derive(Debug, Clone, Copy, Default)]
pub struct IssueDirectUpload;

impl IssueDirectUpload {
    /// The action.
    pub fn new() -> Self {
        Self
    }

    /// Issues a ticket for `input`.
    ///
    /// # Errors
    ///
    /// `DirectUploadsDisabled`, `MediaOwnerNotSaved`, `FileUnacceptableForBucket` (too large),
    /// `TooManyPendingDirectUploads`, `DiskDoesNotExist`, `DirectUploadsNotSupported` when the disk
    /// can't sign upload URLs, or a database error.
    // One ticket's checks and insert, in the PHP twin's order.
    #[allow(clippy::too_many_lines)]
    pub async fn execute(&self, input: data::IssueDirectUpload) -> Result<DirectUpload, MediaError> {
        let config = config::current();
        if !config.direct_uploads_enabled {
            return Err(MediaError::DirectUploadsDisabled);
        }
        // A draft only borrows its owner's bucket definition; the ticket names no owner.
        if !input.draft {
            buckets::ensure_saved_owner(input.owner.as_ref(), false).await?;
        } else if let Some(owner) = &input.owner {
            buckets::known_owner(owner).await?;
        }
        let bucket = buckets::bucket_for(input.owner.as_ref(), &input.bucket).await;
        let owner = if input.draft { None } else { input.owner.clone() };
        if let Some(cap) = MediaBucket::max_file_size_for(bucket.as_ref(), &config)
            && input.size > cap
        {
            return Err(MediaError::FileUnacceptableForBucket {
                rejection: BucketRejection::TooLarge {
                    bucket: input.bucket.clone(),
                    size: input.size,
                    max_bytes: cap,
                },
            });
        }
        if let Some(declared) = &input.mime_type {
            let accepted = MediaBucket::accepted_mime_types(bucket.as_ref(), &config);
            if !accepted.is_empty() && !accepted.contains(declared) {
                return Err(MediaError::FileUnacceptableForBucket {
                    rejection: BucketRejection::MimeType {
                        bucket: input.bucket.clone(),
                        mime_type: declared.clone(),
                    },
                });
            }
        }
        ensure_quota(
            owner.as_ref(),
            input.actor.as_ref(),
            config.direct_uploads_max_pending_per_owner.get(),
        )
        .await?;
        let disk = super::shared::resolve_disk(&config, None, bucket.as_ref());
        storage::ensure_disk_exists(&disk)?;
        let staging = config
            .direct_uploads_staging_disk
            .clone()
            .unwrap_or_else(|| disk.clone());
        let staging_disk = storage::disk(&staging)?;
        let visibility = super::shared::resolve_visibility(&config, input.visibility, bucket.as_ref());

        let id = laravel::str::ulid();
        let secret = laravel::str::random(48);
        let expires_at = laravel::now()
            .plus(config.direct_uploads_ttl.get().minutes())
            .timestamp()
            .round(laravel::time::Unit::Second)
            .map_err(laravel::Error::from)?;
        let path = format!("{}{id}", config.staging_prefix());
        let signed = staging_disk
            .temporary_upload_url(&path, expires_at)
            .await
            .map_err(|_| MediaError::DirectUploadsNotSupported {
                disk: staging.clone(),
                what: "sign upload URLs".to_owned(),
            })?;
        let mut headers = BTreeMap::new();
        for (name, value) in &signed.headers {
            if !name.as_str().eq_ignore_ascii_case("host")
                && let Ok(value) = value.to_str()
            {
                headers.insert(name.as_str().to_owned(), value.to_owned());
            }
        }
        let media_uuid = laravel::str::uuid();
        let mut options = serde_json::Map::new();
        options.insert("method".to_owned(), "put".into());
        options.insert("media_disk".to_owned(), disk.clone().into());
        if let Some(name) = &input.name {
            options.insert("name".to_owned(), name.clone().into());
        }
        if let Some(properties) = &input.custom_properties {
            options.insert("custom_properties".to_owned(), properties.clone());
        }
        let size = i64::try_from(input.size).unwrap_or(i64::MAX);
        create!(MediaUpload {
            id,
            token_hash: digest(&secret),
            media_uuid,
            disk: staging,
            path: path.clone(),
            in_place: false,
            bucket_name: input.bucket.clone(),
            model_type: owner.as_ref().map(|owner| owner.kind.clone()),
            model_id: owner.as_ref().map(|owner| owner.id.to_string()),
            draft: input.draft,
            actor_type: input.actor.as_ref().map(|actor| actor.kind.clone()),
            actor_id: input.actor.as_ref().map(|actor| actor.id.to_string()),
            file_name: truncate_chars(&input.file_name, 255),
            declared_size: Some(size),
            declared_mime: input.mime_type.clone(),
            declared_checksum: input.checksum.clone(),
            max_size: size,
            visibility,
            options: Some(serde_json::Value::Object(options)),
            status: DirectUploadStatus::Pending,
            expires_at,
        })
        .await?;
        Ok(DirectUpload {
            token: format!("{id}.{secret}"),
            method: DirectUploadMethod::Put,
            url: signed.url,
            headers,
            key: path,
            max_size: input.size,
            size_enforced_by_signature: false,
            expires_at,
            media_uuid: media_uuid.to_string(),
        })
    }
}

fn truncate_chars(value: &str, max: usize) -> String {
    value.chars().take(max).collect()
}

async fn ensure_quota(owner: Option<&ModelRef>, actor: Option<&ModelRef>, max: i64) -> Result<(), MediaError> {
    let (holder, by_owner) = match (owner, actor) {
        (Some(owner), _) => (owner, true),
        (None, Some(actor)) => (actor, false),
        (None, None) => return Ok(()),
    };
    let query = MediaUpload::query()
        .filter(MediaUpload::status.eq(DirectUploadStatus::Pending))
        .filter(MediaUpload::expires_at.gt(laravel::now().timestamp()));
    let query = if by_owner {
        query
            .filter(MediaUpload::model_type.eq(holder.kind.as_str()))
            .filter(MediaUpload::model_id.eq(holder.id.to_string()))
    } else {
        query
            .filter(MediaUpload::actor_type.eq(holder.kind.as_str()))
            .filter(MediaUpload::actor_id.eq(holder.id.to_string()))
    };
    let pending = query.count().await?;
    let limit = u64::try_from(max).unwrap_or(u64::MAX);
    if pending >= limit {
        return Err(MediaError::TooManyPendingDirectUploads { limit });
    }
    Ok(())
}

/// Adopts an uploaded object into a media row. Idempotent: adopting an adopted ticket again
/// returns its media.
#[derive(Debug, Clone, Copy, Default)]
pub struct AdoptDirectUpload;

impl AdoptDirectUpload {
    /// The action.
    pub fn new() -> Self {
        Self
    }

    /// Adopts the ticket `token`.
    ///
    /// # Errors
    ///
    /// `DirectUploadNotFound`, `DirectUploadActorMismatch`, `DirectUploadTargetMismatch`,
    /// `DirectUploadExpired`, `DirectUploadIncomplete`, `FileUnacceptableForBucket` (the ticket is
    /// then rejected), or the errors of adding a file.
    // The claim, the checks and the adoption under one lock, in the PHP twin's order.
    #[allow(clippy::too_many_lines)]
    pub async fn execute(&self, token: &str, adoption: &Adoption) -> Result<Media, MediaError> {
        let upload = find(token).await?;
        if let Some(kind) = &upload.actor_type {
            let matches = adoption.actor.as_ref().is_some_and(|actor| {
                &actor.kind == kind && upload.actor_id.as_deref() == Some(actor.id.to_string().as_str())
            });
            if !matches {
                return Err(MediaError::DirectUploadActorMismatch);
            }
        }
        if let Some(expected) = &adoption.expected_owner
            && (upload.model_type.as_deref() != Some(expected.kind.as_str())
                || upload.model_id.as_deref() != Some(expected.id.to_string().as_str()))
        {
            return Err(MediaError::DirectUploadTargetMismatch {
                mismatched: TargetMismatch::Owner,
            });
        }
        if adoption
            .expected_bucket
            .as_ref()
            .is_some_and(|bucket| bucket != &upload.bucket_name)
        {
            return Err(MediaError::DirectUploadTargetMismatch {
                mismatched: TargetMismatch::Bucket,
            });
        }
        if upload.status == DirectUploadStatus::Adopted {
            return adopted(&upload).await;
        }
        if upload.status == DirectUploadStatus::Expired
            || (upload.status == DirectUploadStatus::Pending && upload.expires_at.is_past())
        {
            return Err(MediaError::DirectUploadExpired);
        }
        if !matches!(
            upload.status,
            DirectUploadStatus::Pending | DirectUploadStatus::Adopting
        ) {
            return Err(MediaError::DirectUploadNotFound);
        }
        if !claim(&upload).await? {
            let Some(fresh) = MediaUpload::query().find(upload.id).await? else {
                return Err(MediaError::DirectUploadNotFound);
            };
            return match fresh.status {
                DirectUploadStatus::Adopted => adopted(&fresh).await,
                DirectUploadStatus::Adopting => Err(MediaError::DirectUploadIncomplete {
                    reason: IncompleteReason::Claimed,
                }),
                DirectUploadStatus::Pending | DirectUploadStatus::Expired => Err(MediaError::DirectUploadExpired),
                _ => Err(MediaError::DirectUploadNotFound),
            };
        }
        // One unit, as in the PHP twin: should anything fail once the row is saved (a single-file
        // sweep, a listener, a variant dispatch), the row goes and the ticket can be adopted again.
        let adopted = Box::pin(super::shared::transaction(async || {
            let media = Box::pin(adopt(&upload)).await?;
            transition(
                &upload,
                DirectUploadStatus::Adopting,
                DirectUploadStatus::Adopted,
                Some(media.id),
                None,
            )
            .await?;
            Ok(media)
        }))
        .await;
        match adopted {
            Ok(media) => {
                let deduplicated = media.path.as_deref() != Some(upload.path.as_str())
                    && stored_files::is_referenced_by_others(&media.disk, &media.original_path(), Some(media.id))
                        .await?;
                // After the commit: should a host transaction roll the adoption back, the ticket
                // is pending again and must still find its object.
                stored_files::delete_after_commit(&media, &upload.disk, &upload.path).await?;
                DirectUploadHasBeenAdopted {
                    media: media.clone(),
                    upload,
                    deduplicated,
                }
                .dispatch()
                .await?;
                Ok(media)
            }
            Err(MediaError::FileUnacceptableForBucket { rejection }) => {
                discard_unadopted(&upload).await?;
                let refused = MediaError::FileUnacceptableForBucket { rejection };
                let reason = refused.to_string();
                transition(
                    &upload,
                    DirectUploadStatus::Adopting,
                    DirectUploadStatus::Rejected,
                    None,
                    Some(reason.clone()),
                )
                .await?;
                discard_object(&upload).await;
                DirectUploadHasBeenRejected { upload, reason }.dispatch().await?;
                Err(refused)
            }
            Err(error) => {
                discard_unadopted(&upload).await?;
                transition(
                    &upload,
                    DirectUploadStatus::Adopting,
                    DirectUploadStatus::Pending,
                    None,
                    None,
                )
                .await?;
                Err(error)
            }
        }
    }
}

/// Deletes what a failed adoption wrote under `{media_uuid}/` (the original and any variant):
/// its transaction took the row back, so no media row points there. Kept when a row with that
/// uuid exists after all.
async fn discard_unadopted(upload: &MediaUpload) -> Result<(), MediaError> {
    if Media::query()
        .filter(Media::uuid.eq(upload.media_uuid))
        .exists()
        .await?
    {
        return Ok(());
    }
    let config = config::current();
    let owner = match (&upload.model_type, &upload.model_id) {
        (Some(kind), Some(id)) => Some(ModelRef::new(kind.clone(), crate::models::media::owner_key(id))),
        _ => None,
    };
    let bucket = buckets::bucket_for(owner.as_ref(), &upload.bucket_name).await;
    let explicit = upload
        .option("media_disk")
        .and_then(|value| value.as_str().map(str::to_owned));
    let disk = super::shared::resolve_disk(&config, explicit.as_deref(), bucket.as_ref());
    let variants = super::shared::resolve_variants_disk(&config, None, bucket.as_ref(), &disk);
    let directory = upload.media_uuid.to_string();
    for disk in [disk, variants] {
        if let Ok(storage) = storage::disk(&disk)
            && storage.directory_exists(&directory).await.unwrap_or(false)
        {
            let _ = storage.delete_directory(&directory).await;
        }
    }
    Ok(())
}

async fn adopted(upload: &MediaUpload) -> Result<Media, MediaError> {
    Media::query()
        .filter(Media::uuid.eq(upload.media_uuid))
        .filter(Media::deleted_at.is_null())
        .first()
        .await?
        .ok_or(MediaError::DirectUploadNotFound)
}

async fn claim(upload: &MediaUpload) -> Result<bool, MediaError> {
    let now = laravel::now().timestamp();
    let stale = laravel::now().minus(CLAIM_MINUTES.minutes()).timestamp();
    let claimed = MediaUpload::query()
        .filter(MediaUpload::id.eq(upload.id))
        .filter(
            (MediaUpload::status.eq(DirectUploadStatus::Pending) & MediaUpload::expires_at.gt(now))
                | (MediaUpload::status.eq(DirectUploadStatus::Adopting) & MediaUpload::claimed_at.lt(stale)),
        )
        .update()
        .status(DirectUploadStatus::Adopting)
        .claimed_at(Some(now))
        .await?;
    Ok(claimed == 1)
}

async fn adopt(upload: &MediaUpload) -> Result<Media, MediaError> {
    let config = config::current();
    let owner = match (&upload.model_type, &upload.model_id) {
        (Some(kind), Some(id)) => Some(ModelRef::new(kind.clone(), crate::models::media::owner_key(id))),
        _ => None,
    };
    if let Some(owner) = &owner
        && buckets::ensure_saved_owner(Some(owner), false).await.is_err()
    {
        return Err(MediaError::FileUnacceptableForBucket {
            rejection: BucketRejection::OwnerGone {
                bucket: upload.bucket_name.clone(),
            },
        });
    }
    let staged = storage::disk(&upload.disk)?;
    let Ok(size) = staged.size(&upload.path).await else {
        return Err(MediaError::DirectUploadIncomplete {
            reason: IncompleteReason::Missing,
        });
    };
    let max = u64::try_from(upload.max_size).unwrap_or(0);
    if size > max {
        return Err(MediaError::FileUnacceptableForBucket {
            rejection: BucketRejection::TooLarge {
                bucket: upload.bucket_name.clone(),
                size,
                max_bytes: max,
            },
        });
    }
    // The probe above can't bound the read: the object can be re-put in between.
    let bytes = match storage::read_capped(&upload.disk, &upload.path, Some(max)).await? {
        Ok(bytes) => bytes,
        Err(seen) => {
            return Err(MediaError::FileUnacceptableForBucket {
                rejection: BucketRejection::TooLarge {
                    bucket: upload.bucket_name.clone(),
                    size: seen,
                    max_bytes: max,
                },
            });
        }
    };
    if let Some(declared) = &upload.declared_checksum
        && !bool::from(
            checksum::digest(ChecksumAlgorithm::Sha256, &bytes)
                .as_bytes()
                .ct_eq(declared.to_ascii_lowercase().as_bytes()),
        )
    {
        return Err(MediaError::FileUnacceptableForBucket {
            rejection: BucketRejection::Checksum {
                bucket: upload.bucket_name.clone(),
            },
        });
    }
    let file = add_media::describe(bytes, &upload.file_name);
    let bucket = buckets::bucket_for(owner.as_ref(), &upload.bucket_name).await;
    let mut input =
        data::AddMedia::from_bytes(Vec::new(), upload.file_name.clone()).to_bucket(upload.bucket_name.clone());
    input.owner.clone_from(&owner);
    input.draft = upload.draft;
    input.visibility = Some(upload.visibility);
    input.disk = upload
        .option("media_disk")
        .and_then(|value| value.as_str().map(str::to_owned));
    input.name = upload
        .option("name")
        .and_then(|value| value.as_str().map(str::to_owned));
    input.custom_properties = upload.option("custom_properties");
    AddMedia::new()
        .store(
            &config,
            &input,
            owner.as_ref(),
            bucket.as_ref(),
            file,
            Some(upload.media_uuid),
        )
        .await
}

/// Aborts a pending ticket and deletes its object.
#[derive(Debug, Clone, Copy, Default)]
pub struct AbortDirectUpload;

impl AbortDirectUpload {
    /// The action.
    pub fn new() -> Self {
        Self
    }

    /// Aborts the ticket `token`; a no-op for a ticket no longer pending.
    ///
    /// # Errors
    ///
    /// `DirectUploadNotFound`, `DirectUploadIncomplete` while it is being adopted, or a database
    /// error.
    pub async fn execute(&self, token: &str) -> Result<(), MediaError> {
        let upload = find(token).await?;
        if transition(
            &upload,
            DirectUploadStatus::Pending,
            DirectUploadStatus::Aborted,
            None,
            None,
        )
        .await?
        {
            discard_object(&upload).await;
            return Ok(());
        }
        let fresh = MediaUpload::query().find(upload.id).await?;
        if fresh.is_some_and(|fresh| fresh.status == DirectUploadStatus::Adopting) {
            return Err(MediaError::DirectUploadIncomplete {
                reason: IncompleteReason::Claimed,
            });
        }
        Ok(())
    }
}

/// Expires tickets past their grace and deletes their objects, plus staged leftovers.
#[derive(Debug, Clone, Copy, Default)]
pub struct PruneDirectUploads;

impl PruneDirectUploads {
    /// The action.
    pub fn new() -> Self {
        Self
    }

    /// Prunes and returns how many tickets and leftover objects it removed.
    ///
    /// # Errors
    ///
    /// When a query fails.
    pub async fn execute(&self) -> Result<u64, MediaError> {
        let config = config::current();
        let cutoff = laravel::now().minus(config.direct_uploads_prune_grace.get().minutes());
        let stale_claim = laravel::now().minus(CLAIM_MINUTES.minutes()).timestamp();
        let mut pruned = 0;
        let expired = MediaUpload::query()
            .filter(MediaUpload::expires_at.lt(cutoff.timestamp()))
            .filter(
                MediaUpload::status.eq(DirectUploadStatus::Pending)
                    | (MediaUpload::status.eq(DirectUploadStatus::Adopting) & MediaUpload::claimed_at.lt(stale_claim)),
            )
            .get()
            .await?;
        for upload in expired {
            if transition(&upload, upload.status, DirectUploadStatus::Expired, None, None).await? {
                discard_object(&upload).await;
                pruned += 1;
            }
        }
        let mut disks: Vec<String> = MediaUpload::query().pluck(MediaUpload::disk).await?;
        if let Some(staging) = &config.direct_uploads_staging_disk {
            disks.push(staging.clone());
        }
        disks.sort();
        disks.dedup();
        let prefix = config.staging_prefix();
        let cutoff_time = std::time::UNIX_EPOCH
            + std::time::Duration::from_secs(u64::try_from(cutoff.timestamp().as_second()).unwrap_or(0));
        for disk in disks {
            let Ok(storage) = storage::disk(&disk) else {
                continue;
            };
            let held: Vec<String> = MediaUpload::query()
                .filter(MediaUpload::disk.eq(disk.as_str()))
                .filter(MediaUpload::status.is_in([DirectUploadStatus::Pending, DirectUploadStatus::Adopting]))
                .pluck(MediaUpload::path)
                .await?;
            let mut files = storage.all_files(prefix.trim_end_matches('/'));
            while let Some(Ok(path)) = files.next().await {
                if held.contains(&path) {
                    continue;
                }
                let old = storage
                    .last_modified(&path)
                    .await
                    .ok()
                    .flatten()
                    .is_some_and(|modified| modified < cutoff_time);
                if old {
                    stored_files::delete_quietly(&disk, &path).await;
                    pruned += 1;
                }
            }
        }
        Ok(pruned)
    }
}

/// Adopts a file already on a disk (under the staging prefix or an adoptable prefix) into the
/// library: the file moves in rather than being copied.
#[derive(Debug, Clone, Copy, Default)]
pub struct AdoptFromDisk;

impl AdoptFromDisk {
    /// The action.
    pub fn new() -> Self {
        Self
    }

    /// Adopts `add`, whose source must be a disk path.
    ///
    /// # Errors
    ///
    /// `DirectUploadsDisabled`, `NotAdoptable` for a path outside the prefixes, in use or not a
    /// disk source, or the errors of adding a file.
    pub async fn execute(&self, add: data::AddMedia) -> Result<Media, MediaError> {
        let config = config::current();
        if !config.direct_uploads_enabled {
            return Err(MediaError::DirectUploadsDisabled);
        }
        let data::FileSource::Disk { disk, path } = &add.source else {
            return Err(MediaError::NotAdoptable { path: String::new() });
        };
        let path = path.trim_start_matches('/').to_owned();
        let refused = || MediaError::NotAdoptable { path: path.clone() };
        let mut prefixes = vec![config.staging_prefix()];
        prefixes.extend(config.adoptable_prefixes());
        if !prefixes.iter().any(|prefix| path.starts_with(prefix.as_str())) || path.contains("..") {
            return Err(refused());
        }
        if stored_files::is_referenced_by_others(disk, &path, None).await?
            || MediaUpload::query()
                .filter(MediaUpload::disk.eq(disk.as_str()))
                .filter(MediaUpload::path.eq(path.as_str()))
                .filter(MediaUpload::status.is_in([DirectUploadStatus::Pending, DirectUploadStatus::Adopting]))
                .exists()
                .await?
        {
            return Err(refused());
        }
        let source_disk = disk.clone();
        let mut add = add;
        add.source = data::FileSource::Disk {
            disk: source_disk.clone(),
            path: path.clone(),
        };
        let media = Box::pin(AddMedia::new().execute(add)).await?;
        if !(media.disk == source_disk && media.original_path() == path) {
            stored_files::delete_after_commit(&media, &source_disk, &path).await?;
        }
        Ok(media)
    }
}

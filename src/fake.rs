//! A test double for the package's API.

use std::sync::Mutex;

use laravel::time::{Dates, Moment, ToSpan};
use package_toolkit_for_rust_laravel::async_trait;
use package_toolkit_for_rust_laravel::reference::ModelRef;

use crate::actions::add_media::{self, LoadedFile};
use crate::actions::{ensure_accepts_media, shared};
use crate::buckets::{self, MediaBucket};
use crate::contract::MediaLibraryApi;
use crate::data::{
    AddMedia, Adoption, DirectUpload, DirectUploadMethod, FetchOptions, FileSource, Integrity, IssueDirectUpload,
    MediaTarget, RemoteResponse, StorageUsage, UsageFilter, VariantSizeBackfill, VettedUrl,
};
use crate::error::{BucketRejection, MediaError};
use crate::manager::MediaLibraryManager;
use crate::models::Media;
use crate::support::urls::TemporaryUrlOptions;
use crate::support::{file_names, storage};

/// A call the fake recorded.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Recorded {
    /// `add` (or `adopt_from_disk`).
    Added {
        /// The input.
        add: AddMedia,
    },
    /// `attach`.
    Attached {
        /// The media's uuid.
        uuid: String,
        /// The owner.
        owner: Option<ModelRef>,
        /// The bucket.
        bucket: String,
    },
    /// `bind_draft`.
    DraftBound {
        /// The owner.
        owner: ModelRef,
        /// The bucket.
        bucket: String,
    },
    /// `move_to`, `move_to_disk`.
    Moved {
        /// The media's uuid.
        uuid: String,
        /// The target.
        target: MediaTarget,
    },
    /// `move_variants_to_disk`.
    VariantsMoved {
        /// The media's uuid.
        uuid: String,
        /// The disk.
        disk: String,
    },
    /// `copy`.
    Copied {
        /// The media's uuid.
        uuid: String,
        /// The target.
        target: MediaTarget,
    },
    /// `replace`.
    Replaced {
        /// The media's uuid.
        uuid: String,
    },
    /// `delete`.
    Deleted {
        /// The media's uuid.
        uuid: String,
    },
    /// `trash`.
    Trashed {
        /// The media's uuid.
        uuid: String,
    },
    /// `restore`.
    Restored {
        /// The media's uuid.
        uuid: String,
    },
    /// `clear`.
    Cleared {
        /// The owner.
        owner: Option<ModelRef>,
        /// The bucket.
        bucket: String,
    },
    /// `regenerate`.
    Regenerated {
        /// The media's uuid.
        uuid: String,
        /// The variants asked for.
        only: Vec<String>,
        /// Whether it forced.
        force: bool,
    },
    /// `prune_drafts`.
    DraftsPruned,
    /// `issue_upload`.
    UploadIssued {
        /// The bucket.
        bucket: String,
        /// The owner.
        owner: Option<ModelRef>,
    },
    /// `adopt_upload`.
    UploadAdopted,
    /// `abort_upload`.
    UploadAborted,
    /// `prune_uploads`.
    UploadsPruned,
    /// `sweep_orphans`.
    OrphansSwept {
        /// Whether it was a dry run.
        dry_run: bool,
    },
}

/// A test double: records every writing call and answers without writing to the database or the
/// disks, or touching the network. It refuses what the real manager refuses: an unsaved owner, a
/// disk that isn't configured, a bucket's rules (mime allowlist, size cap, image dimensions) on
/// adds, draft binds, attaches, moves into another bucket, copies and replacements, an unknown,
/// expired or already bound draft token, every ticket call while direct uploads are off, a ticket
/// past the pending quota, a token it didn't issue, and an `adopt_from_disk` path outside the
/// adoptable prefixes. A URL source is never fetched, so its file isn't checked. Reads
/// (`media_of`, `find`, `url`, `usage`, `verify`, `vet_url`) run the real manager. `add` and
/// `attach` answer an unsaved media (id 0, a new uuid) built from the input.
///
/// ```ignore
/// let fake = Arc::new(MediaLibraryFake::default());
/// app.swap_as(fake.clone() as Arc<dyn MediaLibraryApi>);
/// // … run the code under test …
/// fake.assert_added(Some("avatar"), Some(&user_ref));
/// ```
#[derive(Debug, Default)]
pub struct MediaLibraryFake {
    calls: Mutex<Vec<Recorded>>,
    drafts: Mutex<Vec<Media>>,
    bound: Mutex<Vec<String>>,
    tickets: Mutex<Vec<FakeTicket>>,
    real: MediaLibraryManager,
}

/// A ticket the fake issued: the owner and actor its pending quota counts against, and whether
/// it was adopted.
#[derive(Debug)]
struct FakeTicket {
    token: String,
    owner: Option<(String, String)>,
    actor: Option<(String, String)>,
    media_uuid: String,
    adopted: bool,
}

/// The real token check without the lookup: `{ulid}.{secret}`, else `DirectUploadNotFound`.
fn ticket_token(token: &str) -> Result<(), MediaError> {
    if !crate::config::current().direct_uploads_enabled {
        return Err(MediaError::DirectUploadsDisabled);
    }
    match token.split_once('.') {
        Some((id, secret))
            if id.parse::<package_toolkit_for_rust_laravel::ulid::LowerUlid>().is_ok() && !secret.is_empty() =>
        {
            Ok(())
        }
        _ => Err(MediaError::DirectUploadNotFound),
    }
}

impl MediaLibraryFake {
    /// The unsaved media an add would store, after the real manager's refusals.
    async fn added(&self, add: &AddMedia) -> Result<Media, MediaError> {
        let (bucket, file) = check_add(add).await?;
        let config = crate::config::current();
        let mut media = unsaved(add);
        media.disk = shared::resolve_disk(&config, add.disk.as_deref(), bucket.as_ref());
        media.visibility = shared::resolve_visibility(&config, add.visibility, bucket.as_ref());
        if let Some(file) = file {
            media.mime_type = file.mime_type;
            media.size = i64::try_from(file.bytes.len()).unwrap_or(i64::MAX);
        }
        if media.draft_token.is_some()
            && let Ok(mut drafts) = self.drafts.lock()
        {
            drafts.push(media.clone());
        }
        Ok(media)
    }

    fn record(&self, call: Recorded) {
        if let Ok(mut calls) = self.calls.lock() {
            calls.push(call);
        }
    }

    /// Every recorded call, in order.
    pub fn recorded(&self) -> Vec<Recorded> {
        self.calls.lock().map_or_else(|_| Vec::new(), |calls| calls.clone())
    }

    fn count(&self, matches: impl Fn(&Recorded) -> bool) -> usize {
        self.recorded().iter().filter(|call| matches(call)).count()
    }

    /// Asserts a file was added, optionally to `bucket` and `owner`.
    ///
    /// # Panics
    ///
    /// When none was.
    #[track_caller]
    pub fn assert_added(&self, bucket: Option<&str>, owner: Option<&ModelRef>) {
        let found = self.count(|call| {
            matches!(call, Recorded::Added { add }
                if bucket.is_none_or(|bucket| add.bucket == bucket)
                    && owner.is_none_or(|owner| add.owner.as_ref() == Some(owner)))
        });
        assert!(
            found > 0,
            "no file was added (bucket {bucket:?}, owner {owner:?}); recorded: {:?}",
            self.recorded()
        );
    }

    /// Asserts nothing was added.
    ///
    /// # Panics
    ///
    /// When something was.
    #[track_caller]
    pub fn assert_nothing_added(&self) {
        assert_eq!(
            self.count(|call| matches!(call, Recorded::Added { .. })),
            0,
            "files were added"
        );
    }

    /// Asserts `media` (any, with `None`) was deleted.
    ///
    /// # Panics
    ///
    /// When it wasn't.
    #[track_caller]
    pub fn assert_deleted(&self, media: Option<&Media>) {
        let uuid = media.map(|media| media.uuid.to_string());
        let found = self.count(|call| {
            matches!(call, Recorded::Deleted { uuid: deleted } if uuid.as_ref().is_none_or(|uuid| uuid == deleted))
        });
        assert!(found > 0, "no media was deleted; recorded: {:?}", self.recorded());
    }

    /// Asserts nothing was deleted.
    ///
    /// # Panics
    ///
    /// When something was.
    #[track_caller]
    pub fn assert_nothing_deleted(&self) {
        assert_eq!(
            self.count(|call| matches!(call, Recorded::Deleted { .. })),
            0,
            "media were deleted"
        );
    }

    /// Asserts a call matching `predicate` was recorded.
    ///
    /// # Panics
    ///
    /// When none was.
    #[track_caller]
    pub fn assert_recorded(&self, predicate: impl Fn(&Recorded) -> bool) {
        assert!(
            self.count(predicate) > 0,
            "no matching call; recorded: {:?}",
            self.recorded()
        );
    }

    /// Asserts no call matching `predicate` was recorded.
    ///
    /// # Panics
    ///
    /// When one was.
    #[track_caller]
    pub fn assert_not_recorded(&self, predicate: impl Fn(&Recorded) -> bool) {
        assert_eq!(
            self.count(predicate),
            0,
            "a matching call was recorded: {:?}",
            self.recorded()
        );
    }
}

/// What the real manager would refuse for `add`, checked without side effects.
async fn check_add(add: &AddMedia) -> Result<(Option<MediaBucket>, Option<LoadedFile>), MediaError> {
    let config = crate::config::current();
    if !add.draft {
        buckets::ensure_saved_owner(add.owner.as_ref(), false).await?;
    } else if let Some(owner) = &add.owner {
        buckets::known_owner(owner).await?;
    }
    let bucket = buckets::bucket_for(add.owner.as_ref(), &add.bucket).await;
    storage::ensure_disk_exists(&shared::resolve_disk(&config, add.disk.as_deref(), bucket.as_ref()))?;
    if matches!(add.source, FileSource::Url(_)) {
        return Ok((bucket, None));
    }
    let file = add_media::load(&config, &add.source).await?;
    let dimensions = shared::dimensions(&config, &file.bytes, file.mime_type.as_deref()).await;
    MediaBucket::ensure_accepts(
        bucket.as_ref(),
        &add.bucket,
        &config,
        file.mime_type.as_deref(),
        file.bytes.len() as u64,
        dimensions,
    )?;
    Ok((bucket, Some(file)))
}

/// What the real manager would refuse for putting `media` into `target`'s bucket.
async fn check_target(media: &Media, target: &MediaTarget, moving: bool) -> Result<(), MediaError> {
    buckets::ensure_saved_owner(target.owner.as_ref(), false).await?;
    if let Some(disk) = &target.disk {
        storage::ensure_disk_exists(disk)?;
    }
    if moving && target.bucket == media.bucket_name && target.owner == media.owner() {
        return Ok(());
    }
    let bucket = buckets::bucket_for(target.owner.as_ref(), &target.bucket).await;
    ensure_accepts_media(bucket.as_ref(), &target.bucket, media)
}

fn unsaved(add: &AddMedia) -> Media {
    let config = crate::config::current();
    let client_name = match &add.source {
        FileSource::Path(path) => path.file_name().map(|name| name.to_string_lossy().into_owned()),
        FileSource::Bytes { name, .. } => name.clone(),
        FileSource::Disk { path, .. } => path.rsplit('/').next().map(str::to_owned),
        FileSource::Url(url) => url.rsplit('/').next().map(str::to_owned),
        FileSource::Base64(_) => None,
    }
    .unwrap_or_else(|| "file".to_owned());
    let file_name = file_names::sanitize(add.file_name.as_deref().unwrap_or(&client_name));
    let disk = add.disk.clone().unwrap_or(config.disk);
    let owner = if add.draft { None } else { add.owner.clone() };
    Media {
        id: 0,
        uuid: laravel::str::uuid(),
        model_type: owner.as_ref().map(|owner| owner.kind.clone()),
        model_id: owner.as_ref().map(|owner| owner.id.to_string()),
        bucket_name: add.bucket.clone(),
        name: file_names::display_name(add.name.as_deref().unwrap_or(&client_name)),
        extension: file_names::extension_of(&file_name),
        file_name,
        mime_type: None,
        variants_disk: add.variants_disk.clone().filter(|variants| variants != &disk),
        disk,
        path: None,
        size: 0,
        visibility: add.visibility.unwrap_or(config.default_visibility),
        custom_properties: add.custom_properties.clone(),
        generated_variants: None,
        checksum: None,
        width: None,
        height: None,
        placeholders: None,
        draft_token: add.draft.then(|| laravel::str::uuid().to_string()),
        draft_expires_at: add
            .draft
            .then(|| laravel::now().plus(config.drafts_ttl.get().minutes()).timestamp()),
        order_column: None,
        created_at: None,
        updated_at: None,
        deleted_at: None,
        __connection: laravel::model::__Connection::default(),
    }
}

#[async_trait]
impl MediaLibraryApi for MediaLibraryFake {
    async fn add(&self, add: AddMedia) -> Result<Media, MediaError> {
        let media = self.added(&add).await?;
        self.record(Recorded::Added { add });
        Ok(media)
    }

    async fn attach(&self, media: &Media, owner: Option<ModelRef>, bucket: &str) -> Result<Media, MediaError> {
        let target = MediaTarget {
            owner: owner.clone(),
            bucket: bucket.to_owned(),
            disk: None,
        };
        check_target(media, &target, false).await?;
        self.record(Recorded::Attached {
            uuid: media.uuid.to_string(),
            owner: owner.clone(),
            bucket: bucket.to_owned(),
        });
        // The real attach inserts a new row sharing the file: a new uuid, no variants yet.
        Ok(Media {
            id: 0,
            uuid: laravel::str::uuid(),
            model_type: owner.as_ref().map(|owner| owner.kind.clone()),
            model_id: owner.as_ref().map(|owner| owner.id.to_string()),
            bucket_name: bucket.to_owned(),
            generated_variants: None,
            draft_token: None,
            draft_expires_at: None,
            order_column: None,
            created_at: None,
            updated_at: None,
            deleted_at: None,
            ..media.clone()
        })
    }

    async fn bind_draft(&self, token: &str, owner: ModelRef, bucket: &str) -> Result<Media, MediaError> {
        buckets::ensure_saved_owner(Some(&owner), false).await?;
        if self
            .bound
            .lock()
            .is_ok_and(|bound| bound.iter().any(|done| done == token))
        {
            return Err(MediaError::DraftMediaNotFound {
                token: token.to_owned(),
            });
        }
        let recorded = self.drafts.lock().ok().and_then(|drafts| {
            drafts
                .iter()
                .find(|draft| draft.draft_token.as_deref() == Some(token))
                .cloned()
        });
        let draft = match recorded {
            Some(draft) => draft,
            None => Media::not_trashed()
                .filter(Media::draft_token.eq(token))
                .first()
                .await?
                .ok_or_else(|| MediaError::DraftMediaNotFound {
                    token: token.to_owned(),
                })?,
        };
        if draft.draft_expires_at.is_some_and(|expires| expires.is_past()) {
            return Err(MediaError::DraftMediaExpired {
                token: token.to_owned(),
            });
        }
        let target_bucket = buckets::bucket_for(Some(&owner), bucket).await;
        ensure_accepts_media(target_bucket.as_ref(), bucket, &draft)?;
        // A bound draft's token is spent, as the real bind clears it.
        if let Ok(mut drafts) = self.drafts.lock() {
            drafts.retain(|draft| draft.draft_token.as_deref() != Some(token));
        }
        if let Ok(mut bound) = self.bound.lock() {
            bound.push(token.to_owned());
        }
        self.record(Recorded::DraftBound {
            owner: owner.clone(),
            bucket: bucket.to_owned(),
        });
        Ok(Media {
            model_type: Some(owner.kind.clone()),
            model_id: Some(owner.id.to_string()),
            bucket_name: bucket.to_owned(),
            draft_token: None,
            draft_expires_at: None,
            ..draft
        })
    }

    async fn move_to(&self, media: &Media, target: MediaTarget) -> Result<Media, MediaError> {
        check_target(media, &target, true).await?;
        self.record(Recorded::Moved {
            uuid: media.uuid.to_string(),
            target: target.clone(),
        });
        Ok(Media {
            model_type: target.owner.as_ref().map(|owner| owner.kind.clone()),
            model_id: target.owner.as_ref().map(|owner| owner.id.to_string()),
            bucket_name: target.bucket,
            disk: target.disk.unwrap_or_else(|| media.disk.clone()),
            ..media.clone()
        })
    }

    async fn move_to_disk(&self, media: &Media, disk: &str) -> Result<Media, MediaError> {
        storage::ensure_disk_exists(disk)?;
        self.record(Recorded::Moved {
            uuid: media.uuid.to_string(),
            target: MediaTarget {
                owner: media.owner(),
                bucket: media.bucket_name.clone(),
                disk: Some(disk.to_owned()),
            },
        });
        Ok(Media {
            disk: disk.to_owned(),
            ..media.clone()
        })
    }

    async fn move_variants_to_disk(&self, media: &Media, disk: &str) -> Result<Media, MediaError> {
        storage::ensure_disk_exists(disk)?;
        self.record(Recorded::VariantsMoved {
            uuid: media.uuid.to_string(),
            disk: disk.to_owned(),
        });
        Ok(media.clone())
    }

    async fn copy(&self, media: &Media, target: MediaTarget) -> Result<Media, MediaError> {
        check_target(media, &target, false).await?;
        self.record(Recorded::Copied {
            uuid: media.uuid.to_string(),
            target: target.clone(),
        });
        Ok(Media {
            id: 0,
            uuid: laravel::str::uuid(),
            model_type: target.owner.as_ref().map(|owner| owner.kind.clone()),
            model_id: target.owner.as_ref().map(|owner| owner.id.to_string()),
            bucket_name: target.bucket,
            disk: target.disk.unwrap_or_else(|| media.disk.clone()),
            ..media.clone()
        })
    }

    async fn replace(&self, media: &Media, source: FileSource) -> Result<Media, MediaError> {
        if !matches!(source, FileSource::Url(_)) {
            let config = crate::config::current();
            let file = add_media::load(&config, &source).await?;
            let bucket = buckets::bucket_for(media.owner().as_ref(), &media.bucket_name).await;
            let dimensions = shared::dimensions(&config, &file.bytes, file.mime_type.as_deref()).await;
            MediaBucket::ensure_accepts(
                bucket.as_ref(),
                &media.bucket_name,
                &config,
                file.mime_type.as_deref(),
                file.bytes.len() as u64,
                dimensions,
            )?;
        }
        self.record(Recorded::Replaced {
            uuid: media.uuid.to_string(),
        });
        Ok(media.clone())
    }

    async fn delete(&self, media: &Media) -> Result<(), MediaError> {
        self.record(Recorded::Deleted {
            uuid: media.uuid.to_string(),
        });
        Ok(())
    }

    async fn trash(&self, media: &Media) -> Result<Media, MediaError> {
        self.record(Recorded::Trashed {
            uuid: media.uuid.to_string(),
        });
        Ok(Media {
            deleted_at: Some(laravel::now().timestamp()),
            ..media.clone()
        })
    }

    async fn restore(&self, media: &Media) -> Result<Media, MediaError> {
        self.record(Recorded::Restored {
            uuid: media.uuid.to_string(),
        });
        Ok(Media {
            deleted_at: None,
            ..media.clone()
        })
    }

    async fn clear(&self, owner: Option<ModelRef>, bucket: &str) -> Result<u64, MediaError> {
        self.record(Recorded::Cleared {
            owner,
            bucket: bucket.to_owned(),
        });
        Ok(0)
    }

    async fn regenerate(&self, media: Media, only: Vec<String>, force: bool) -> Result<Vec<String>, MediaError> {
        self.record(Recorded::Regenerated {
            uuid: media.uuid.to_string(),
            only,
            force,
        });
        Ok(Vec::new())
    }

    async fn backfill_variant_sizes(&self, media: &Media, dry_run: bool) -> Result<VariantSizeBackfill, MediaError> {
        let _ = dry_run;
        self.real.backfill_variant_sizes(media, true).await
    }

    async fn prune_drafts(&self) -> Result<u64, MediaError> {
        self.record(Recorded::DraftsPruned);
        Ok(0)
    }

    async fn usage(&self, filter: UsageFilter) -> Result<StorageUsage, MediaError> {
        self.real.usage(filter).await
    }

    async fn verify(&self, media: &Media) -> Result<Integrity, MediaError> {
        self.real.verify(media).await
    }

    async fn media_of(&self, owner: Option<ModelRef>, bucket: &str) -> Result<Vec<Media>, MediaError> {
        self.real.media_of(owner, bucket).await
    }

    async fn find(&self, uuid: &str) -> Result<Option<Media>, MediaError> {
        self.real.find(uuid).await
    }

    async fn url(&self, media: &Media, variant: &str) -> Result<String, MediaError> {
        self.real.url(media, variant).await
    }

    async fn temporary_url(
        &self,
        media: &Media,
        variant: &str,
        expiry: Option<Moment>,
        options: TemporaryUrlOptions,
    ) -> Result<String, MediaError> {
        self.real.temporary_url(media, variant, expiry, options).await
    }

    async fn vet_url(&self, url: &str) -> Result<VettedUrl, MediaError> {
        self.real.vet_url(url).await
    }

    async fn fetch_url(&self, url: &str, options: FetchOptions) -> Result<RemoteResponse, MediaError> {
        self.real.fetch_url(url, options).await
    }

    async fn issue_upload(&self, upload: IssueDirectUpload) -> Result<DirectUpload, MediaError> {
        let config = crate::config::current();
        if !config.direct_uploads_enabled {
            return Err(MediaError::DirectUploadsDisabled);
        }
        if !upload.draft {
            buckets::ensure_saved_owner(upload.owner.as_ref(), false).await?;
        } else if let Some(owner) = &upload.owner {
            buckets::known_owner(owner).await?;
        }
        let bucket = buckets::bucket_for(upload.owner.as_ref(), &upload.bucket).await;
        if let Some(cap) = MediaBucket::max_file_size_for(bucket.as_ref(), &config)
            && upload.size > cap
        {
            return Err(MediaError::FileUnacceptableForBucket {
                rejection: BucketRejection::TooLarge {
                    bucket: upload.bucket.clone(),
                    size: upload.size,
                    max_bytes: cap,
                },
            });
        }
        if let Some(declared) = &upload.mime_type {
            let accepted = MediaBucket::accepted_mime_types(bucket.as_ref(), &config);
            if !accepted.is_empty() && !accepted.contains(declared) {
                return Err(MediaError::FileUnacceptableForBucket {
                    rejection: BucketRejection::MimeType {
                        bucket: upload.bucket.clone(),
                        mime_type: declared.clone(),
                    },
                });
            }
        }
        // The real quota: pending tickets per saved owner, else (a draft's) per actor.
        let key = |model: &ModelRef| (model.kind.clone(), model.id.to_string());
        let owner = upload.owner.as_ref().filter(|_| !upload.draft).map(key);
        let actor = upload.actor.as_ref().map(key);
        if owner.is_some() || actor.is_some() {
            let limit = u64::try_from(config.direct_uploads_max_pending_per_owner.get()).unwrap_or(u64::MAX);
            let pending = self.tickets.lock().map_or(0, |tickets| {
                tickets
                    .iter()
                    .filter(|ticket| !ticket.adopted)
                    .filter(|ticket| match &owner {
                        Some(_) => ticket.owner == owner,
                        None => ticket.actor == actor,
                    })
                    .count()
            });
            if u64::try_from(pending).unwrap_or(u64::MAX) >= limit {
                return Err(MediaError::TooManyPendingDirectUploads { limit });
            }
        }
        storage::ensure_disk_exists(&shared::resolve_disk(&config, None, bucket.as_ref()))?;
        let token = format!("{}.fake", package_toolkit_for_rust_laravel::ulid::LowerUlid::generate());
        let media_uuid = laravel::str::uuid().to_string();
        if let Ok(mut tickets) = self.tickets.lock() {
            tickets.push(FakeTicket {
                token: token.clone(),
                owner,
                actor,
                media_uuid: media_uuid.clone(),
                adopted: false,
            });
        }
        self.record(Recorded::UploadIssued {
            bucket: upload.bucket.clone(),
            owner: upload.owner.clone(),
        });
        Ok(DirectUpload {
            token,
            method: DirectUploadMethod::Put,
            url: "https://uploads.invalid/fake".to_owned(),
            headers: std::collections::BTreeMap::new(),
            key: "_uploads/fake".to_owned(),
            max_size: upload.size,
            size_enforced_by_signature: false,
            expires_at: laravel::now()
                .plus(config.direct_uploads_ttl.get().minutes())
                .timestamp(),
            media_uuid,
        })
    }

    async fn adopt_upload(&self, token: &str, _adoption: Adoption) -> Result<Media, MediaError> {
        ticket_token(token)?;
        let uuid = self
            .tickets
            .lock()
            .ok()
            .and_then(|mut tickets| {
                tickets.iter_mut().find(|ticket| ticket.token == token).map(|ticket| {
                    ticket.adopted = true;
                    ticket.media_uuid.clone()
                })
            })
            .ok_or(MediaError::DirectUploadNotFound)?;
        self.record(Recorded::UploadAdopted);
        let mut media = unsaved(&AddMedia::from_string(""));
        if let Ok(uuid) = uuid.parse() {
            media.uuid = uuid;
        }
        Ok(media)
    }

    async fn adopt_from_disk(&self, add: AddMedia) -> Result<Media, MediaError> {
        let config = crate::config::current();
        if !config.direct_uploads_enabled {
            return Err(MediaError::DirectUploadsDisabled);
        }
        // The real path checks, without the lookups.
        let FileSource::Disk { path, .. } = &add.source else {
            return Err(MediaError::NotAdoptable { path: String::new() });
        };
        let path = path.trim_start_matches('/');
        let mut prefixes = vec![config.staging_prefix()];
        prefixes.extend(config.adoptable_prefixes());
        if !prefixes.iter().any(|prefix| path.starts_with(prefix.as_str())) || path.contains("..") {
            return Err(MediaError::NotAdoptable { path: path.to_owned() });
        }
        let media = self.added(&add).await?;
        self.record(Recorded::Added { add });
        Ok(media)
    }

    async fn abort_upload(&self, token: &str) -> Result<(), MediaError> {
        ticket_token(token)?;
        let known = self.tickets.lock().is_ok_and(|mut tickets| {
            let known = tickets.iter().any(|ticket| ticket.token == token);
            tickets.retain(|ticket| ticket.token != token || ticket.adopted);
            known
        });
        if !known {
            return Err(MediaError::DirectUploadNotFound);
        }
        self.record(Recorded::UploadAborted);
        Ok(())
    }

    async fn prune_uploads(&self) -> Result<u64, MediaError> {
        self.record(Recorded::UploadsPruned);
        Ok(0)
    }

    async fn sweep_orphans(&self, sweep: crate::data::OrphanSweep) -> Result<crate::data::OrphanFiles, MediaError> {
        for disk in &sweep.disks {
            crate::support::storage::ensure_disk_exists(disk)?;
        }
        self.record(Recorded::OrphansSwept { dry_run: sweep.dry_run });
        Ok(crate::data::OrphanFiles {
            files: Vec::new(),
            dry_run: sweep.dry_run,
        })
    }
}

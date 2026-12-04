//! A test double for the package's API.

use std::sync::Mutex;

use laravel::time::Moment;
use package_toolkit_for_rust_laravel::async_trait;
use package_toolkit_for_rust_laravel::reference::ModelRef;

use crate::contract::MediaLibraryApi;
use crate::data::{
    AddMedia, Adoption, DirectUpload, DirectUploadMethod, FetchOptions, FileSource, Integrity, IssueDirectUpload,
    MediaTarget, RemoteResponse, StorageUsage, UsageFilter, VariantSizeBackfill, VettedUrl,
};
use crate::error::MediaError;
use crate::manager::MediaLibraryManager;
use crate::models::Media;
use crate::support::file_names;
use crate::support::urls::TemporaryUrlOptions;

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
}

/// A test double: records every writing call and answers without touching the database, the
/// disks or the network. Reads (`media_of`, `find`, `url`, `usage`, `verify`, `vet_url`) run the
/// real manager. `add` answers an unsaved media (id 0) built from the input.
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
    real: MediaLibraryManager,
}

impl MediaLibraryFake {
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
        draft_expires_at: None,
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
        let media = unsaved(&add);
        self.record(Recorded::Added { add });
        Ok(media)
    }

    async fn attach(&self, media: &Media, owner: Option<ModelRef>, bucket: &str) -> Result<Media, MediaError> {
        self.record(Recorded::Attached {
            uuid: media.uuid.to_string(),
            owner: owner.clone(),
            bucket: bucket.to_owned(),
        });
        Ok(Media {
            model_type: owner.as_ref().map(|owner| owner.kind.clone()),
            model_id: owner.as_ref().map(|owner| owner.id.to_string()),
            bucket_name: bucket.to_owned(),
            ..media.clone()
        })
    }

    async fn bind_draft(&self, _token: &str, owner: ModelRef, bucket: &str) -> Result<Media, MediaError> {
        self.record(Recorded::DraftBound {
            owner: owner.clone(),
            bucket: bucket.to_owned(),
        });
        Ok(unsaved(&AddMedia::from_string("").to(owner).to_bucket(bucket)))
    }

    async fn move_to(&self, media: &Media, target: MediaTarget) -> Result<Media, MediaError> {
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
        self.record(Recorded::VariantsMoved {
            uuid: media.uuid.to_string(),
            disk: disk.to_owned(),
        });
        Ok(media.clone())
    }

    async fn copy(&self, media: &Media, target: MediaTarget) -> Result<Media, MediaError> {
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

    async fn replace(&self, media: &Media, _source: FileSource) -> Result<Media, MediaError> {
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
        self.record(Recorded::UploadIssued {
            bucket: upload.bucket.clone(),
            owner: upload.owner.clone(),
        });
        Ok(DirectUpload {
            token: format!("{}.fake", laravel::str::ulid().to_string().to_ascii_lowercase()),
            method: DirectUploadMethod::Put,
            url: "https://uploads.invalid/fake".to_owned(),
            headers: std::collections::BTreeMap::new(),
            key: "_uploads/fake".to_owned(),
            max_size: upload.size,
            size_enforced_by_signature: false,
            expires_at: laravel::now().timestamp(),
            media_uuid: laravel::str::uuid().to_string(),
        })
    }

    async fn adopt_upload(&self, _token: &str, _adoption: Adoption) -> Result<Media, MediaError> {
        self.record(Recorded::UploadAdopted);
        Ok(unsaved(&AddMedia::from_string("")))
    }

    async fn adopt_from_disk(&self, add: AddMedia) -> Result<Media, MediaError> {
        let media = unsaved(&add);
        self.record(Recorded::Added { add });
        Ok(media)
    }

    async fn abort_upload(&self, _token: &str) -> Result<(), MediaError> {
        self.record(Recorded::UploadAborted);
        Ok(())
    }

    async fn prune_uploads(&self) -> Result<u64, MediaError> {
        self.record(Recorded::UploadsPruned);
        Ok(0)
    }
}

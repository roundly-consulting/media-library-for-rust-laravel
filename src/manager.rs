//! The contract's implementation: one action per method.

use laravel::time::{Dates, Moment, ToSpan};
use package_toolkit_for_rust_laravel::async_trait;
use package_toolkit_for_rust_laravel::reference::ModelRef;

use crate::actions::{
    AbortDirectUpload, AddMedia, AdoptDirectUpload, AdoptFromDisk, AttachMedia, BackfillVariantSizes, BindDraftMedia,
    CopyMedia, DeleteMedia, FetchRemoteUrl, IssueDirectUpload, MeasureStorageUsage, MoveMedia, MoveMediaVariants,
    PruneDirectUploads, PruneDrafts, RegenerateVariants, ReplaceMedia, RestoreMedia, SweepOrphanFiles, TrashMedia,
    VerifyMedia, VetRemoteUrl,
};
use crate::contract::MediaLibraryApi;
use crate::data::{
    self, Adoption, DirectUpload, FetchOptions, FileSource, Integrity, MediaTarget, RemoteResponse, StorageUsage,
    UsageFilter, VariantSizeBackfill, VettedUrl,
};
use crate::error::MediaError;
use crate::models::Media;
use crate::support::urls::{self, TemporaryUrlOptions};

/// The media library, for dependency injection. [`media_library()`](crate::media_library)
/// resolves it (or a test's fake).
#[derive(Debug, Clone, Copy, Default)]
pub struct MediaLibraryManager;

fn scoped(owner: Option<&ModelRef>, bucket: &str) -> laravel::db::Builder<Media> {
    let query = Media::query()
        .filter(Media::bucket_name.eq(bucket))
        .filter(Media::deleted_at.is_null());
    match owner {
        Some(owner) => query
            .filter(Media::model_type.eq(owner.kind.as_str()))
            .filter(Media::model_id.eq(owner.id.to_string())),
        None => query
            .filter(Media::model_type.is_null())
            .filter(Media::model_id.is_null())
            .filter(Media::draft_token.is_null()),
    }
}

#[async_trait]
impl MediaLibraryApi for MediaLibraryManager {
    async fn add(&self, add: data::AddMedia) -> Result<Media, MediaError> {
        Box::pin(AddMedia::new().execute(add)).await
    }

    async fn attach(&self, media: &Media, owner: Option<ModelRef>, bucket: &str) -> Result<Media, MediaError> {
        let target = MediaTarget {
            owner,
            bucket: bucket.to_owned(),
            disk: None,
        };
        AttachMedia::new().execute(media, &target).await
    }

    async fn bind_draft(&self, token: &str, owner: ModelRef, bucket: &str) -> Result<Media, MediaError> {
        BindDraftMedia::new().execute(token, &owner, bucket).await
    }

    async fn move_to(&self, media: &Media, target: MediaTarget) -> Result<Media, MediaError> {
        MoveMedia::new().execute(media, &target, false).await
    }

    async fn move_to_disk(&self, media: &Media, disk: &str) -> Result<Media, MediaError> {
        let target = MediaTarget {
            owner: media.owner(),
            bucket: media.bucket_name.clone(),
            disk: Some(disk.to_owned()),
        };
        MoveMedia::new().execute(media, &target, true).await
    }

    async fn move_variants_to_disk(&self, media: &Media, disk: &str) -> Result<Media, MediaError> {
        MoveMediaVariants::new().execute(media, disk).await
    }

    async fn copy(&self, media: &Media, target: MediaTarget) -> Result<Media, MediaError> {
        CopyMedia::new().execute(media, &target).await
    }

    async fn replace(&self, media: &Media, source: FileSource) -> Result<Media, MediaError> {
        ReplaceMedia::new().execute(media, &source).await
    }

    async fn delete(&self, media: &Media) -> Result<(), MediaError> {
        DeleteMedia::new().execute(media).await
    }

    async fn trash(&self, media: &Media) -> Result<Media, MediaError> {
        TrashMedia::new().execute(media).await
    }

    async fn restore(&self, media: &Media) -> Result<Media, MediaError> {
        RestoreMedia::new().execute(media).await
    }

    async fn clear(&self, owner: Option<ModelRef>, bucket: &str) -> Result<u64, MediaError> {
        let media = scoped(owner.as_ref(), bucket).get().await?;
        let mut cleared = 0;
        for media in &media {
            DeleteMedia::new().execute(media).await?;
            cleared += 1;
        }
        Ok(cleared)
    }

    async fn regenerate(&self, media: Media, only: Vec<String>, force: bool) -> Result<Vec<String>, MediaError> {
        RegenerateVariants::new().execute(media, &only, force).await
    }

    async fn backfill_variant_sizes(&self, media: &Media, dry_run: bool) -> Result<VariantSizeBackfill, MediaError> {
        BackfillVariantSizes::new().execute(media, dry_run).await
    }

    async fn prune_drafts(&self) -> Result<u64, MediaError> {
        PruneDrafts::new().execute().await
    }

    async fn usage(&self, filter: UsageFilter) -> Result<StorageUsage, MediaError> {
        MeasureStorageUsage::new().execute(&filter).await
    }

    async fn verify(&self, media: &Media) -> Result<Integrity, MediaError> {
        VerifyMedia::new().execute(media).await
    }

    async fn media_of(&self, owner: Option<ModelRef>, bucket: &str) -> Result<Vec<Media>, MediaError> {
        Ok(scoped(owner.as_ref(), bucket)
            .order_by(Media::order_column)
            .order_by(Media::id)
            .get()
            .await?)
    }

    async fn find(&self, uuid: &str) -> Result<Option<Media>, MediaError> {
        let Ok(uuid) = uuid.parse::<laravel::str::Uuid>() else {
            return Ok(None);
        };
        Ok(Media::query()
            .filter(Media::uuid.eq(uuid))
            .filter(Media::deleted_at.is_null())
            .first()
            .await?)
    }

    async fn url(&self, media: &Media, variant: &str) -> Result<String, MediaError> {
        urls::url(media, variant).await
    }

    async fn temporary_url(
        &self,
        media: &Media,
        variant: &str,
        expiry: Option<Moment>,
        options: TemporaryUrlOptions,
    ) -> Result<String, MediaError> {
        let expiry = expiry.unwrap_or_else(|| {
            let minutes = crate::config::current().temporary_url_default_lifetime.get();
            Moment::from(laravel::now().plus(minutes.minutes()))
        });
        urls::temporary_url(media, variant, expiry, &options).await
    }

    async fn vet_url(&self, url: &str) -> Result<VettedUrl, MediaError> {
        VetRemoteUrl::new().execute(url).await
    }

    async fn fetch_url(&self, url: &str, options: FetchOptions) -> Result<RemoteResponse, MediaError> {
        FetchRemoteUrl::new().execute(url, &options).await
    }

    async fn issue_upload(&self, upload: data::IssueDirectUpload) -> Result<DirectUpload, MediaError> {
        IssueDirectUpload::new().execute(upload).await
    }

    async fn adopt_upload(&self, token: &str, adoption: Adoption) -> Result<Media, MediaError> {
        AdoptDirectUpload::new().execute(token, &adoption).await
    }

    async fn adopt_from_disk(&self, add: data::AddMedia) -> Result<Media, MediaError> {
        Box::pin(AdoptFromDisk::new().execute(add)).await
    }

    async fn abort_upload(&self, token: &str) -> Result<(), MediaError> {
        AbortDirectUpload::new().execute(token).await
    }

    async fn prune_uploads(&self) -> Result<u64, MediaError> {
        PruneDirectUploads::new().execute().await
    }

    async fn sweep_orphans(&self, sweep: data::OrphanSweep) -> Result<data::OrphanFiles, MediaError> {
        SweepOrphanFiles::new().execute(sweep).await
    }
}

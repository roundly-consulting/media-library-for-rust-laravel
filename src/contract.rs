//! The package's API: what [`media_library()`](crate::media_library) resolves.

use laravel::time::Moment;
use package_toolkit_for_rust_laravel::async_trait;
use package_toolkit_for_rust_laravel::reference::ModelRef;

use crate::data::{
    AddMedia, Adoption, DirectUpload, FetchOptions, FileSource, Integrity, IssueDirectUpload, MediaTarget,
    RemoteResponse, StorageUsage, UsageFilter, VariantSizeBackfill, VettedUrl,
};
use crate::error::MediaError;
use crate::handles::ModelMedia;
use crate::models::Media;
use crate::support::urls::TemporaryUrlOptions;

/// The media library: add, attach, copy, move, replace and delete files on host models, generate
/// their variants, serve their URLs, take direct uploads and fetch remote URLs safely.
#[async_trait]
pub trait MediaLibraryApi: Send + Sync {
    /// Adds a file. See [`AddMedia`] for the sources and options.
    async fn add(&self, add: AddMedia) -> Result<Media, MediaError>;

    /// Attaches `media` to `owner`'s `bucket` (or as global media), sharing its file.
    async fn attach(&self, media: &Media, owner: Option<ModelRef>, bucket: &str) -> Result<Media, MediaError>;

    /// Binds the draft `token` to `owner`'s `bucket`.
    async fn bind_draft(&self, token: &str, owner: ModelRef, bucket: &str) -> Result<Media, MediaError>;

    /// Moves `media` to another owner, bucket or disk.
    async fn move_to(&self, media: &Media, target: MediaTarget) -> Result<Media, MediaError>;

    /// Moves `media`'s files to `disk`, keeping its owner and bucket.
    async fn move_to_disk(&self, media: &Media, disk: &str) -> Result<Media, MediaError>;

    /// Moves `media`'s variants to `disk`.
    async fn move_variants_to_disk(&self, media: &Media, disk: &str) -> Result<Media, MediaError>;

    /// Copies `media` to another owner, bucket or disk.
    async fn copy(&self, media: &Media, target: MediaTarget) -> Result<Media, MediaError>;

    /// Replaces `media`'s file.
    async fn replace(&self, media: &Media, source: FileSource) -> Result<Media, MediaError>;

    /// Deletes `media` and, after the commit, every file no other row shares.
    async fn delete(&self, media: &Media) -> Result<(), MediaError>;

    /// Deletes every media in `owner`'s `bucket` (`None`: global media); returns how many.
    async fn clear(&self, owner: Option<ModelRef>, bucket: &str) -> Result<u64, MediaError>;

    /// (Re)generates `media`'s variants: the missing ones, or all with `force`, limited to `only`.
    async fn regenerate(&self, media: Media, only: Vec<String>, force: bool) -> Result<Vec<String>, MediaError>;

    /// Records sizes of variants generated before sizes were recorded.
    async fn backfill_variant_sizes(&self, media: &Media, dry_run: bool) -> Result<VariantSizeBackfill, MediaError>;

    /// Deletes expired drafts; returns how many.
    async fn prune_drafts(&self) -> Result<u64, MediaError>;

    /// The storage the selected media use.
    async fn usage(&self, filter: UsageFilter) -> Result<StorageUsage, MediaError>;

    /// Checks `media`'s original against its checksum.
    async fn verify(&self, media: &Media) -> Result<Integrity, MediaError>;

    /// `owner`'s media in `bucket` (`None`: global media), in order.
    async fn media_of(&self, owner: Option<ModelRef>, bucket: &str) -> Result<Vec<Media>, MediaError>;

    /// The media with `uuid`.
    async fn find(&self, uuid: &str) -> Result<Option<Media>, MediaError>;

    /// The public URL of `media` (`variant` `""`: the original).
    async fn url(&self, media: &Media, variant: &str) -> Result<String, MediaError>;

    /// A temporary URL of `media`, valid until `expiry` (`None`: the configured lifetime).
    async fn temporary_url(
        &self,
        media: &Media,
        variant: &str,
        expiry: Option<Moment>,
        options: TemporaryUrlOptions,
    ) -> Result<String, MediaError>;

    /// Vets a remote URL without fetching it.
    async fn vet_url(&self, url: &str) -> Result<VettedUrl, MediaError>;

    /// Fetches a remote URL through the guard.
    async fn fetch_url(&self, url: &str, options: FetchOptions) -> Result<RemoteResponse, MediaError>;

    /// Issues a direct-upload ticket.
    async fn issue_upload(&self, upload: IssueDirectUpload) -> Result<DirectUpload, MediaError>;

    /// Adopts an uploaded object.
    async fn adopt_upload(&self, token: &str, adoption: Adoption) -> Result<Media, MediaError>;

    /// Adopts a file already on a disk under the staging or an adoptable prefix: it moves into
    /// the library instead of being copied.
    async fn adopt_from_disk(&self, add: AddMedia) -> Result<Media, MediaError>;

    /// Aborts a pending ticket.
    async fn abort_upload(&self, token: &str) -> Result<(), MediaError>;

    /// Expires stale tickets and deletes leftover staged objects; returns how many.
    async fn prune_uploads(&self) -> Result<u64, MediaError>;

    /// Whether `address` is in the blocked-network table.
    fn is_private_address(&self, address: &str) -> bool {
        crate::remote::networks::is_private(address)
    }

    /// One owner's media.
    fn for_owner(&self, owner: ModelRef) -> ModelMedia {
        ModelMedia::new(owner)
    }
}

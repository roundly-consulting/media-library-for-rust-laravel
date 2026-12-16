//! The use cases. The manager reaches every public one.

pub(crate) mod add_media;
mod inspect;
mod lifecycle;
mod orphans;
mod remote;
pub(crate) mod shared;
mod uploads;
mod variants;

pub use add_media::AddMedia;

pub use inspect::{MeasureStorageUsage, VerifyMedia};
pub(crate) use lifecycle::ensure_accepts_media;
pub use lifecycle::{
    AttachMedia, BindDraftMedia, CopyMedia, DeleteMedia, MoveMedia, MoveMediaVariants, PruneDrafts, ReplaceMedia,
    RestoreMedia, TrashMedia,
};
pub use orphans::SweepOrphanFiles;
pub use remote::{FetchRemoteUrl, VetRemoteUrl};
pub use uploads::{AbortDirectUpload, AdoptDirectUpload, AdoptFromDisk, IssueDirectUpload, PruneDirectUploads};
pub(crate) use variants::DispatchVariants;
pub use variants::{BackfillVariantSizes, RegenerateVariants};

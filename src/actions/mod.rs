//! The use cases. The manager reaches every public one.

mod add_media;
mod inspect;
mod lifecycle;
mod remote;
pub(crate) mod shared;
mod uploads;
mod variants;

pub use add_media::AddMedia;

pub use inspect::{MeasureStorageUsage, VerifyMedia};
pub use lifecycle::{
    AttachMedia, BindDraftMedia, CopyMedia, DeleteMedia, MoveMedia, MoveMediaVariants, PruneDrafts, ReplaceMedia,
};
pub use remote::{FetchRemoteUrl, VetRemoteUrl};
pub use uploads::{AbortDirectUpload, AdoptDirectUpload, AdoptFromDisk, IssueDirectUpload, PruneDirectUploads};
pub(crate) use variants::DispatchVariants;
pub use variants::{BackfillVariantSizes, RegenerateVariants};

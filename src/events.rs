//! The package's events: the PHP twin's names and payload fields.

use laravel::event::Event;

use crate::models::{Media, MediaUpload};

/// A file was added.
#[derive(Debug, Clone, Event)]
pub struct MediaHasBeenAdded {
    /// The new media.
    pub media: Media,
}

/// A media row was deleted with its files.
#[derive(Debug, Clone, Event)]
pub struct MediaHasBeenDeleted {
    /// The deleted media.
    pub media: Media,
}

/// A media moved to another owner, bucket or disk.
#[derive(Debug, Clone, Event)]
pub struct MediaHasBeenMoved {
    /// The moved media.
    pub media: Media,
}

/// A media's file was replaced.
#[derive(Debug, Clone, Event)]
pub struct MediaHasBeenReplaced {
    /// The media.
    pub media: Media,
}

/// A draft was bound to its owner.
#[derive(Debug, Clone, Event)]
pub struct DraftMediaHasBeenBound {
    /// The bound media.
    pub media: Media,
}

/// One variant was generated.
#[derive(Debug, Clone, Event)]
pub struct VariantHasBeenGenerated {
    /// The media.
    pub media: Media,
    /// The variant's name.
    pub variant: String,
    /// Its size in bytes.
    pub size: u64,
    /// Bytes freed by replacing an older file of the variant.
    pub freed_bytes: u64,
}

/// A batch of variants was generated.
#[derive(Debug, Clone, Event)]
pub struct VariantsHaveBeenGenerated {
    /// The media.
    pub media: Media,
    /// The variants' names.
    pub variants: Vec<String>,
    /// Their size in bytes.
    pub size: u64,
    /// Bytes freed by replacing older files.
    pub freed_bytes: u64,
}

/// Variant files were deleted.
#[derive(Debug, Clone, Event)]
pub struct VariantsHaveBeenDeleted {
    /// The media.
    pub media: Media,
    /// The variants' names.
    pub variants: Vec<String>,
    /// Bytes freed.
    pub freed_bytes: u64,
}

/// A direct upload was adopted into a media row.
#[derive(Debug, Clone, Event)]
pub struct DirectUploadHasBeenAdopted {
    /// The new media.
    pub media: Media,
    /// The ticket.
    pub upload: MediaUpload,
    /// Whether the bytes were deduplicated against an existing file.
    pub deduplicated: bool,
}

/// A direct upload was rejected.
#[derive(Debug, Clone, Event)]
pub struct DirectUploadHasBeenRejected {
    /// The ticket.
    pub upload: MediaUpload,
    /// Why.
    pub reason: String,
}

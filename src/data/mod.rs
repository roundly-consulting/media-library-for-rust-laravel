//! Input and output structs: the PHP twin's DTOs and enums.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use laravel::Enum;
use laravel::db;
use serde::{Deserialize, Serialize};

pub use crate::remote::fetch::{FetchOptions, RemoteResponse};
pub use crate::remote::guard::VettedUrl;

/// Who may read a media's files: `public` (a plain URL) or `private` (signed URLs only).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    /// Anyone with the URL.
    #[default]
    Public,
    /// Signed or presigned URLs only.
    Private,
}

impl Visibility {
    /// `public` or `private`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Private => "private",
        }
    }
}

impl fmt::Display for Visibility {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for Visibility {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "public" => Ok(Self::Public),
            "private" => Ok(Self::Private),
            other => Err(format!(
                "Media visibility must be [public] or [private], [{other}] given."
            )),
        }
    }
}

impl From<&str> for Visibility {
    /// A default written in code.
    ///
    /// # Panics
    ///
    /// When it isn't `public` or `private`: a bug in the package.
    fn from(value: &str) -> Self {
        match value.parse() {
            Ok(visibility) => visibility,
            Err(error) => panic!("{error}"),
        }
    }
}

/// One generated variant, as stored in `generated_variants`: `{file_name, format, disk, size?}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeneratedVariant {
    /// The variant's file name in the variants directory.
    pub file_name: String,
    /// The output format (`jpg`, `webp`, …).
    #[serde(default)]
    pub format: String,
    /// The disk it is stored on.
    pub disk: String,
    /// Its size in bytes; absent on records written before sizes were recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
}

/// The `generated_variants` column: variant name → record.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, db::Json)]
#[serde(transparent)]
pub struct GeneratedVariants(pub BTreeMap<String, GeneratedVariant>);

/// The `placeholders` column: `{thumbhash?, blurhash?}`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, db::Json)]
pub struct Placeholders {
    /// The base64 `ThumbHash`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbhash: Option<String>,
    /// The `BlurHash`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blurhash: Option<String>,
}

impl Placeholders {
    /// Whether neither placeholder is set.
    pub fn is_empty(&self) -> bool {
        self.thumbhash.is_none() && self.blurhash.is_none()
    }
}

/// Storage used by a set of media.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct StorageUsage {
    /// Bytes stored for originals, each shared file counted once.
    pub original_bytes: u64,
    /// Bytes of generated variants.
    pub variant_bytes: u64,
    /// The originals' sizes as the rows record them, shared files counted per row.
    pub referenced_original_bytes: u64,
}

impl StorageUsage {
    /// Originals plus variants.
    pub const fn total_bytes(&self) -> u64 {
        self.original_bytes + self.variant_bytes
    }

    /// Bytes deduplication saved.
    pub const fn saved_bytes(&self) -> u64 {
        self.referenced_original_bytes.saturating_sub(self.original_bytes)
    }
}

/// What `backfill_variant_sizes` recorded.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct VariantSizeBackfill {
    /// Variant names whose size was recorded.
    pub recorded: Vec<String>,
    /// The bytes they add up to.
    pub bytes: u64,
    /// Variant names whose file couldn't be read.
    pub unreadable: Vec<String>,
}

/// The default age a file must reach before the orphan sweep removes it: a day, so an add still
/// inside an open host transaction is never taken for an orphan.
pub const ORPHAN_MIN_AGE_MINUTES: u64 = 1440;

/// What [`sweep_orphans`](crate::MediaLibraryApi::sweep_orphans) sweeps (Rust only): files under
/// the library's `{uuid}/` directories that no media row records, such as the file an add, a
/// `replace` or an adoption stored before its host transaction rolled back, when the background
/// cleanup that deletes it then didn't run (the process exited first, or the outcome is unknown).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrphanSweep {
    /// The disks to sweep; empty means the configured disks plus every disk a media row uses.
    pub disks: Vec<String>,
    /// Only files last modified at least this many minutes ago go.
    pub older_than_minutes: u64,
    /// Report what would go, delete nothing.
    pub dry_run: bool,
}

impl Default for OrphanSweep {
    fn default() -> Self {
        Self {
            disks: Vec::new(),
            older_than_minutes: ORPHAN_MIN_AGE_MINUTES,
            dry_run: false,
        }
    }
}

impl OrphanSweep {
    /// The default sweep: every library disk, files a day old or older.
    pub fn new() -> Self {
        Self::default()
    }

    /// Only these disks.
    #[must_use]
    pub fn on_disks<I, S>(mut self, disks: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.disks = disks.into_iter().map(Into::into).collect();
        self
    }

    /// Only files last modified at least `minutes` ago.
    #[must_use]
    pub fn older_than(mut self, minutes: u64) -> Self {
        self.older_than_minutes = minutes;
        self
    }

    /// Report, delete nothing.
    #[must_use]
    pub fn dry_run(mut self) -> Self {
        self.dry_run = true;
        self
    }
}

/// One file the orphan sweep found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrphanFile {
    /// The disk.
    pub disk: String,
    /// The path on it.
    pub path: String,
}

/// What [`sweep_orphans`](crate::MediaLibraryApi::sweep_orphans) found, and removed unless it was a
/// dry run.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct OrphanFiles {
    /// The orphaned files.
    pub files: Vec<OrphanFile>,
    /// Whether nothing was deleted.
    pub dry_run: bool,
}

/// A direct upload's state: the `media_uploads.status` column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum DirectUploadStatus {
    /// Issued, waiting for the client's upload.
    Pending,
    /// Being adopted by one request.
    Adopting,
    /// Adopted into a media row.
    Adopted,
    /// The file was refused.
    Rejected,
    /// Aborted by the client.
    Aborted,
    /// Expired before adoption.
    Expired,
}

/// How a client uploads to a ticket.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DirectUploadMethod {
    /// One `PUT` of the whole file.
    Put,
}

/// A presigned direct upload, for the client.
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct DirectUpload {
    /// The bearer secret that adopts the upload. Never logged.
    #[serde(skip)]
    pub token: String,
    /// How to upload.
    pub method: DirectUploadMethod,
    /// Where to upload.
    pub url: String,
    /// Headers the upload must send.
    pub headers: BTreeMap<String, String>,
    /// The object key.
    pub key: String,
    /// The most bytes adoption accepts.
    pub max_size: u64,
    /// Whether the signature itself caps the size (never for a single PUT).
    pub size_enforced_by_signature: bool,
    /// When the ticket expires.
    pub expires_at: laravel::time::Timestamp,
    /// The uuid the adopted media gets.
    pub media_uuid: String,
}

impl fmt::Debug for DirectUpload {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DirectUpload")
            .field("token", &"[redacted]")
            .field("method", &self.method)
            .field("url", &self.url)
            .field("key", &self.key)
            .field("max_size", &self.max_size)
            .field("expires_at", &self.expires_at)
            .field("media_uuid", &self.media_uuid)
            .finish_non_exhaustive()
    }
}

/// Where a new file's bytes come from.
#[derive(Clone, PartialEq, Eq)]
pub enum FileSource {
    /// A local file.
    Path(std::path::PathBuf),
    /// Bytes in memory, with the name they were uploaded under.
    Bytes {
        /// The bytes.
        bytes: Vec<u8>,
        /// The client's file name (a random one when `None`).
        name: Option<String>,
    },
    /// Base64 data, with or without a `data:` URI prefix.
    Base64(String),
    /// A file already on a disk, copied.
    Disk {
        /// The disk.
        disk: String,
        /// The path on it.
        path: String,
    },
    /// A remote URL, fetched through the guard.
    Url(String),
}

impl fmt::Debug for FileSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Path(path) => formatter.debug_tuple("Path").field(path).finish(),
            Self::Bytes { bytes, name } => formatter
                .debug_struct("Bytes")
                .field("len", &bytes.len())
                .field("name", name)
                .finish(),
            Self::Base64(data) => formatter.debug_tuple("Base64").field(&data.len()).finish(),
            Self::Disk { disk, path } => formatter
                .debug_struct("Disk")
                .field("disk", disk)
                .field("path", path)
                .finish(),
            Self::Url(url) => formatter
                .debug_tuple("Url")
                .field(&crate::error::describe(url))
                .finish(),
        }
    }
}

/// A file to add: the source, where it goes and how it is stored. The PHP twin's
/// `PendingFileAdd`, as a builder.
///
/// ```ignore
/// let media = media_library().await?
///     .add(AddMedia::from_path("/tmp/cat.jpg").to(post.media_owner()).to_bucket("gallery"))
///     .await?;
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct AddMedia {
    /// The bytes.
    pub source: FileSource,
    /// The owner; `None` for global media and drafts.
    pub owner: Option<package_toolkit_for_rust_laravel::reference::ModelRef>,
    /// The bucket.
    pub bucket: String,
    /// The display name (default: the file name without its extension).
    pub name: Option<String>,
    /// The stored file name (default: the sanitised client name).
    pub file_name: Option<String>,
    /// The disk (default: the bucket's, else `MEDIA_DISK`).
    pub disk: Option<String>,
    /// The variants disk.
    pub variants_disk: Option<String>,
    /// The visibility (default: the bucket's, else `MEDIA_DEFAULT_VISIBILITY`).
    pub visibility: Option<Visibility>,
    /// Custom properties.
    pub custom_properties: Option<serde_json::Value>,
    /// Add as an unbound draft.
    pub draft: bool,
    /// Queue (`Some(true)`), run (`Some(false)`) or default the variant generation.
    pub queue: Option<bool>,
}

impl AddMedia {
    fn from_source(source: FileSource) -> Self {
        Self {
            source,
            owner: None,
            bucket: "default".to_owned(),
            name: None,
            file_name: None,
            disk: None,
            variants_disk: None,
            visibility: None,
            custom_properties: None,
            draft: false,
            queue: None,
        }
    }

    /// From a local file.
    pub fn from_path(path: impl Into<std::path::PathBuf>) -> Self {
        Self::from_source(FileSource::Path(path.into()))
    }

    /// From bytes, named `name` (as the client uploaded it).
    pub fn from_bytes(bytes: impl Into<Vec<u8>>, name: impl Into<String>) -> Self {
        Self::from_source(FileSource::Bytes {
            bytes: bytes.into(),
            name: Some(name.into()),
        })
    }

    /// From a string, under a random name.
    pub fn from_string(contents: impl Into<String>) -> Self {
        Self::from_source(FileSource::Bytes {
            bytes: contents.into().into_bytes(),
            name: None,
        })
    }

    /// From base64 (a `data:` URI works too), under a random name.
    pub fn from_base64(data: impl Into<String>) -> Self {
        Self::from_source(FileSource::Base64(data.into()))
    }

    /// From a file on a disk, copied.
    pub fn from_disk(disk: impl Into<String>, path: impl Into<String>) -> Self {
        Self::from_source(FileSource::Disk {
            disk: disk.into(),
            path: path.into(),
        })
    }

    /// From a remote URL, fetched through the guard.
    pub fn from_url(url: impl Into<String>) -> Self {
        Self::from_source(FileSource::Url(url.into()))
    }

    /// For `owner`.
    #[must_use]
    pub fn to(mut self, owner: package_toolkit_for_rust_laravel::reference::ModelRef) -> Self {
        self.owner = Some(owner);
        self
    }

    /// Into `bucket`.
    #[must_use]
    pub fn to_bucket(mut self, bucket: impl Into<String>) -> Self {
        self.bucket = bucket.into();
        self
    }

    /// Into `bucket` on `disk`.
    #[must_use]
    pub fn to_bucket_on_disk(self, bucket: impl Into<String>, disk: impl Into<String>) -> Self {
        self.to_bucket(bucket).use_disk(disk)
    }

    /// With display name `name`.
    #[must_use]
    pub fn using_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Stored as `file_name` (sanitised, its extension made truthful).
    #[must_use]
    pub fn using_file_name(mut self, file_name: impl Into<String>) -> Self {
        self.file_name = Some(file_name.into());
        self
    }

    /// On `disk`.
    #[must_use]
    pub fn use_disk(mut self, disk: impl Into<String>) -> Self {
        self.disk = Some(disk.into());
        self
    }

    /// Variants on `disk`.
    #[must_use]
    pub fn storing_variants_on_disk(mut self, disk: impl Into<String>) -> Self {
        self.variants_disk = Some(disk.into());
        self
    }

    /// With `visibility`.
    #[must_use]
    pub fn with_visibility(mut self, visibility: Visibility) -> Self {
        self.visibility = Some(visibility);
        self
    }

    /// With `properties` (a JSON object).
    #[must_use]
    pub fn with_custom_properties(mut self, properties: serde_json::Value) -> Self {
        self.custom_properties = Some(properties);
        self
    }

    /// With one custom property.
    #[must_use]
    pub fn with_property(mut self, key: &str, value: serde_json::Value) -> Self {
        let mut properties = match self.custom_properties.take() {
            Some(serde_json::Value::Object(map)) => map,
            _ => serde_json::Map::new(),
        };
        properties.insert(key.to_owned(), value);
        self.custom_properties = Some(serde_json::Value::Object(properties));
        self
    }

    /// As an unbound draft: no owner until `bind_draft`.
    #[must_use]
    pub fn as_draft(mut self) -> Self {
        self.draft = true;
        self
    }

    /// Generates variants on the queue (`true`) or right away (`false`).
    #[must_use]
    pub fn on_queue(mut self, queued: bool) -> Self {
        self.queue = Some(queued);
        self
    }
}

/// Which media `usage` counts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsageFilter {
    /// Only this owner's media.
    pub owner: Option<package_toolkit_for_rust_laravel::reference::ModelRef>,
    /// Only media of this morph name.
    pub model_type: Option<String>,
    /// Only this disk.
    pub disk: Option<String>,
    /// Only this bucket.
    pub bucket: Option<String>,
}

/// Where `attach`, `copy` and `move` put a media: an owner (or none: global), a bucket, a disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaTarget {
    /// The owner; `None` for global media.
    pub owner: Option<package_toolkit_for_rust_laravel::reference::ModelRef>,
    /// The bucket.
    pub bucket: String,
    /// The disk (default: the media's own).
    pub disk: Option<String>,
}

impl MediaTarget {
    /// Global media in the `default` bucket.
    pub fn global() -> Self {
        Self {
            owner: None,
            bucket: "default".to_owned(),
            disk: None,
        }
    }

    /// `owner`'s `default` bucket.
    pub fn owner(owner: package_toolkit_for_rust_laravel::reference::ModelRef) -> Self {
        Self {
            owner: Some(owner),
            ..Self::global()
        }
    }

    /// Into `bucket`.
    #[must_use]
    pub fn bucket(mut self, bucket: impl Into<String>) -> Self {
        self.bucket = bucket.into();
        self
    }

    /// On `disk`.
    #[must_use]
    pub fn on_disk(mut self, disk: impl Into<String>) -> Self {
        self.disk = Some(disk.into());
        self
    }
}

/// What `verify` found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Integrity {
    /// The file is there and matches its checksum.
    Intact,
    /// The file is there; the row has no checksum to compare.
    Unchecked,
    /// The file is missing.
    Missing,
    /// The file doesn't match its checksum.
    Mismatched,
}

/// A direct upload to issue: the PHP twin's `PendingDirectUpload`.
#[derive(Clone, PartialEq, Eq)]
pub struct IssueDirectUpload {
    /// The client's file name.
    pub file_name: String,
    /// The size the client declares.
    pub size: u64,
    /// The owner the adopted media gets; `None` for global media and drafts.
    pub owner: Option<package_toolkit_for_rust_laravel::reference::ModelRef>,
    /// Who the ticket is issued to: only they may adopt it.
    pub actor: Option<package_toolkit_for_rust_laravel::reference::ModelRef>,
    /// The bucket.
    pub bucket: String,
    /// Adopt as a draft.
    pub draft: bool,
    /// The mime type the client declares.
    pub mime_type: Option<String>,
    /// The checksum the client declares.
    pub checksum: Option<String>,
    /// The visibility (default: the bucket's, else the config's).
    pub visibility: Option<Visibility>,
    /// The display name the media gets.
    pub name: Option<String>,
    /// Custom properties the media gets.
    pub custom_properties: Option<serde_json::Value>,
}

impl fmt::Debug for IssueDirectUpload {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("IssueDirectUpload")
            .field("file_name", &self.file_name)
            .field("size", &self.size)
            .field("owner", &self.owner)
            .field("bucket", &self.bucket)
            .field("draft", &self.draft)
            .finish_non_exhaustive()
    }
}

impl IssueDirectUpload {
    /// An upload of `file_name`, `size` bytes, as global media in the `default` bucket.
    pub fn new(file_name: impl Into<String>, size: u64) -> Self {
        Self {
            file_name: file_name.into(),
            size,
            owner: None,
            actor: None,
            bucket: "default".to_owned(),
            draft: false,
            mime_type: None,
            checksum: None,
            visibility: None,
            name: None,
            custom_properties: None,
        }
    }

    /// For `owner`.
    #[must_use]
    pub fn to(mut self, owner: package_toolkit_for_rust_laravel::reference::ModelRef) -> Self {
        self.owner = Some(owner);
        self
    }

    /// Into `bucket`.
    #[must_use]
    pub fn to_bucket(mut self, bucket: impl Into<String>) -> Self {
        self.bucket = bucket.into();
        self
    }

    /// Issued to `actor`: adoption checks it.
    #[must_use]
    pub fn by(mut self, actor: package_toolkit_for_rust_laravel::reference::ModelRef) -> Self {
        self.actor = Some(actor);
        self
    }

    /// Adopted as a draft.
    #[must_use]
    pub fn as_draft(mut self) -> Self {
        self.draft = true;
        self
    }

    /// Declares the mime type.
    #[must_use]
    pub fn mime_type(mut self, mime_type: impl Into<String>) -> Self {
        self.mime_type = Some(mime_type.into());
        self
    }

    /// Declares the checksum adoption verifies.
    #[must_use]
    pub fn checksum(mut self, checksum: impl Into<String>) -> Self {
        self.checksum = Some(checksum.into());
        self
    }

    /// With `visibility`.
    #[must_use]
    pub fn with_visibility(mut self, visibility: Visibility) -> Self {
        self.visibility = Some(visibility);
        self
    }

    /// With display name `name`.
    #[must_use]
    pub fn using_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// With custom properties.
    #[must_use]
    pub fn with_custom_properties(mut self, properties: serde_json::Value) -> Self {
        self.custom_properties = Some(properties);
        self
    }
}

/// Who adopts a ticket and what it must target.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Adoption {
    /// The adopting actor (checked against the ticket's).
    pub actor: Option<package_toolkit_for_rust_laravel::reference::ModelRef>,
    /// The owner the route expects, when it checks one.
    pub expected_owner: Option<package_toolkit_for_rust_laravel::reference::ModelRef>,
    /// The bucket the route expects, when it checks one.
    pub expected_bucket: Option<String>,
}

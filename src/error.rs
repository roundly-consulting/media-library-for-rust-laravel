//! The crate's one error type, with the PHP twin's exception messages.

use std::fmt;

use laravel::errors::Status;
use serde::{Deserialize, Serialize};

/// Everything the media library can fail with. Each variant is one of the PHP twin's exceptions
/// (named in its doc), with the same message.
#[derive(Debug, thiserror::Error, Status)]
#[non_exhaustive]
pub enum MediaError {
    /// `ChecksumMismatch`: the stored bytes drifted from the recorded checksum.
    #[error(
        "The stored file for media [{uuid}] no longer matches its recorded checksum. The file may be corrupted or was modified outside the media library."
    )]
    // 500, as the PHP twin's stream route answers (a plain runtime exception there).
    #[status(500)]
    ChecksumMismatch {
        /// The media's uuid.
        uuid: String,
    },

    /// `DirectUploadActorMismatch`.
    #[error("This direct upload was issued for another actor.")]
    #[status(403)]
    DirectUploadActorMismatch,

    /// `DirectUploadExpired`.
    #[error("This direct upload has expired. Issue a new one.")]
    #[status(410)]
    DirectUploadExpired,

    /// `DirectUploadIncomplete`: the file isn't in storage yet, or another request is adopting it.
    #[error("{}", match reason {
        IncompleteReason::Missing => "The uploaded file is not in storage yet.",
        IncompleteReason::Claimed => "This direct upload is being adopted by another request.",
    })]
    #[status(409)]
    DirectUploadIncomplete {
        /// Why the upload can't be adopted yet.
        reason: IncompleteReason,
    },

    /// `DirectUploadNotFound`.
    #[error("No direct upload matches this token, or it was rejected or aborted.")]
    #[status(404)]
    DirectUploadNotFound,

    /// `DirectUploadsNotSupported::disabled()`.
    #[error("Direct uploads are disabled. Turn on MEDIA_DIRECT_UPLOADS_ENABLED.")]
    #[status(422)]
    DirectUploadsDisabled,

    /// `DirectUploadsNotSupported::disk()`: the disk can't presign an upload.
    #[error("The [{disk}] disk cannot {what}.")]
    #[status(422)]
    DirectUploadsNotSupported {
        /// The disk.
        disk: String,
        /// What it can't do, such as `presign uploads`.
        what: String,
    },

    /// `DirectUploadsNotSupported::crossDisk()`.
    #[error("An upload on the [{from}] disk cannot be moved to the [{to}] disk inside storage.")]
    #[status(422)]
    DirectUploadCrossDisk {
        /// The staging disk.
        from: String,
        /// The media's disk.
        to: String,
    },

    /// `DirectUploadsNotSupported::notAdoptable()`.
    #[error("[{path}] is not under the staging prefix or an adoptable prefix, or a media already uses it.")]
    #[status(422)]
    NotAdoptable {
        /// The path asked for.
        path: String,
    },

    /// `DirectUploadTargetMismatch`: the ticket was issued for another owner or bucket.
    #[error("{}", match mismatched {
        TargetMismatch::Owner => "This direct upload was issued for another owner.",
        TargetMismatch::Bucket => "This direct upload was issued for another bucket.",
    })]
    #[status(403)]
    DirectUploadTargetMismatch {
        /// What differs.
        mismatched: TargetMismatch,
    },

    /// `DiskDoesNotExist`.
    #[error("Disk [{disk}] is not configured. Add it to the filesystems config before using it for media.")]
    #[status(500)]
    DiskDoesNotExist {
        /// The disk name.
        disk: String,
    },

    /// `DiskHasNoPublicUrl`.
    #[error("The [{disk}] disk has no public URL; set one, or serve its media through the signed streaming route.")]
    #[status(500)]
    DiskHasNoPublicUrl {
        /// The disk name.
        disk: String,
    },

    /// `DraftMediaExpired`.
    #[error("Draft media for token [{token}] has expired and can no longer be bound.")]
    #[status(410)]
    DraftMediaExpired {
        /// The draft token.
        token: String,
    },

    /// `DraftMediaNotFound`.
    #[error("No draft media exists for token [{token}], or it has already been bound.")]
    #[status(404)]
    DraftMediaNotFound {
        /// The draft token.
        token: String,
    },

    /// `FileCannotBeWritten`.
    #[error("The file [{path}] could not be written to disk [{disk}].")]
    #[status(500)]
    FileCannotBeWritten {
        /// The path.
        path: String,
        /// The disk.
        disk: String,
    },

    /// `FileDoesNotExist`.
    #[error("{}", match disk {
        Some(disk) => format!("The file [{path}] does not exist on disk [{disk}]."),
        None => format!("The file at path [{path}] does not exist or is not readable."),
    })]
    #[status(404)]
    FileDoesNotExist {
        /// The path.
        path: String,
        /// The disk, when the file was looked for on one.
        disk: Option<String>,
    },

    /// `FileUnacceptableForBucket`: the bucket's rules refuse the file.
    #[error("{rejection}")]
    #[status(422)]
    FileUnacceptableForBucket {
        /// What the bucket refused, and why.
        rejection: BucketRejection,
    },

    /// `InvalidBase64Data`.
    #[error("The provided string is not valid base64-encoded data.")]
    #[status(422)]
    InvalidBase64Data,

    /// `InvalidVariant`: a variant that doesn't exist, or an image that can't be decoded.
    #[error("{problem}")]
    #[status(422)]
    InvalidVariant {
        /// What is wrong.
        problem: VariantProblem,
    },

    /// `InvalidVisibility`.
    #[error("Media visibility must be [public] or [private], [{visibility}] given.")]
    #[status(422)]
    InvalidVisibility {
        /// The value given.
        visibility: String,
    },

    /// `MediaCannotBeStreamed`: private media has no public URL.
    #[error("Private media has no public URL. Use temporary_url() to obtain a signed or presigned URL.")]
    #[status(403)]
    MediaCannotBeStreamed,

    /// `MediaDoesNotBelongToModel`.
    #[error("Media [{uuid}] does not belong to [{owner}].")]
    #[status(403)]
    MediaDoesNotBelongToModel {
        /// The media's uuid.
        uuid: String,
        /// `morph#key` of the model.
        owner: String,
    },

    /// `MediaIsNotAnImage`.
    #[error("Responsive images can only be generated for image media; media [{uuid}] is not an image.")]
    #[status(422)]
    MediaIsNotAnImage {
        /// The media's uuid.
        uuid: String,
    },

    /// `MediaOwnerNotSaved`.
    #[error("Media cannot belong to a [{model}] that has not been saved; save it first.")]
    #[status(422)]
    MediaOwnerNotSaved {
        /// The model's morph name.
        model: String,
    },

    /// `RemoteFileRejected` / `RemoteFileUnavailable`: a remote URL was refused or failed.
    #[error("{0}")]
    #[status(422)]
    Remote(RemoteFetchFailed),

    /// `TemporaryUrlNotSupported`.
    #[error(
        "The [{disk}] disk cannot produce a temporary URL and the signed streaming route is disabled. Turn on MEDIA_STREAM_ENABLED or use a disk that presigns."
    )]
    #[status(500)]
    TemporaryUrlNotSupported {
        /// The disk.
        disk: String,
    },

    /// `TooManyPendingDirectUploads`.
    #[error("There are already {limit} pending direct uploads for this owner.")]
    #[status(429)]
    TooManyPendingDirectUploads {
        /// The configured limit.
        limit: u64,
    },

    /// `VariantDriverUnavailable`: the image driver can't run.
    #[error("The image driver cannot run: {reason}.")]
    #[status(500)]
    VariantDriverUnavailable {
        /// Why.
        reason: String,
    },

    /// A model this crate needs isn't registered with the provider.
    #[error(
        "The model [{morph}] isn't registered with the media library; add it with MediaLibraryServiceProvider::model."
    )]
    #[status(500)]
    UnknownModel {
        /// The morph name stored on the media.
        morph: String,
    },

    /// A framework error: the database, a disk or the queue failed.
    #[error("{0}")]
    #[status(500)]
    Framework(laravel::Error),
}

impl From<laravel::Error> for MediaError {
    fn from(error: laravel::Error) -> Self {
        match error.downcast_ref::<laravel::storage::NotFound>() {
            Some(missing) => Self::FileDoesNotExist {
                path: missing.path().to_owned(),
                disk: None,
            },
            None => Self::Framework(error),
        }
    }
}

/// Why a direct upload can't be adopted yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IncompleteReason {
    /// The file isn't in storage yet.
    Missing,
    /// Another request is adopting it right now.
    Claimed,
}

/// What a direct upload's target differs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetMismatch {
    /// It was issued for another owner.
    Owner,
    /// It was issued for another bucket.
    Bucket,
}

/// What a bucket refused, with the PHP twin's messages.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum BucketRejection {
    /// The mime type isn't in the bucket's list.
    MimeType {
        /// The bucket.
        bucket: String,
        /// The sniffed type.
        mime_type: String,
    },
    /// The file is larger than the bucket's (or the package's) limit.
    TooLarge {
        /// The bucket.
        bucket: String,
        /// The file's size.
        size: u64,
        /// The limit.
        max_bytes: u64,
    },
    /// The image's dimensions are outside the bucket's bounds, or unreadable.
    Dimensions {
        /// The bucket.
        bucket: String,
        /// `WxH`, or `None` when the image couldn't be read.
        actual: Option<(u32, u32)>,
    },
    /// The bytes don't match the checksum declared for the upload.
    Checksum {
        /// The bucket.
        bucket: String,
    },
    /// The bucket's owner was deleted.
    OwnerGone {
        /// The bucket.
        bucket: String,
    },
}

impl fmt::Display for BucketRejection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MimeType { bucket, mime_type } => {
                write!(
                    formatter,
                    "The mime type [{mime_type}] is not accepted by media bucket [{bucket}]."
                )
            }
            Self::TooLarge {
                bucket,
                size,
                max_bytes,
            } => write!(
                formatter,
                "The file ({size} bytes) is larger than the {max_bytes}-byte limit of media bucket [{bucket}]."
            ),
            Self::Dimensions { bucket, actual } => {
                let actual = actual.map_or_else(
                    || "unreadable".to_owned(),
                    |(width, height)| format!("{width}x{height}"),
                );
                write!(
                    formatter,
                    "The image dimensions ({actual}) are outside the dimensions media bucket [{bucket}] accepts."
                )
            }
            Self::Checksum { bucket } => write!(
                formatter,
                "The uploaded file does not match the checksum declared for media bucket [{bucket}]."
            ),
            Self::OwnerGone { bucket } => write!(formatter, "The owner of media bucket [{bucket}] no longer exists."),
        }
    }
}

/// What is wrong with a variant, with the PHP twin's messages.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum VariantProblem {
    /// No variant of that name is registered for the media.
    Unknown {
        /// The name asked for.
        name: String,
    },
    /// The driver can't write the format.
    UnsupportedFormat {
        /// The driver.
        driver: String,
        /// The format.
        format: String,
    },
    /// The fit mode isn't one of the known ones.
    FitMode {
        /// The mode given.
        mode: String,
    },
    /// The quality is outside 1–100.
    Quality {
        /// The quality given.
        quality: i64,
    },
    /// Vector and document types are never decoded.
    NotRaster {
        /// The mime type.
        mime_type: String,
    },
    /// The image is larger than `MEDIA_MAX_IMAGE_PIXELS`.
    TooManyPixels {
        /// Its width.
        width: u32,
        /// Its height.
        height: u32,
        /// The cap.
        max_pixels: u64,
    },
    /// The bytes didn't decode.
    Undecodable {
        /// The decoder's reason.
        reason: String,
    },
}

impl fmt::Display for VariantProblem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown { name } => {
                write!(
                    formatter,
                    "There is no variant named [{name}] registered for this media."
                )
            }
            Self::UnsupportedFormat { driver, format } => {
                write!(
                    formatter,
                    "The [{driver}] image driver cannot produce the [{format}] format."
                )
            }
            Self::FitMode { mode } => write!(formatter, "[{mode}] is not a valid variant fit mode."),
            Self::Quality { quality } => {
                write!(
                    formatter,
                    "Variant quality must be between 1 and 100, [{quality}] given."
                )
            }
            Self::NotRaster { mime_type } => write!(
                formatter,
                "Images of type [{mime_type}] are never decoded; only raster images get variants and placeholders."
            ),
            Self::TooManyPixels {
                width,
                height,
                max_pixels,
            } => write!(
                formatter,
                "The image is {width}x{height}, more than the {max_pixels} pixels the package decodes (MEDIA_MAX_IMAGE_PIXELS)."
            ),
            Self::Undecodable { reason } => write!(formatter, "The image could not be decoded: {reason}."),
        }
    }
}

/// Why a remote fetch was refused or failed: the PHP twin's `RemoteFetchReason`, with the same
/// wire values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteFetchReason {
    /// Not an absolute http(s) URL.
    InvalidUrl,
    /// Another scheme than http or https.
    Scheme,
    /// A user name or password in the URL.
    Credentials,
    /// A host that isn't a dotted quad, a bracketed IPv6 address or a domain name.
    NonCanonicalHost,
    /// A private, loopback, link-local or reserved destination.
    Blocked,
    /// A port the configuration doesn't allow.
    Port,
    /// The host didn't resolve.
    Unresolved,
    /// More redirects than allowed.
    TooManyRedirects,
    /// More bytes than allowed.
    TooLarge,
    /// The connection couldn't be pinned to the vetted address.
    CannotPin,
    /// An HTTP error status.
    Status,
    /// The TLS certificate didn't verify.
    Tls,
    /// The connection failed.
    Connection,
    /// The fetch ran out of time.
    Timeout,
}

impl RemoteFetchReason {
    /// The wire value, such as `non_canonical_host`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidUrl => "invalid_url",
            Self::Scheme => "scheme",
            Self::Credentials => "credentials",
            Self::NonCanonicalHost => "non_canonical_host",
            Self::Blocked => "blocked",
            Self::Port => "port",
            Self::Unresolved => "unresolved",
            Self::TooManyRedirects => "too_many_redirects",
            Self::TooLarge => "too_large",
            Self::CannotPin => "cannot_pin",
            Self::Status => "status",
            Self::Tls => "tls",
            Self::Connection => "connection",
            Self::Timeout => "timeout",
        }
    }
}

/// A refused (`RemoteFileRejected`) or failed (`RemoteFileUnavailable`) remote fetch. The URL in
/// the message is redacted: credentials become `***` and control characters `?`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteFetchFailed {
    message: String,
    reason: RemoteFetchReason,
    retryable: bool,
    status: Option<u16>,
    retry_after: Option<u64>,
}

impl fmt::Display for RemoteFetchFailed {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl RemoteFetchFailed {
    /// Why it failed.
    pub const fn reason(&self) -> RemoteFetchReason {
        self.reason
    }

    /// Whether trying again later may work (`RemoteFileUnavailable`), or never will (`RemoteFileRejected`).
    pub const fn retryable(&self) -> bool {
        self.retryable
    }

    /// The HTTP status, for [`RemoteFetchReason::Status`].
    pub const fn status(&self) -> Option<u16> {
        self.status
    }

    /// The `Retry-After` seconds of a 429 or 503 answer.
    pub const fn retry_after(&self) -> Option<u64> {
        self.retry_after
    }

    fn rejected(reason: RemoteFetchReason, message: String) -> Self {
        Self {
            message,
            reason,
            retryable: false,
            status: None,
            retry_after: None,
        }
    }

    fn unavailable(reason: RemoteFetchReason, message: String) -> Self {
        Self {
            message,
            reason,
            retryable: true,
            status: None,
            retry_after: None,
        }
    }

    pub(crate) fn invalid_url(url: &str) -> Self {
        Self::rejected(
            RemoteFetchReason::InvalidUrl,
            format!(
                "The remote URL [{}] is not an absolute http or https URL.",
                describe(url)
            ),
        )
    }

    pub(crate) fn unsupported_scheme(url: &str) -> Self {
        Self::rejected(
            RemoteFetchReason::Scheme,
            format!(
                "Only http and https URLs can be fetched or added as media, [{}] given.",
                describe(url)
            ),
        )
    }

    pub(crate) fn credentials(url: &str) -> Self {
        Self::rejected(
            RemoteFetchReason::Credentials,
            format!(
                "The remote URL [{}] carries a user name or password, which is never sent.",
                describe(url)
            ),
        )
    }

    pub(crate) fn non_canonical_host(url: &str) -> Self {
        Self::rejected(
            RemoteFetchReason::NonCanonicalHost,
            format!(
                "The host of the remote URL [{}] is not in canonical form: a dotted-quad IPv4 address, a bracketed IPv6 address or a domain name.",
                describe(url)
            ),
        )
    }

    pub(crate) fn private_address(url: &str) -> Self {
        Self::rejected(
            RemoteFetchReason::Blocked,
            format!(
                "The remote file [{}] points at a private, loopback, link-local or reserved network address. Allow trusted internal hosts with MEDIA_REMOTE_ALLOWED_PRIVATE_HOSTS.",
                describe(url)
            ),
        )
    }

    pub(crate) fn blocked_port(url: &str) -> Self {
        Self::rejected(
            RemoteFetchReason::Port,
            format!(
                "The remote URL [{}] uses a port that is not allowed (MEDIA_REMOTE_ALLOWED_PORTS).",
                describe(url)
            ),
        )
    }

    pub(crate) fn unresolvable(url: &str) -> Self {
        Self::unavailable(
            RemoteFetchReason::Unresolved,
            format!("The host of the remote URL [{}] could not be resolved.", describe(url)),
        )
    }

    pub(crate) fn too_many_redirects(url: &str, max: u64) -> Self {
        Self::rejected(
            RemoteFetchReason::TooManyRedirects,
            format!("The remote file [{}] redirected more than {max} times.", describe(url)),
        )
    }

    pub(crate) fn too_large(url: &str, max_bytes: u64) -> Self {
        Self::rejected(
            RemoteFetchReason::TooLarge,
            format!(
                "The remote file [{}] is larger than the {max_bytes}-byte limit.",
                describe(url)
            ),
        )
    }

    pub(crate) fn rejected_status(url: &str, status: u16) -> Self {
        let mut failed = Self::rejected(
            RemoteFetchReason::Status,
            format!("The remote file [{}] answered HTTP {status}.", describe(url)),
        );
        failed.status = Some(status);
        failed
    }

    pub(crate) fn failed_status(url: &str, status: u16, retry_after: Option<u64>) -> Self {
        let mut failed = Self::unavailable(
            RemoteFetchReason::Status,
            format!("The remote file [{}] answered HTTP {status}.", describe(url)),
        );
        failed.status = Some(status);
        failed.retry_after = retry_after;
        failed
    }

    pub(crate) fn tls_failed(url: &str) -> Self {
        Self::rejected(
            RemoteFetchReason::Tls,
            format!(
                "The TLS certificate of the remote file [{}] could not be verified.",
                describe(url)
            ),
        )
    }

    pub(crate) fn connection_failed(url: &str) -> Self {
        Self::unavailable(
            RemoteFetchReason::Connection,
            format!("The remote file [{}] could not be reached.", describe(url)),
        )
    }

    pub(crate) fn timed_out(url: &str, seconds: f64) -> Self {
        let rounded = (seconds * 1000.0).round() / 1000.0;
        Self::unavailable(
            RemoteFetchReason::Timeout,
            format!(
                "The remote file [{}] did not answer within {rounded} seconds.",
                describe(url)
            ),
        )
    }
}

impl From<RemoteFetchFailed> for MediaError {
    fn from(failed: RemoteFetchFailed) -> Self {
        Self::Remote(failed)
    }
}

const MAX_URL_LENGTH: usize = 2048;

/// The URL as an error message may show it: credentials as `***`, control characters as `?`, and
/// at most 2048 bytes. Mirrors `RemoteFetchFailed::describe` in the PHP twin.
pub(crate) fn describe(url: &str) -> String {
    let mut url = url.to_owned();
    if let Some(authority) = url.find("://") {
        let start = authority + 3;
        let rest = &url[start..];
        let has_password =
            !rest.starts_with('[') && starts_with_colon_before_delimiters(rest) && !looks_like_port(rest);
        let at = if has_password {
            rest.rfind('@')
        } else {
            let cut = rest.find(['/', '?', '#']).unwrap_or(rest.len());
            rest[..cut].rfind('@')
        };
        if let Some(at) = at {
            url = format!("{}***{}", &url[..start], &rest[at..]);
        }
    }
    let url: String = url
        .chars()
        .map(|character| if character.is_ascii_control() { '?' } else { character })
        .collect();
    if url.len() > MAX_URL_LENGTH {
        let mut end = MAX_URL_LENGTH;
        while !url.is_char_boundary(end) {
            end -= 1;
        }
        return format!("{}…", &url[..end]);
    }
    url
}

/// `/^[^\/?#@]*:/`
fn starts_with_colon_before_delimiters(rest: &str) -> bool {
    for character in rest.chars() {
        match character {
            ':' => return true,
            '/' | '?' | '#' | '@' => return false,
            _ => {}
        }
    }
    false
}

/// `/^[^\/?#@:]*:[0-9]*([\/?#]|$)/`
fn looks_like_port(rest: &str) -> bool {
    let Some(colon) = rest.find(['/', '?', '#', '@', ':']) else {
        return false;
    };
    if rest.as_bytes().get(colon) != Some(&b':') {
        return false;
    }
    let after = &rest[colon + 1..];
    let digits = after.bytes().take_while(u8::is_ascii_digit).count();
    matches!(after.as_bytes().get(digits), None | Some(b'/' | b'?' | b'#'))
}

impl RemoteFetchFailed {
    /// `RemoteFileRejected::unresolvableHost`: `add_from_url` refuses a host it can't resolve.
    pub(crate) fn unresolvable_rejected(url: &str) -> Self {
        Self::rejected(
            RemoteFetchReason::Unresolved,
            format!("The host of the remote file [{}] could not be resolved.", describe(url)),
        )
    }
}

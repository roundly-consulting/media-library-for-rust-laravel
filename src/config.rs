//! The package's settings: one `MEDIA_*` variable per leaf of the PHP twin's `config/media.php`.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use laravel::config::{Env, Section};
use package_toolkit_for_rust_laravel::config::{ConfigError, Ranged};

use crate::data::Visibility;

/// The longest a minutes setting may be: 100 years. Each one is added to the current time, and a
/// longer span overflows the calendar and panics.
pub const MAX_MINUTES: i64 = 52_596_000;

/// Media Library settings, read from the environment.
///
/// Every value is read strictly, as the PHP twin's `MediaConfig` does: a value that isn't set takes
/// its default, and a junk value stops the application at boot. Override fields in code with
/// `config.section_mut::<MediaConfig>()` in `with_config`.
#[derive(Clone, Debug, Section)]
#[allow(clippy::struct_excessive_bools)] // one flag per PHP setting, read from the environment
pub struct MediaConfig {
    /// Default disk for originals (`MEDIA_DISK`).
    #[env("MEDIA_DISK", default = "public")]
    pub disk: String,

    /// Default disk for variants; unset means the original's disk (`MEDIA_VARIANTS_DISK`).
    #[env("MEDIA_VARIANTS_DISK")]
    pub variants_disk: Option<String>,

    /// Queue variants unless a variant opts out with `non_queued()` (`MEDIA_QUEUE_VARIANTS_BY_DEFAULT`).
    #[env("MEDIA_QUEUE_VARIANTS_BY_DEFAULT", default = false)]
    pub queue_variants_by_default: bool,

    /// Queue connection for variant jobs; unset means the default (`MEDIA_QUEUE_CONNECTION`).
    #[env("MEDIA_QUEUE_CONNECTION")]
    pub queue_connection: Option<String>,

    /// Queue for variant jobs; unset means the default (`MEDIA_QUEUE`).
    #[env("MEDIA_QUEUE")]
    pub queue_name: Option<String>,

    /// `imagick` or `gd` (`MEDIA_IMAGE_DRIVER`). Kept for environment parity with the PHP twin:
    /// both select the built-in driver.
    #[env("MEDIA_IMAGE_DRIVER", default = "imagick")]
    pub image_driver: ImageDriverName,

    /// The largest image, in pixels, decoded for variants and placeholders; `none` for no cap
    /// (`MEDIA_MAX_IMAGE_PIXELS`).
    #[env("MEDIA_MAX_IMAGE_PIXELS", default = "50000000")]
    pub max_image_pixels: Limit,

    /// Default jpg quality, 1–100 (`MEDIA_VARIANT_QUALITY`).
    #[env("MEDIA_VARIANT_QUALITY", default = "75")]
    pub variant_quality: Ranged<1, 100>,

    /// Flatten colour for transparent images turned into jpg, and `fill` padding (`MEDIA_VARIANT_BACKGROUND`).
    #[env("MEDIA_VARIANT_BACKGROUND", default = "#ffffff")]
    pub variant_background: String,

    /// A URL for an un-generated variant falls back to the original instead of failing
    /// (`MEDIA_URL_FALLBACK_TO_ORIGINAL`).
    #[env("MEDIA_URL_FALLBACK_TO_ORIGINAL", default = false)]
    pub url_fallback_to_original: bool,

    /// Default lifetime of temporary URLs, in minutes, 1 to [`MAX_MINUTES`] (`MEDIA_TEMPORARY_URL_DEFAULT_LIFETIME`).
    #[env("MEDIA_TEMPORARY_URL_DEFAULT_LIFETIME", default = "5")]
    pub temporary_url_default_lifetime: Ranged<1, MAX_MINUTES>,

    /// Whether the signed streaming route serves media (`MEDIA_STREAM_ENABLED`).
    #[env("MEDIA_STREAM_ENABLED", default = true)]
    pub stream_enabled: bool,

    /// The streaming route's path prefix (`MEDIA_STREAM_ROUTE_PREFIX`).
    #[env("MEDIA_STREAM_ROUTE_PREFIX", default = "media")]
    pub stream_route_prefix: String,

    /// Default visibility of new media, `public` or `private` (`MEDIA_DEFAULT_VISIBILITY`).
    #[env("MEDIA_DEFAULT_VISIBILITY", default = "public")]
    pub default_visibility: Visibility,

    /// The package-level size cap in bytes; `none` for no cap (`MEDIA_MAX_FILE_SIZE`).
    #[env("MEDIA_MAX_FILE_SIZE", default = "268435456")]
    pub max_file_size: Limit,

    /// Direct uploads to presigned URLs (`MEDIA_DIRECT_UPLOADS_ENABLED`).
    #[env("MEDIA_DIRECT_UPLOADS_ENABLED", default = false)]
    pub direct_uploads_enabled: bool,

    /// Where tickets upload to before adoption (`MEDIA_DIRECT_UPLOADS_STAGING_PREFIX`).
    #[env("MEDIA_DIRECT_UPLOADS_STAGING_PREFIX", default = "_uploads/")]
    pub direct_uploads_staging_prefix: String,

    /// The disk tickets upload to; unset means the media's own disk (`MEDIA_DIRECT_UPLOADS_STAGING_DISK`).
    #[env("MEDIA_DIRECT_UPLOADS_STAGING_DISK")]
    pub direct_uploads_staging_disk: Option<String>,

    /// Minutes a ticket and its signed URL live, 1 to [`MAX_MINUTES`] (`MEDIA_DIRECT_UPLOADS_TTL`).
    #[env("MEDIA_DIRECT_UPLOADS_TTL", default = "15")]
    pub direct_uploads_ttl: Ranged<1, MAX_MINUTES>,

    /// Pending tickets per owner (or actor), at least 1 (`MEDIA_DIRECT_UPLOADS_MAX_PENDING_PER_OWNER`).
    #[env("MEDIA_DIRECT_UPLOADS_MAX_PENDING_PER_OWNER", default = "20")]
    pub direct_uploads_max_pending_per_owner: Ranged<1, { i64::MAX }>,

    /// Bytes read to sniff an uploaded file's type, at least 512 (`MEDIA_DIRECT_UPLOADS_SNIFF_BYTES`).
    #[env("MEDIA_DIRECT_UPLOADS_SNIFF_BYTES", default = "65536")]
    pub direct_uploads_sniff_bytes: Ranged<512, { i64::MAX }>,

    /// The largest uploaded image whose bytes are read for its dimensions and placeholders
    /// (`MEDIA_DIRECT_UPLOADS_PROBE_MAX_BYTES`).
    #[env("MEDIA_DIRECT_UPLOADS_PROBE_MAX_BYTES", default = "16777216")]
    pub direct_uploads_probe_max_bytes: Ranged<0, { i64::MAX }>,

    /// Minutes after expiry before `media:prune-uploads` clears a ticket, at most [`MAX_MINUTES`]
    /// (`MEDIA_DIRECT_UPLOADS_PRUNE_GRACE`).
    #[env("MEDIA_DIRECT_UPLOADS_PRUNE_GRACE", default = "60")]
    pub direct_uploads_prune_grace: Ranged<0, MAX_MINUTES>,

    /// Prefixes `adopt_from_disk` accepts besides the staging prefix (`MEDIA_DIRECT_UPLOADS_ADOPTABLE_PREFIXES`).
    #[env("MEDIA_DIRECT_UPLOADS_ADOPTABLE_PREFIXES", separator = ",")]
    pub direct_uploads_adoptable_prefixes: Vec<String>,

    /// Hold buckets without their own mime list, and global adds, to the default list
    /// (`MEDIA_MIME_TYPES_STRICT`).
    #[env("MEDIA_MIME_TYPES_STRICT", default = false)]
    pub mime_types_strict: bool,

    /// The types strict mode accepts; empty means the built-in list (`MEDIA_MIME_TYPES_DEFAULT`).
    #[env("MEDIA_MIME_TYPES_DEFAULT", separator = ",")]
    pub mime_types_default: Vec<String>,

    /// Extra request headers sent to a remote URL's own origin, as a JSON object (`MEDIA_REMOTE_HEADERS`).
    #[env(with = remote_headers)]
    pub remote_headers: RemoteHeaders,

    /// The time budget of one remote fetch, in seconds, at least 1 (`MEDIA_REMOTE_TIMEOUT`).
    #[env("MEDIA_REMOTE_TIMEOUT", default = "30")]
    pub remote_timeout: Ranged<1, { i64::MAX }>,

    /// The byte cap of `remote().fetch()`, at least 1 (`MEDIA_REMOTE_FETCH_MAX_BYTES`).
    #[env("MEDIA_REMOTE_FETCH_MAX_BYTES", default = "5000000")]
    pub remote_fetch_max_bytes: Ranged<1, { i64::MAX }>,

    /// Redirects a fetch follows; 0 follows none (`MEDIA_REMOTE_MAX_REDIRECTS`).
    #[env("MEDIA_REMOTE_MAX_REDIRECTS", default = "5")]
    pub remote_max_redirects: Ranged<0, { i64::MAX }>,

    /// The ports a remote URL may use; empty means any port 1–65535 (`MEDIA_REMOTE_ALLOWED_PORTS`).
    #[env("MEDIA_REMOTE_ALLOWED_PORTS", separator = ",")]
    pub remote_allowed_ports: Vec<String>,

    /// Send `remote_headers` to another origin a redirect points at (`MEDIA_REMOTE_FORWARD_HEADERS_ON_REDIRECT`).
    #[env("MEDIA_REMOTE_FORWARD_HEADERS_ON_REDIRECT", default = false)]
    pub remote_forward_headers_on_redirect: bool,

    /// Refuse private, loopback, link-local and reserved destinations (`MEDIA_REMOTE_BLOCK_PRIVATE_NETWORKS`).
    #[env("MEDIA_REMOTE_BLOCK_PRIVATE_NETWORKS", default = true)]
    pub remote_block_private_networks: bool,

    /// Host names, addresses and ranges exempt from the guard (`MEDIA_REMOTE_ALLOWED_PRIVATE_HOSTS`).
    #[env("MEDIA_REMOTE_ALLOWED_PRIVATE_HOSTS", separator = ",")]
    pub remote_allowed_private_hosts: Vec<String>,

    /// Reuse storage for identical bytes on the same disk with the same visibility (`MEDIA_DEDUPLICATE`).
    #[env("MEDIA_DEDUPLICATE", default = true)]
    pub deduplicate: bool,

    /// Who may share a stored original: `global`, `owner` or `path_prefix` (`MEDIA_DEDUPLICATE_SCOPE`).
    #[env("MEDIA_DEDUPLICATE_SCOPE", default = "global")]
    pub deduplicate_scope: DeduplicateScope,

    /// The checksum algorithm (`MEDIA_CHECKSUM_ALGORITHM`).
    #[env("MEDIA_CHECKSUM_ALGORITHM", default = "sha256")]
    pub checksum_algorithm: ChecksumAlgorithm,

    /// Re-hash the original on read and refuse drifted bytes (`MEDIA_VERIFY_CHECKSUM_ON_READ`).
    #[env("MEDIA_VERIFY_CHECKSUM_ON_READ", default = false)]
    pub verify_checksum_on_read: bool,

    /// Compute a `ThumbHash` placeholder on add (`MEDIA_PLACEHOLDERS_THUMBHASH`).
    #[env("MEDIA_PLACEHOLDERS_THUMBHASH", default = true)]
    pub placeholders_thumbhash: bool,

    /// Compute a `BlurHash` placeholder on add (`MEDIA_PLACEHOLDERS_BLURHASH`).
    #[env("MEDIA_PLACEHOLDERS_BLURHASH", default = true)]
    pub placeholders_blurhash: bool,

    /// The responsive `srcset` width ladder (`MEDIA_RESPONSIVE_WIDTHS`).
    #[env("MEDIA_RESPONSIVE_WIDTHS", separator = ",", default = ["320", "640", "960", "1280", "1920"]
        .map(str::to_owned)
        .to_vec())]
    pub responsive_widths: Vec<String>,

    /// Minutes before an unbound draft is prunable, 1 to [`MAX_MINUTES`] (`MEDIA_DRAFTS_TTL`).
    #[env("MEDIA_DRAFTS_TTL", default = "1440")]
    pub drafts_ttl: Ranged<1, MAX_MINUTES>,

    /// Rewrite public URLs onto a CDN host (`MEDIA_CDN_ENABLED`).
    #[env("MEDIA_CDN_ENABLED", default = false)]
    pub cdn_enabled: bool,

    /// The CDN base URL (`MEDIA_CDN_URL`).
    #[env("MEDIA_CDN_URL")]
    pub cdn_base_url: Option<String>,

    /// Append `?v={updated_at}` to CDN URLs (`MEDIA_CDN_CACHE_BUST`).
    #[env("MEDIA_CDN_CACHE_BUST", default = true)]
    pub cdn_cache_bust: bool,

    /// Limit CDN rewriting to these disks; empty means every disk (`MEDIA_CDN_DISKS`).
    #[env("MEDIA_CDN_DISKS", separator = ",")]
    pub cdn_disks: Vec<String>,

    /// Run the package's migrations; turn off to copy and edit them (`MEDIA_RUN_MIGRATIONS`).
    #[env("MEDIA_RUN_MIGRATIONS", default = true)]
    pub run_migrations: bool,
}

/// The built-in strict-mode list: documents and media a browser can't run (no HTML, SVG, XML or
/// script), as the PHP twin's `MediaConfig::DEFAULT_MIME_TYPES`.
pub const DEFAULT_MIME_TYPES: &[&str] = &[
    "image/jpeg",
    "image/png",
    "image/gif",
    "image/webp",
    "image/avif",
    "image/heic",
    "image/heif",
    "application/pdf",
    "text/plain",
    "text/csv",
    "audio/mpeg",
    "audio/mp4",
    "audio/ogg",
    "audio/wav",
    "audio/x-wav",
    "video/mp4",
    "video/webm",
    "video/quicktime",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    "application/vnd.openxmlformats-officedocument.presentationml.presentation",
];

impl MediaConfig {
    /// The staging prefix, trimmed of slashes and ending in one.
    pub fn staging_prefix(&self) -> String {
        format!("{}/", self.direct_uploads_staging_prefix.trim_matches('/'))
    }

    /// The prefixes `adopt_from_disk` accepts besides the staging prefix, each ending in a slash.
    pub fn adoptable_prefixes(&self) -> Vec<String> {
        self.direct_uploads_adoptable_prefixes
            .iter()
            .map(|prefix| format!("{}/", prefix.trim().trim_matches('/')))
            .collect()
    }

    /// The types strict mode accepts, lower-cased: the configured list, else the built-in one.
    pub fn default_mime_types(&self) -> Vec<String> {
        if self.mime_types_default.is_empty() {
            return DEFAULT_MIME_TYPES.iter().map(|&mime| mime.to_owned()).collect();
        }
        let mut types: Vec<String> = Vec::new();
        for mime in &self.mime_types_default {
            let mime = mime.trim().to_ascii_lowercase();
            if !types.contains(&mime) {
                types.push(mime);
            }
        }
        types
    }

    /// The ports a remote URL may use, or `None` for any.
    pub fn allowed_ports(&self) -> Option<Vec<u16>> {
        let mut ports = Vec::new();
        for port in &self.remote_allowed_ports {
            if let Some(port) = parse_port(port)
                && !ports.contains(&port)
            {
                ports.push(port);
            }
        }
        (!ports.is_empty()).then_some(ports)
    }

    /// The private-network allowlist, with bracketed IPv6 entries (`[::1]`, `[fd00::]/8`) unwrapped.
    pub fn allowed_private_hosts(&self) -> Vec<String> {
        self.remote_allowed_private_hosts
            .iter()
            .map(|entry| {
                let trimmed = entry.trim();
                if let Some(rest) = trimmed.strip_prefix('[')
                    && let Some(close) = rest.find(']')
                {
                    let address = &rest[..close];
                    let suffix = &rest[close + 1..];
                    if address.parse::<std::net::Ipv6Addr>().is_ok()
                        && (suffix.is_empty()
                            || suffix
                                .strip_prefix('/')
                                .is_some_and(|bits| !bits.is_empty() && bits.bytes().all(|b| b.is_ascii_digit())))
                    {
                        return format!("{address}{suffix}");
                    }
                }
                entry.clone()
            })
            .collect()
    }

    /// The responsive width ladder, without duplicates.
    pub fn responsive_widths(&self) -> Vec<u32> {
        let mut widths = Vec::new();
        for width in &self.responsive_widths {
            if let Some(width) = parse_width(width)
                && !widths.contains(&width)
            {
                widths.push(width);
            }
        }
        widths
    }

    /// Cross-field checks the provider runs at boot, naming the variable at fault.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if let Some(problem) = &self.remote_headers.problem {
            return Err(ConfigError::invalid("MEDIA_REMOTE_HEADERS", "[redacted]", problem));
        }
        for port in &self.remote_allowed_ports {
            if parse_port(port).is_none() {
                return Err(ConfigError::invalid(
                    "MEDIA_REMOTE_ALLOWED_PORTS",
                    port,
                    "expected a list of ports 1-65535",
                ));
            }
        }
        for width in &self.responsive_widths {
            if parse_width(width).is_none() {
                return Err(ConfigError::invalid(
                    "MEDIA_RESPONSIVE_WIDTHS",
                    width,
                    "expected a list of positive pixel widths",
                ));
            }
        }
        let staging = self.direct_uploads_staging_prefix.trim_matches('/');
        if staging.is_empty() || staging.contains("..") {
            return Err(ConfigError::invalid(
                "MEDIA_DIRECT_UPLOADS_STAGING_PREFIX",
                &self.direct_uploads_staging_prefix,
                "expected a non-empty relative directory",
            ));
        }
        for prefix in &self.direct_uploads_adoptable_prefixes {
            let trimmed = prefix.trim().trim_matches('/');
            if trimmed.is_empty() || trimmed.contains("..") {
                return Err(ConfigError::invalid(
                    "MEDIA_DIRECT_UPLOADS_ADOPTABLE_PREFIXES",
                    prefix,
                    "expected a list of non-empty relative directories",
                ));
            }
        }
        for mime in &self.mime_types_default {
            if mime.trim().is_empty() {
                return Err(ConfigError::invalid(
                    "MEDIA_MIME_TYPES_DEFAULT",
                    mime,
                    "expected a list of mime types",
                ));
            }
        }
        for entry in self.allowed_private_hosts() {
            if entry.trim().is_empty() || (entry.contains('/') && !crate::remote::networks::is_valid_range(&entry)) {
                return Err(ConfigError::invalid(
                    "MEDIA_REMOTE_ALLOWED_PRIVATE_HOSTS",
                    entry,
                    "expected a list of host names, addresses and address/prefix ranges",
                ));
            }
        }
        Ok(())
    }
}

/// `MEDIA_IMAGE_DRIVER`: `imagick` or `gd`, as in the PHP twin. Both select the built-in driver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageDriverName {
    /// `imagick`.
    Imagick,
    /// `gd`.
    Gd,
}

impl FromStr for ImageDriverName {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "imagick" => Ok(Self::Imagick),
            "gd" => Ok(Self::Gd),
            other => Err(format!("expected one of: imagick, gd, got `{other}`")),
        }
    }
}

impl From<&str> for ImageDriverName {
    /// A default written in code.
    ///
    /// # Panics
    ///
    /// When the default isn't `imagick` or `gd`: a bug in the package, shown on the first boot.
    fn from(value: &str) -> Self {
        match value.parse() {
            Ok(driver) => driver,
            Err(error) => panic!("the default `{value}` is invalid: {error}"),
        }
    }
}

/// A byte or pixel cap: a positive integer, or `none` for no cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limit(Option<u64>);

impl Limit {
    /// No cap.
    pub const NONE: Self = Self(None);

    /// A cap of `value` (at least 1).
    pub const fn of(value: u64) -> Self {
        Self(Some(value))
    }

    /// The cap, or `None` for none.
    pub const fn get(self) -> Option<u64> {
        self.0
    }
}

impl FromStr for Limit {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let value = value.trim();
        if value.eq_ignore_ascii_case("none") {
            return Ok(Self(None));
        }
        match value.parse::<u64>() {
            Ok(limit) if limit >= 1 => Ok(Self(Some(limit))),
            _ => Err(format!("expected a positive integer or `none`, got `{value}`")),
        }
    }
}

impl From<&str> for Limit {
    /// A default written in code.
    ///
    /// # Panics
    ///
    /// When the default isn't a positive integer or `none`: a bug in the package.
    fn from(value: &str) -> Self {
        match value.parse() {
            Ok(limit) => limit,
            Err(error) => panic!("the default `{value}` is invalid: {error}"),
        }
    }
}

/// `MEDIA_DEDUPLICATE_SCOPE`: who may share a stored original.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeduplicateScope {
    /// Any row with identical bytes on the same disk and visibility.
    Global,
    /// Only media of the same owner (global media with global media; drafts never share).
    Owner,
    /// Only files under the same path-generator prefix ahead of the media's uuid.
    PathPrefix,
}

impl FromStr for DeduplicateScope {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "global" => Ok(Self::Global),
            "owner" => Ok(Self::Owner),
            "path_prefix" => Ok(Self::PathPrefix),
            other => Err(format!(
                "expected one of: global, owner, path_prefix (or bind your own `dyn DeduplicationScope`), got `{other}`"
            )),
        }
    }
}

impl From<&str> for DeduplicateScope {
    /// A default written in code.
    ///
    /// # Panics
    ///
    /// When the default isn't a scope name: a bug in the package.
    fn from(value: &str) -> Self {
        match value.parse() {
            Ok(scope) => scope,
            Err(error) => panic!("the default `{value}` is invalid: {error}"),
        }
    }
}

/// The checksum algorithms `MEDIA_CHECKSUM_ALGORITHM` accepts: collision-resistant SHA-2 / SHA-3
/// digests of 256 bits or more, since the checksum is the deduplication key. The same seven as
/// the PHP twin, with the same hex output as PHP's `hash()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChecksumAlgorithm {
    /// SHA-256 (64 hex characters).
    Sha256,
    /// SHA-384 (96 hex characters).
    Sha384,
    /// SHA-512 (128 hex characters).
    Sha512,
    /// SHA-512/256 (64 hex characters).
    Sha512_256,
    /// SHA3-256 (64 hex characters).
    Sha3_256,
    /// SHA3-384 (96 hex characters).
    Sha3_384,
    /// SHA3-512 (128 hex characters).
    Sha3_512,
}

impl ChecksumAlgorithm {
    /// Every supported algorithm.
    pub const ALL: [Self; 7] = [
        Self::Sha256,
        Self::Sha384,
        Self::Sha512,
        Self::Sha512_256,
        Self::Sha3_256,
        Self::Sha3_384,
        Self::Sha3_512,
    ];

    /// The name the PHP twin stores in its config: `sha256`, `sha384`, `sha512`, `sha512/256`,
    /// `sha3-256`, `sha3-384`, `sha3-512`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Sha256 => "sha256",
            Self::Sha384 => "sha384",
            Self::Sha512 => "sha512",
            Self::Sha512_256 => "sha512/256",
            Self::Sha3_256 => "sha3-256",
            Self::Sha3_384 => "sha3-384",
            Self::Sha3_512 => "sha3-512",
        }
    }

    /// The length of the hex digest, as stored in the `checksum` column.
    pub const fn digest_length(self) -> usize {
        match self {
            Self::Sha256 | Self::Sha512_256 | Self::Sha3_256 => 64,
            Self::Sha384 | Self::Sha3_384 => 96,
            Self::Sha512 | Self::Sha3_512 => 128,
        }
    }
}

impl fmt::Display for ChecksumAlgorithm {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.name())
    }
}

impl FromStr for ChecksumAlgorithm {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|algorithm| algorithm.name() == value)
            .ok_or_else(|| {
                format!(
                    "expected one of: sha256, sha384, sha512, sha512/256, sha3-256, sha3-384, sha3-512, got `{value}`"
                )
            })
    }
}

impl From<&str> for ChecksumAlgorithm {
    /// A default written in code.
    ///
    /// # Panics
    ///
    /// When the default isn't an algorithm name: a bug in the package.
    fn from(value: &str) -> Self {
        match value.parse() {
            Ok(algorithm) => algorithm,
            Err(error) => panic!("the default `{value}` is invalid: {error}"),
        }
    }
}

/// Extra request headers for remote fetches, name → value. Never printed: a header may hold a
/// credential.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct RemoteHeaders {
    headers: BTreeMap<String, String>,
    problem: Option<String>,
}

impl RemoteHeaders {
    /// Headers from name → value pairs.
    pub fn new<I, K, V>(headers: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        Self {
            headers: headers
                .into_iter()
                .map(|(name, value)| (name.into(), value.into()))
                .collect(),
            problem: None,
        }
    }

    /// The headers, name → value.
    pub fn headers(&self) -> &BTreeMap<String, String> {
        &self.headers
    }
}

impl fmt::Debug for RemoteHeaders {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_list().entries(self.headers.keys()).finish()
    }
}

/// Reads `MEDIA_REMOTE_HEADERS`, a JSON object of header name → value. A malformed value (not
/// an object of strings, or a `Host` header) is kept as a problem the boot check reports.
pub fn remote_headers(env: &Env) -> Option<RemoteHeaders> {
    let raw = env.get::<String>("MEDIA_REMOTE_HEADERS")?;
    Some(parse_remote_headers(&raw).unwrap_or_else(|problem| RemoteHeaders {
        headers: BTreeMap::new(),
        problem: Some(problem),
    }))
}

fn parse_port(value: &str) -> Option<u16> {
    value.trim().parse::<u16>().ok().filter(|port| *port > 0)
}

fn parse_width(value: &str) -> Option<u32> {
    value.trim().parse::<u32>().ok().filter(|width| *width > 0)
}

/// Parses a JSON object of header name → value, refusing a `Host` header.
pub(crate) fn parse_remote_headers(raw: &str) -> Result<RemoteHeaders, String> {
    if raw.trim().is_empty() {
        return Ok(RemoteHeaders::default());
    }
    let parsed: BTreeMap<String, serde_json::Value> =
        serde_json::from_str(raw).map_err(|_| "must be a JSON object of header name => value".to_owned())?;
    let mut headers = BTreeMap::new();
    for (name, value) in parsed {
        let serde_json::Value::String(value) = value else {
            return Err("must be a JSON object of header name => value".to_owned());
        };
        if name.trim().eq_ignore_ascii_case("host") {
            return Err("must not set a Host header: the host is the URL's own".to_owned());
        }
        headers.insert(name, value);
    }
    Ok(RemoteHeaders { headers, problem: None })
}

/// The responsive ladder `MEDIA_RESPONSIVE_WIDTHS` defaults to.
pub(crate) const DEFAULT_RESPONSIVE_WIDTHS: [u32; 5] = [320, 640, 960, 1280, 1920];

/// The current application's media config; the defaults outside a running application, never a
/// panic.
pub(crate) fn current() -> MediaConfig {
    if package_toolkit_for_rust_laravel::app::is_running() {
        laravel::config().section::<MediaConfig>().clone()
    } else {
        MediaConfig::default()
    }
}

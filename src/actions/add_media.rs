//! Adds a file: the PHP twin's `FileAdderFactory` + `AddMediaAction`.

use std::path::Path;

use base64::Engine;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use laravel::model::create;
use laravel::time::{Dates, ToSpan};

use super::DispatchVariants;
use super::shared;
use crate::buckets::{self, MediaBucket};
use crate::config::{self, MediaConfig};
use crate::data::{self, FileSource};
use crate::error::{BucketRejection, MediaError};
use crate::events::MediaHasBeenAdded;
use crate::models::Media;
use crate::support::{checksum, file_names, sniff, storage, stored_files};

/// Standard base64 that takes input with or without its `=` padding, as PHP's strict decode does.
const BASE64: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

/// A file read and described, ready to store.
pub(crate) struct LoadedFile {
    pub(crate) bytes: Vec<u8>,
    /// The display name (client name without its extension).
    pub(crate) name: String,
    /// The safe stored name, its extension made truthful.
    pub(crate) file_name: String,
    pub(crate) mime_type: Option<String>,
}

impl LoadedFile {
    fn size(&self) -> u64 {
        self.bytes.len() as u64
    }
}

/// Reads `source`, capped at the package's max file size.
pub(crate) async fn load(config: &MediaConfig, source: &FileSource) -> Result<LoadedFile, MediaError> {
    let cap = MediaBucket::max_file_size_for(None, config);
    let (bytes, client_name) = match source {
        FileSource::Path(path) => {
            let shown = path.display().to_string();
            let metadata = tokio::fs::metadata(path).await.map_err(|_| not_found(&shown))?;
            if !metadata.is_file() {
                return Err(not_found(&shown));
            }
            too_large(cap, metadata.len())?;
            let bytes = tokio::fs::read(path).await.map_err(|_| not_found(&shown))?;
            (bytes, base_name(path))
        }
        FileSource::Bytes { bytes, name } => {
            too_large(cap, bytes.len() as u64)?;
            (bytes.clone(), name.clone().unwrap_or_else(|| laravel::str::random(40)))
        }
        FileSource::Base64(data) => {
            let encoded = data
                .split_once(',')
                .map_or(data.as_str(), |(_, rest)| rest)
                .replace(' ', "+");
            // PHP's base64_decode($data, true) skips whitespace and takes unpadded input.
            let encoded: String = encoded.chars().filter(|c| !c.is_ascii_whitespace()).collect();
            // Bounded before decoding: four characters carry three bytes.
            let decoded = (encoded.len() as u64 / 4).saturating_mul(3);
            if let Some(max) = cap
                && decoded > max.saturating_add(3)
            {
                return Err(too_large_error(max, decoded));
            }
            let bytes = BASE64.decode(encoded).map_err(|_| MediaError::InvalidBase64Data)?;
            too_large(cap, bytes.len() as u64)?;
            (bytes, laravel::str::random(40))
        }
        FileSource::Disk { disk, path } => {
            let size = storage::disk(disk)?
                .size(path)
                .await
                .map_err(|_| MediaError::FileDoesNotExist {
                    path: path.clone(),
                    disk: Some(disk.clone()),
                })?;
            too_large(cap, size)?;
            let bytes = match storage::read_capped(disk, path, cap).await? {
                Ok(bytes) => bytes,
                Err(seen) => return Err(too_large_error(cap.unwrap_or_default(), seen)),
            };
            (bytes, path.rsplit('/').next().unwrap_or(path).to_owned())
        }
        FileSource::Url(url) => {
            let bytes = crate::remote::fetch::download(config, url, cap).await?;
            let name = url_file_name(url).unwrap_or_else(|| laravel::str::random(40));
            (bytes, name)
        }
    };
    Ok(describe(bytes, &client_name))
}

/// Describes bytes uploaded as `client_name`: sniffed type, safe name, display name.
pub(crate) fn describe(bytes: Vec<u8>, client_name: &str) -> LoadedFile {
    let mime = sniff::mime_type(&bytes);
    let file_name = file_names::conform(&file_names::sanitize(client_name), Some(&mime));
    LoadedFile {
        name: display_name(client_name),
        file_name,
        mime_type: Some(mime),
        bytes,
    }
}

fn display_name(client_name: &str) -> String {
    let normalised = client_name.replace('\\', "/");
    let base = normalised.rsplit('/').next().unwrap_or(&normalised);
    let stem = match base.rfind('.') {
        Some(0) | None => base,
        Some(dot) => &base[..dot],
    };
    file_names::display_name(if stem.is_empty() { base } else { stem })
}

fn base_name(path: &Path) -> String {
    path.file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
}

fn url_file_name(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    let segment = parsed.path_segments()?.next_back()?.to_owned();
    let decoded = percent_decode(&segment);
    (!decoded.is_empty()).then_some(decoded)
}

fn percent_decode(segment: &str) -> String {
    url::form_urlencoded::parse(format!("x={}", segment.replace('+', "%2B")).as_bytes())
        .next()
        .map_or_default(|(_, value)| value.into_owned())
}

fn not_found(path: &str) -> MediaError {
    MediaError::FileDoesNotExist {
        path: path.to_owned(),
        disk: None,
    }
}

fn too_large(cap: Option<u64>, size: u64) -> Result<(), MediaError> {
    match cap {
        Some(max) if size > max => Err(too_large_error(max, size)),
        _ => Ok(()),
    }
}

fn too_large_error(max: u64, size: u64) -> MediaError {
    MediaError::FileUnacceptableForBucket {
        rejection: BucketRejection::TooLarge {
            bucket: "default".to_owned(),
            size,
            max_bytes: max,
        },
    }
}

/// Adds a file to a host model's bucket, as global media or as a draft.
///
/// Sniffs the type, checks the bucket's rules, computes the checksum, dimensions and
/// placeholders, shares an identical file already on the disk (deduplication) or writes its own,
/// keeps a single-file bucket to one file, dispatches `MediaHasBeenAdded` and generates the
/// bucket's variants.
#[derive(Debug, Clone, Copy, Default)]
pub struct AddMedia;

impl AddMedia {
    /// The action.
    pub fn new() -> Self {
        Self
    }

    /// Adds `input`.
    ///
    /// # Errors
    ///
    /// `MediaOwnerNotSaved`, `FileDoesNotExist`, `InvalidBase64Data`, `Remote(..)`,
    /// `FileUnacceptableForBucket`, `DiskDoesNotExist`, `FileCannotBeWritten`, or a database error.
    pub async fn execute(&self, input: data::AddMedia) -> Result<Media, MediaError> {
        let config = config::current();
        // A draft only borrows its owner's bucket definition; its owner columns stay empty.
        if !input.draft {
            buckets::ensure_saved_owner(input.owner.as_ref(), false).await?;
        } else if let Some(owner) = &input.owner {
            buckets::known_owner(owner).await?;
        }
        let bucket = buckets::bucket_for(input.owner.as_ref(), &input.bucket).await;
        let file = load(&config, &input.source).await?;
        self.store(&config, &input, input.owner.as_ref(), bucket.as_ref(), file, None)
            .await
    }

    /// Stores a loaded file (also used by adoption). `owner` is the bucket's owner; a draft keeps
    /// its owner columns empty.
    pub(crate) async fn store(
        &self,
        config: &MediaConfig,
        input: &data::AddMedia,
        owner: Option<&crate::ModelRef>,
        bucket: Option<&MediaBucket>,
        file: LoadedFile,
        uuid: Option<laravel::str::Uuid>,
    ) -> Result<Media, MediaError> {
        let dimensions = shared::dimensions(config, &file.bytes, file.mime_type.as_deref()).await;
        MediaBucket::ensure_accepts(
            bucket,
            &input.bucket,
            config,
            file.mime_type.as_deref(),
            file.size(),
            dimensions,
        )?;
        let disk = shared::resolve_disk(config, input.disk.as_deref(), bucket);
        storage::ensure_disk_exists(&disk)?;
        let variants_disk = shared::resolve_variants_disk(config, input.variants_disk.as_deref(), bucket, &disk);
        storage::ensure_disk_exists(&variants_disk)?;
        let visibility = shared::resolve_visibility(config, input.visibility, bucket);
        let checksum = checksum::digest(config.checksum_algorithm, &file.bytes);
        let placeholders = shared::placeholders_for(config, &file.bytes, file.mime_type.as_deref()).await;
        let file_name = match &input.file_name {
            Some(requested) => file_names::sanitize(&file_names::conform(
                &file_names::sanitize(requested),
                file.mime_type.as_deref(),
            )),
            None => file_names::sanitize(&file.file_name),
        };
        let row_owner = if input.draft { None } else { owner };
        let order = shared::next_order_column(owner, &input.bucket).await?;
        let (draft_token, draft_expires_at) = if input.draft {
            let ttl = config.drafts_ttl.get();
            (
                Some(laravel::str::uuid().to_string()),
                Some(laravel::now().plus(ttl.minutes()).timestamp()),
            )
        } else {
            (None, None)
        };

        let mut media = Media {
            id: 0,
            uuid: uuid.unwrap_or_else(laravel::str::uuid),
            model_type: row_owner.map(|owner| owner.kind.clone()),
            model_id: row_owner.map(|owner| owner.id.to_string()),
            bucket_name: input.bucket.clone(),
            name: file_names::display_name(input.name.as_deref().unwrap_or(&file.name)),
            extension: file_names::extension_of(&file_name),
            file_name,
            mime_type: file.mime_type.clone(),
            disk: disk.clone(),
            variants_disk: (variants_disk != disk).then_some(variants_disk),
            path: None,
            size: i64::try_from(file.size()).unwrap_or(i64::MAX),
            visibility,
            custom_properties: input.custom_properties.clone(),
            generated_variants: None,
            checksum: Some(checksum),
            width: dimensions.map(|(width, _)| i64::from(width)),
            height: dimensions.map(|(_, height)| i64::from(height)),
            placeholders,
            draft_token,
            draft_expires_at,
            order_column: Some(order),
            created_at: None,
            updated_at: None,
            deleted_at: None,
            __connection: laravel::model::__Connection::default(),
        };

        let mut stored: Option<Media> = None;
        if let Some(canonical) = shared::dedup_canonical(config, &media).await? {
            let template = media.clone();
            stored = shared::share_original_of(&canonical, Some(&media), async move |path| {
                insert(template, Some(path)).await
            })
            .await?;
        }
        let media = if let Some(shared_row) = stored {
            shared_row
        } else {
            let path = stored_files::free_path(&media, &disk, None).await?;
            storage::write(&disk, &path, file.bytes.clone()).await?;
            media.path = Some(path.clone());
            let media = match insert(media, Some(path.clone())).await {
                Ok(media) => media,
                Err(error) => {
                    stored_files::delete_quietly(&disk, &path).await;
                    return Err(error);
                }
            };
            // A host's transaction can still roll the row back. A shared original stays: its
            // other referrer still points at it.
            stored_files::delete_after_rollback(&media, vec![(disk.clone(), path)]).await?;
            media
        };

        if let Some(owner) = row_owner {
            shared::enforce_single_file(bucket, owner, &input.bucket, &media).await?;
        }
        MediaHasBeenAdded { media: media.clone() }.dispatch().await?;
        if bucket.is_some() || owner.is_some() {
            let variants = buckets::variants_for_owner(owner, &media).await;
            return DispatchVariants::new().execute(media, variants, input.queue).await;
        }
        Ok(media)
    }
}

/// Inserts the row with every column set.
pub(crate) async fn insert(media: Media, path: Option<String>) -> Result<Media, MediaError> {
    Ok(create!(Media {
        uuid: media.uuid,
        model_type: media.model_type,
        model_id: media.model_id,
        bucket_name: media.bucket_name,
        name: media.name,
        file_name: media.file_name,
        mime_type: media.mime_type,
        extension: media.extension,
        disk: media.disk,
        variants_disk: media.variants_disk,
        path,
        size: media.size,
        visibility: media.visibility,
        custom_properties: media.custom_properties,
        generated_variants: media.generated_variants,
        checksum: media.checksum,
        width: media.width,
        height: media.height,
        placeholders: media.placeholders,
        draft_token: media.draft_token,
        draft_expires_at: media.draft_expires_at,
        order_column: media.order_column,
    })
    .await?)
}

//! Variant generation: the PHP twin's `GenerateVariantsAction`, `DispatchVariantsAction`,
//! `ReconcileVariantsAction`, `RegenerateVariantsAction` and `BackfillVariantSizesAction`.

use laravel::db;
use laravel::model::update;

use super::shared;
use crate::buckets;
use crate::config::{self, MediaConfig};
use crate::data::{GeneratedVariant, GeneratedVariants, VariantSizeBackfill};
use crate::error::{MediaError, VariantProblem};
use crate::events::{VariantHasBeenGenerated, VariantsHaveBeenDeleted, VariantsHaveBeenGenerated};
use crate::imaging::driver;
use crate::jobs::GenerateVariantsJob;
use crate::models::Media;
use crate::support::{file_names, storage, stored_files};
use crate::variants::Variant;

/// Renders and stores variants of a media's original, recording each one.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct GenerateVariants;

impl GenerateVariants {
    pub(crate) fn new() -> Self {
        Self
    }

    /// Generates `variants`. With `report_failures`, a failing variant is reported and skipped;
    /// otherwise its error is returned.
    pub(crate) async fn execute(
        &self,
        mut media: Media,
        variants: &[Variant],
        report_failures: bool,
    ) -> Result<Media, MediaError> {
        if variants.is_empty() {
            return Ok(media);
        }
        let config = config::current();
        let source = storage::read(&media.disk, &media.original_path()).await?;
        let mut records = media.generated_variants.clone().unwrap_or_default();
        let mut generated = Vec::new();
        let (mut size, mut freed) = (0_u64, 0_u64);
        for variant in variants {
            match self.generate_one(&config, &media, &source, variant).await {
                Ok((record, previous)) => {
                    let written = record.size.unwrap_or(0);
                    let freed_one = previous.as_ref().and_then(|previous| previous.size).unwrap_or(0);
                    records.0.insert(variant.name.clone(), record);
                    generated.push(variant.name.clone());
                    size += written;
                    freed += freed_one;
                    // The event's media already holds the record, as the PHP twin's does.
                    let mut announced = media.clone();
                    announced.generated_variants = Some(records.clone());
                    VariantHasBeenGenerated {
                        media: announced,
                        variant: variant.name.clone(),
                        size: written,
                        freed_bytes: freed_one,
                    }
                    .dispatch()
                    .await?;
                }
                Err(error) if report_failures => {
                    tracing::warn!(media = %media.uuid, variant = %variant.name, %error, "media variant failed");
                }
                Err(error) => return Err(error),
            }
        }
        if generated.is_empty() {
            return Ok(media);
        }
        update!(media {
            generated_variants: Some(records)
        })
        .await?;
        // Only what was rendered just now: a rollback of the row's transaction takes these too.
        let written = generated
            .iter()
            .filter_map(|name| {
                let record = media.generated_variant(name)?;
                Some((record.disk, media.variant_path(name)?))
            })
            .collect();
        stored_files::delete_after_rollback(&media, written).await?;
        VariantsHaveBeenGenerated {
            media: media.clone(),
            variants: generated,
            size,
            freed_bytes: freed,
        }
        .dispatch()
        .await?;
        Ok(media)
    }

    async fn generate_one(
        &self,
        config: &MediaConfig,
        media: &Media,
        source: &[u8],
        variant: &Variant,
    ) -> Result<(GeneratedVariant, Option<GeneratedVariant>), MediaError> {
        let driver = shared::image_driver().await;
        let manipulations = variant.manipulations(
            media.extension.as_deref().unwrap_or_default(),
            u8::try_from(config.variant_quality.get()).unwrap_or(75),
            &config.variant_background,
        );
        if !driver.supports_format(&manipulations.format) {
            return Err(MediaError::InvalidVariant {
                problem: VariantProblem::UnsupportedFormat {
                    driver: driver.name().to_owned(),
                    format: manipulations.format.clone(),
                },
            });
        }
        let bytes = {
            let source = source.to_vec();
            let mime = media.mime_type.clone();
            let max_pixels = config.max_image_pixels.get();
            let manipulations = manipulations.clone();
            tokio::task::spawn_blocking(move || driver.render(&source, mime.as_deref(), max_pixels, &manipulations))
                .await
                .map_err(|error| MediaError::VariantDriverUnavailable {
                    reason: error.to_string(),
                })??
        };
        let disk = variant
            .disk()
            .map(str::to_owned)
            .or_else(|| media.variants_disk.clone())
            .unwrap_or_else(|| media.disk.clone());
        let file_name = file_names::sanitize(&format!("{}.{}", variant.name, manipulations.format));
        let path = format!("{}{}", media.variants_directory(), file_name);
        let size = bytes.len() as u64;
        storage::write(&disk, &path, bytes).await?;
        let previous = media.generated_variant(&variant.name);
        if let Some(previous) = &previous
            && (previous.disk != disk || previous.file_name != file_name)
        {
            stored_files::delete_quietly(
                &previous.disk,
                &format!("{}{}", media.variants_directory(), previous.file_name),
            )
            .await;
        }
        Ok((
            GeneratedVariant {
                file_name,
                format: manipulations.format,
                disk,
                size: Some(size),
            },
            previous,
        ))
    }
}

/// Generates the right-away variants now and queues the rest.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct DispatchVariants;

impl DispatchVariants {
    pub(crate) fn new() -> Self {
        Self
    }

    /// Dispatches `variants` for `media`; `queue` overrides each variant's own choice.
    pub(crate) async fn execute(
        &self,
        media: Media,
        variants: Vec<Variant>,
        queue: Option<bool>,
    ) -> Result<Media, MediaError> {
        if variants.is_empty() || !driver::decodes(media.mime_type.as_deref()) {
            return Ok(media);
        }
        let config = config::current();
        let (queued, now): (Vec<Variant>, Vec<Variant>) = variants.into_iter().partition(|variant| {
            queue
                .or(variant.is_queued())
                .unwrap_or(config.queue_variants_by_default)
        });
        let mut media = media;
        if !now.is_empty() {
            media = GenerateVariants::new().execute(media, &now, true).await?;
        }
        // A draft has no owner for the job to resolve its variants on: binding it queues them.
        if !queued.is_empty() && !media.is_draft() {
            let job = GenerateVariantsJob {
                media_id: media.id,
                variant_names: queued.into_iter().map(|variant| variant.name).collect(),
            };
            let mut dispatch = job.dispatch();
            if let Some(connection) = &config.queue_connection {
                dispatch = dispatch.on_connection(connection);
            }
            if let Some(queue) = &config.queue_name {
                dispatch = dispatch.on_queue(queue);
            }
            dispatch.await?;
            if let Some(fresh) = Media::query().find(media.id).await? {
                media.generated_variants = fresh.generated_variants;
            }
        }
        Ok(media)
    }
}

/// Drops variants a media's (new) bucket no longer defines, and generates the missing ones.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct ReconcileVariants;

impl ReconcileVariants {
    pub(crate) fn new() -> Self {
        Self
    }

    pub(crate) async fn execute(&self, mut media: Media) -> Result<Media, MediaError> {
        let definitions = if media.is_image() {
            buckets::variants_for(&media).await
        } else {
            Vec::new()
        };
        let defined: Vec<&str> = definitions.iter().map(|variant| variant.name.as_str()).collect();
        let mut records = media.generated_variants.clone().unwrap_or_default();
        let stale: Vec<String> = records
            .0
            .keys()
            .filter(|name| !defined.contains(&name.as_str()))
            .cloned()
            .collect();
        if !stale.is_empty() {
            let dropped: Vec<(String, GeneratedVariant)> = stale
                .iter()
                .filter_map(|name| records.0.remove(name).map(|record| (name.clone(), record)))
                .collect();
            let before = media.clone();
            update!(media {
                generated_variants: Some(records)
            })
            .await?;
            release_variants_after_commit(before, dropped).await?;
        }
        let missing: Vec<Variant> = definitions
            .into_iter()
            .filter(|variant| !media.has_generated_variant(&variant.name))
            .collect();
        DispatchVariants::new().execute(media, missing, None).await
    }
}

/// Deletes dropped variant files after the commit, then dispatches `VariantsHaveBeenDeleted`.
pub(crate) async fn release_variants_after_commit(
    media: Media,
    dropped: Vec<(String, GeneratedVariant)>,
) -> Result<(), MediaError> {
    if dropped.is_empty() {
        return Ok(());
    }
    db::after_commit(async move || {
        // A variant rendered again meanwhile (inside a host transaction) can sit at the same
        // path: the row's records at commit time keep it.
        let current = Media::query()
            .find(media.id)
            .await?
            .map_or_default(|fresh| fresh.generated_variant_records());
        let mut names = Vec::new();
        let mut freed = 0;
        for (name, record) in dropped {
            let path = format!("{}{}", media.variants_directory(), record.file_name);
            let kept = current
                .iter()
                .any(|(_, kept)| kept.disk == record.disk && kept.file_name == record.file_name);
            if !kept {
                stored_files::delete_quietly(&record.disk, &path).await;
            }
            freed += record.size.unwrap_or(0);
            names.push(name);
        }
        VariantsHaveBeenDeleted {
            media,
            variants: names,
            freed_bytes: freed,
        }
        .dispatch()
        .await
    })
    .await?;
    Ok(())
}

/// Regenerates a media's variants: missing ones, or all of them with `force`, limited to `only`.
#[derive(Debug, Clone, Copy, Default)]
pub struct RegenerateVariants;

impl RegenerateVariants {
    /// The action.
    pub fn new() -> Self {
        Self
    }

    /// Regenerates and returns the names it rendered.
    ///
    /// # Errors
    ///
    /// When the original can't be read, a variant can't be rendered or written, or a query fails.
    pub async fn execute(&self, media: Media, only: &[String], force: bool) -> Result<Vec<String>, MediaError> {
        if !driver::decodes(media.mime_type.as_deref()) {
            return Ok(Vec::new());
        }
        let selected: Vec<Variant> = buckets::variants_for(&media)
            .await
            .into_iter()
            .filter(|variant| only.is_empty() || only.contains(&variant.name))
            .filter(|variant| force || !media.has_generated_variant(&variant.name))
            .collect();
        if selected.is_empty() {
            return Ok(Vec::new());
        }
        GenerateVariants::new().execute(media, &selected, false).await?;
        Ok(selected.into_iter().map(|variant| variant.name).collect())
    }
}

/// Records the size of variants generated before sizes were recorded.
#[derive(Debug, Clone, Copy, Default)]
pub struct BackfillVariantSizes;

impl BackfillVariantSizes {
    /// The action.
    pub fn new() -> Self {
        Self
    }

    /// Measures every variant without a size; with `dry_run`, records nothing.
    ///
    /// # Errors
    ///
    /// When a query fails.
    pub async fn execute(&self, media: &Media, dry_run: bool) -> Result<VariantSizeBackfill, MediaError> {
        let mut measured: Vec<(String, u64)> = Vec::new();
        let mut unreadable = Vec::new();
        for (name, record) in media.generated_variant_records() {
            if record.size.is_some() {
                continue;
            }
            let path = format!("{}{}", media.variants_directory(), record.file_name);
            let size = match storage::disk(&record.disk) {
                Ok(disk) => disk.size(&path).await.ok(),
                Err(_) => None,
            };
            match size {
                Some(size) => measured.push((name, size)),
                None => unreadable.push(name),
            }
        }
        if !measured.is_empty() && !dry_run {
            measured = record_sizes(media, measured).await?;
        }
        Ok(VariantSizeBackfill {
            bytes: measured.iter().map(|(_, size)| size).sum(),
            recorded: measured.into_iter().map(|(name, _)| name).collect(),
            unreadable,
        })
    }
}

async fn record_sizes(media: &Media, measured: Vec<(String, u64)>) -> Result<Vec<(String, u64)>, MediaError> {
    let read = media.clone();
    shared::transaction(async || {
        let Some(locked) = Media::query()
            .filter(Media::id.eq(read.id))
            .lock_for_update()
            .first()
            .await?
        else {
            return Ok::<_, MediaError>(Vec::new());
        };
        let mut records: GeneratedVariants = locked.generated_variants.clone().unwrap_or_default();
        let mut written = Vec::new();
        for (name, size) in &measured {
            let (Some(current), Some(seen)) = (locked.generated_variant(name), read.generated_variant(name)) else {
                continue;
            };
            if current.size.is_some() || current.disk != seen.disk || current.file_name != seen.file_name {
                continue;
            }
            records.0.insert(
                name.clone(),
                GeneratedVariant {
                    size: Some(*size),
                    ..current
                },
            );
            written.push((name.clone(), *size));
        }
        if !written.is_empty() {
            Media::query()
                .filter(Media::id.eq(locked.id))
                .update()
                .generated_variants(Some(records))
                .updated_at(locked.updated_at)
                .await?;
        }
        Ok(written)
    })
    .await
}

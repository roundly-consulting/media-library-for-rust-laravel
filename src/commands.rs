//! The artisan-style commands: the PHP twin's names, arguments and options.

use futures_util::StreamExt;
use laravel::console::{Console, command};

use crate::data::{Integrity, VariantSizeBackfill};
use crate::models::Media;
use crate::support::{storage, stored_files};

/// The `--ids` filter: `None` when absent or blank (every media), else the ids given. A value
/// that isn't an id matches nothing, as the PHP twin's `whereIn` with the raw values does, so
/// `--ids=abc` never widens to every media.
fn ids(value: Option<&str>) -> Option<Vec<i64>> {
    let given: Vec<&str> = value
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .collect();
    if given.is_empty() {
        return None;
    }
    Some(given.into_iter().filter_map(|id| id.parse().ok()).collect())
}

/// The media a command works on, a chunk at a time after `after`; trashed rows only `with_trashed`
/// (the PHP twin's soft-delete scope: only `media:backfill-variant-sizes` reads them).
async fn chunk(
    model: Option<&str>,
    ids: Option<&[i64]>,
    after: i64,
    size: u64,
    with_trashed: bool,
) -> laravel::Result<Vec<Media>> {
    let mut query = Media::query()
        .filter(Media::id.gt(after))
        .when(!with_trashed, |query| query.filter(Media::deleted_at.is_null()));
    if let Some(model) = model.filter(|model| !model.is_empty()) {
        query = query.filter(Media::model_type.eq(model));
    }
    if let Some(ids) = ids {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        query = query.filter(Media::id.is_in(ids.to_vec()));
    }
    query.order_by(Media::id).limit(size).get().await
}

/// Regenerate media variants.
#[command("media:regenerate")]
pub async fn regenerate(
    /// Optional morph name to limit to.
    model: Option<String>,
    /// Comma-separated media ids to limit to.
    #[arg(long)]
    ids: Option<String>,
    /// Comma-separated variant names to regenerate.
    #[arg(long)]
    only: Option<String>,
    /// Regenerate variants even if already generated.
    #[arg(long)]
    force: bool,
    console: &mut Console,
) -> laravel::Result<()> {
    let ids = self::ids(ids.as_deref());
    let only: Vec<String> = only
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect();
    let library = crate::media_library().await?;
    let (mut after, mut regenerated) = (0, 0_u64);
    loop {
        let media = chunk(model.as_deref(), ids.as_deref(), after, 200, false).await?;
        let Some(last) = media.last() else { break };
        after = last.id;
        for media in media {
            if !library.regenerate(media, only.clone(), force).await?.is_empty() {
                regenerated += 1;
            }
        }
    }
    console.success(format!("Regenerated variants for {regenerated} media."));
    Ok(())
}

/// Remove orphaned variant files, leaving soft-deleted media untouched. With `--orphans`, also
/// remove files no media row records (Rust only: what a rolled-back host transaction's cleanup missed).
#[command("media:clean")]
pub async fn clean(
    /// Also sweep files under the library's `{uuid}/` directories that no media row records.
    #[arg(long)]
    orphans: bool,
    /// With `--orphans`: only files last modified at least this many minutes ago.
    #[arg(long, default_value_t = crate::data::ORPHAN_MIN_AGE_MINUTES)]
    older_than: u64,
    /// With `--orphans`: comma-separated disks to sweep (default: every library disk).
    #[arg(long)]
    disk: Option<String>,
    /// Report what would be removed, remove nothing.
    #[arg(long)]
    dry_run: bool,
    console: &mut Console,
) -> laravel::Result<()> {
    let (mut after, mut removed) = (0, 0_u64);
    loop {
        let media = chunk(None, None, after, 200, false).await?;
        let Some(last) = media.last() else { break };
        after = last.id;
        for media in &media {
            removed += clean_variants(media, dry_run).await?;
        }
    }
    let verb = if dry_run { "Would remove" } else { "Removed" };
    console.info(format!("{verb} {removed} orphaned variant file(s)."));
    if orphans {
        let mut sweep = crate::data::OrphanSweep::new().older_than(older_than);
        let disks: Vec<String> = disk
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|disk| !disk.is_empty())
            .map(str::to_owned)
            .collect();
        if !disks.is_empty() {
            sweep = sweep.on_disks(disks);
        }
        if dry_run {
            sweep = sweep.dry_run();
        }
        let swept = crate::media_library().await?.sweep_orphans(sweep).await?;
        for file in &swept.files {
            console.line(format!("{}:{}", file.disk, file.path));
        }
        console.info(format!(
            "{verb} {} orphaned file(s) older than {older_than} minute(s).",
            swept.files.len()
        ));
    }
    Ok(())
}

async fn clean_variants(media: &Media, dry_run: bool) -> laravel::Result<u64> {
    let directory = media.variants_directory().trim_end_matches('/').to_owned();
    let mut disks = vec![media.variants_disk.clone().unwrap_or_else(|| media.disk.clone())];
    for (_, record) in media.generated_variant_records() {
        if !disks.contains(&record.disk) {
            disks.push(record.disk);
        }
    }
    let mut removed = 0;
    for disk in disks {
        let Ok(storage) = storage::disk(&disk) else { continue };
        if !storage.directory_exists(&directory).await.unwrap_or(false) {
            continue;
        }
        let expected: Vec<String> = media
            .generated_variant_records()
            .into_iter()
            .filter(|(_, record)| record.disk == disk)
            .filter_map(|(name, _)| media.variant_path(&name))
            .collect();
        let mut files = storage.files(&directory);
        let mut candidates = Vec::new();
        while let Some(Ok(file)) = files.next().await {
            if !expected.contains(&file) {
                candidates.push(file);
            }
        }
        for file in candidates {
            if !stored_files::is_referenced_by_others(&disk, &file, None).await? {
                if !dry_run {
                    stored_files::delete_quietly(&disk, &file).await;
                }
                removed += 1;
            }
        }
    }
    Ok(removed)
}

/// Delete every media in a bucket, with its files.
#[command("media:clear")]
pub async fn clear(
    /// Optional morph name; omit or "" for global media.
    model: Option<String>,
    /// The bucket to clear.
    #[arg(default_value = "default")]
    bucket: String,
    console: &mut Console,
) -> laravel::Result<()> {
    let library = crate::media_library().await?;
    let mut query = Media::query()
        .filter(Media::bucket_name.eq(bucket.as_str()))
        .filter(Media::deleted_at.is_null());
    query = match model.as_deref().filter(|model| !model.is_empty()) {
        Some(model) => query.filter(Media::model_type.eq(model)),
        None => query
            .filter(Media::model_type.is_null())
            .filter(Media::draft_token.is_null()),
    };
    let media = query.get().await?;
    for media in &media {
        library.delete(media).await?;
    }
    console.info(format!("Cleared {} media from bucket `{bucket}`.", media.len()));
    Ok(())
}

/// Delete expired draft media and their files.
#[command("media:prune-drafts")]
pub async fn prune_drafts(console: &mut Console) -> laravel::Result<()> {
    let pruned = crate::media_library().await?.prune_drafts().await?;
    console.info(format!("Pruned {pruned} expired draft(s)."));
    Ok(())
}

/// Expire stale direct-upload tickets and delete leftover staged objects.
#[command("media:prune-uploads")]
pub async fn prune_uploads(console: &mut Console) -> laravel::Result<()> {
    let pruned = crate::media_library().await?.prune_uploads().await?;
    console.info(format!("Pruned {pruned} direct upload(s)."));
    Ok(())
}

/// Verify stored media against their checksum baselines.
#[command("media:verify")]
pub async fn verify(
    /// Optional morph name to limit to.
    model: Option<String>,
    /// Comma-separated media ids to limit to.
    #[arg(long)]
    ids: Option<String>,
    console: &mut Console,
) -> laravel::Result<u8> {
    let ids = self::ids(ids.as_deref());
    let library = crate::media_library().await?;
    let (mut after, mut checked, mut missing, mut mismatched) = (0, 0_u64, 0_u64, 0_u64);
    loop {
        let media = chunk(model.as_deref(), ids.as_deref(), after, 200, false).await?;
        let Some(last) = media.last() else { break };
        after = last.id;
        for media in &media {
            checked += 1;
            match library.verify(media).await? {
                Integrity::Missing => {
                    missing += 1;
                    console.error(format!(
                        "Missing: media #{} ({}) at {}:{}",
                        media.id,
                        media.uuid,
                        media.disk,
                        media.original_path()
                    ));
                }
                Integrity::Mismatched => {
                    mismatched += 1;
                    console.error(format!("Checksum mismatch: media #{} ({})", media.id, media.uuid));
                }
                Integrity::Intact | Integrity::Unchecked => {}
            }
        }
    }
    if missing + mismatched == 0 {
        console.info(format!("Verified {checked} media: all files present and intact."));
        return Ok(0);
    }
    console.error(format!(
        "Verified {checked} media: {missing} missing, {mismatched} mismatched."
    ));
    Ok(1)
}

/// Record the sizes of variants generated before sizes were recorded.
#[command("media:backfill-variant-sizes")]
pub async fn backfill_variant_sizes(
    /// Optional morph name to limit to.
    model: Option<String>,
    /// Comma-separated media ids to limit to.
    #[arg(long)]
    ids: Option<String>,
    /// Only media with an id greater than this (resume a previous run).
    #[arg(long, default_value_t = 0)]
    after: i64,
    /// How many media to read per chunk.
    #[arg(long, default_value_t = 500)]
    chunk: u64,
    /// Measure and report, but record nothing.
    #[arg(long)]
    dry_run: bool,
    console: &mut Console,
) -> laravel::Result<()> {
    let ids = self::ids(ids.as_deref());
    let library = crate::media_library().await?;
    let mut total = VariantSizeBackfill::default();
    let mut after = after;
    loop {
        let media = self::chunk(model.as_deref(), ids.as_deref(), after, chunk.max(1), true).await?;
        let Some(last) = media.last() else { break };
        after = last.id;
        for media in &media {
            let backfill = library.backfill_variant_sizes(media, dry_run).await?;
            total.bytes += backfill.bytes;
            total.recorded.extend(backfill.recorded);
            total.unreadable.extend(backfill.unreadable);
        }
        console.line(format!("… up to media #{after}"));
    }
    let verb = if dry_run { "Would record" } else { "Recorded" };
    console.info(format!(
        "{verb} {} variant size(s), {} bytes; {} unreadable.",
        total.recorded.len(),
        total.bytes,
        total.unreadable.len()
    ));
    Ok(())
}

//! Moving, copying, replacing, attaching, drafts, clearing and deleting.

mod common;

use common::{owner, pdf, png, post};
use laravel::storage;
use laravel::testing::prelude::*;
use media_library_for_rust_laravel::data::{AddMedia, FileSource, Integrity, MediaTarget, UsageFilter};
use media_library_for_rust_laravel::{HasMedia, Media, MediaError, media_library};

#[laravel::test(app = common::create)]
async fn media_moves_to_another_owner_and_bucket(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let (from, to) = (post().await?, post().await?);
    let library = media_library().await?;
    let media = from
        .add_media(AddMedia::from_bytes(pdf(), "a.pdf").to_bucket("docs"))
        .await?;

    let moved = library
        .move_to(&media, MediaTarget::owner(owner(&to)).bucket("gallery"))
        .await?;

    assert_eq!(moved.id, media.id);
    assert_eq!(moved.model_id.as_deref(), Some(to.id.to_string().as_str()));
    assert_eq!(moved.bucket_name, "gallery");
    assert!(library.media_of(Some(owner(&from)), "docs").await?.is_empty());
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_copy_gets_its_own_row_and_shares_the_file(_app: Application) -> laravel::Result<()> {
    let disk = storage::fake("public")?;
    let (from, to) = (post().await?, post().await?);
    let library = media_library().await?;
    let media = from
        .add_media(AddMedia::from_bytes(png(6, 6), "p.png").to_bucket("gallery"))
        .await?;

    let copy = library
        .copy(&media, MediaTarget::owner(owner(&to)).bucket("gallery"))
        .await?;

    assert_ne!(copy.id, media.id);
    assert_ne!(copy.uuid, media.uuid);
    assert_eq!(copy.checksum, media.checksum);
    disk.assert_exists(&copy.original_path()).await;
    assert!(copy.has_generated_variant("thumb"));
    library.delete(&media).await?;
    disk.assert_exists(&copy.original_path()).await;
    Ok(())
}

#[laravel::test(app = common::create)]
async fn media_moves_to_another_disk(_app: Application) -> laravel::Result<()> {
    let public = storage::fake("public")?;
    let local = storage::fake("local")?;
    let post = post().await?;
    let library = media_library().await?;
    let media = post
        .add_media(AddMedia::from_bytes(png(6, 6), "p.png").to_bucket("gallery"))
        .await?;

    let moved = library.move_to_disk(&media, "local").await?;
    assert_eq!(moved.disk, "local");
    local.assert_exists(&moved.original_path()).await;
    public.assert_missing(&media.original_path()).await;

    let variants = library.move_variants_to_disk(&moved, "local").await?;
    assert_eq!(variants.disk_for("thumb"), "local");
    let unknown = library.move_to_disk(&media, "nowhere").await;
    assert!(
        matches!(unknown, Err(MediaError::DiskDoesNotExist { .. })),
        "{unknown:?}"
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_replaced_file_keeps_the_row(_app: Application) -> laravel::Result<()> {
    let disk = storage::fake("public")?;
    let post = post().await?;
    let library = media_library().await?;
    let media = post
        .add_media(AddMedia::from_bytes(png(6, 6), "p.png").to_bucket("gallery"))
        .await?;

    let replaced = library
        .replace(
            &media,
            FileSource::Bytes {
                bytes: png(12, 8),
                name: Some("q.png".to_owned()),
            },
        )
        .await?;

    assert_eq!(replaced.id, media.id);
    assert_eq!(replaced.uuid, media.uuid);
    assert_eq!((replaced.width, replaced.height), (Some(12), Some(8)));
    assert_ne!(replaced.checksum, media.checksum);
    disk.assert_exists(&replaced.original_path()).await;
    if replaced.original_path() != media.original_path() {
        disk.assert_missing(&media.original_path()).await;
    }
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_draft_binds_to_its_owner(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let post = post().await?;
    let library = media_library().await?;

    let draft = library.add(AddMedia::from_bytes(pdf(), "draft.pdf").as_draft()).await?;
    assert!(draft.is_draft());
    let token = draft.draft_token.clone().unwrap_or_default();

    let bound = library.bind_draft(&token, owner(&post), "docs").await?;
    assert!(!bound.is_draft());
    assert_eq!(bound.bucket_name, "docs");
    let again = library.bind_draft(&token, owner(&post), "docs").await;
    assert!(again.is_err(), "{again:?}");
    Ok(())
}

#[laravel::test(app = common::create)]
async fn expired_drafts_are_pruned(_app: Application) -> laravel::Result<()> {
    let disk = storage::fake("public")?;
    let library = media_library().await?;
    let fresh = library.add(AddMedia::from_string("fresh").as_draft()).await?;
    let stale = library.add(AddMedia::from_string("stale").as_draft()).await?;
    Media::query()
        .filter(Media::id.eq(stale.id))
        .update()
        .draft_expires_at(Some(laravel::time::Timestamp::UNIX_EPOCH))
        .await?;

    assert_eq!(library.prune_drafts().await?, 1);

    assert!(library.find(&fresh.uuid.to_string()).await?.is_some());
    assert!(library.find(&stale.uuid.to_string()).await?.is_none());
    disk.assert_missing(&stale.original_path()).await;
    Ok(())
}

#[laravel::test(app = common::create)]
async fn global_media_attaches_to_an_owner(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let post = post().await?;
    let library = media_library().await?;
    let media = library.add(AddMedia::from_bytes(pdf(), "a.pdf")).await?;

    let attached = post.media().attach(&media, "docs").await?;

    // A new row for the owner, sharing the global media's stored file.
    assert_ne!(attached.id, media.id);
    assert_eq!(attached.original_path(), media.original_path());
    assert_eq!(attached.model_id.as_deref(), Some(post.id.to_string().as_str()));
    assert!(post.media().has("docs").await?);
    assert_eq!(
        post.media().first("docs").await?.map(|media| media.id),
        Some(attached.id)
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn clearing_a_bucket_deletes_its_files(_app: Application) -> laravel::Result<()> {
    let disk = storage::fake("public")?;
    let post = post().await?;
    let a = post.add_media(AddMedia::from_string("a").to_bucket("docs")).await?;
    let b = post.add_media(AddMedia::from_string("b").to_bucket("docs")).await?;
    post.add_media(AddMedia::from_string("c").to_bucket("gallery")).await?;

    assert_eq!(post.media().clear("docs").await?, 2);

    disk.assert_missing(&a.original_path()).await;
    disk.assert_missing(&b.original_path()).await;
    assert_eq!(post.get_media("gallery").await?.len(), 1);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn usage_and_integrity_are_measured(_app: Application) -> laravel::Result<()> {
    let disk = storage::fake("public")?;
    let post = post().await?;
    let library = media_library().await?;
    let media = post
        .add_media(AddMedia::from_bytes(png(6, 6), "p.png").to_bucket("gallery"))
        .await?;

    let usage = library
        .usage(UsageFilter {
            owner: Some(owner(&post)),
            ..UsageFilter::default()
        })
        .await?;
    assert_eq!(usage.original_bytes, u64::try_from(media.size).unwrap_or(0));
    assert_eq!(usage.variant_bytes, media.variants_size());
    assert!(usage.variant_bytes > 0);
    assert_eq!(usage.total_bytes(), usage.original_bytes + usage.variant_bytes);

    assert_eq!(library.verify(&media).await?, Integrity::Intact);
    disk.put(&media.original_path(), b"tampered".to_vec()).await?;
    assert_eq!(library.verify(&media).await?, Integrity::Mismatched);
    disk.delete(&media.original_path()).await?;
    assert_eq!(library.verify(&media).await?, Integrity::Missing);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn variants_regenerate_and_backfill(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let post = post().await?;
    let library = media_library().await?;
    let media = post
        .add_media(AddMedia::from_bytes(png(6, 6), "p.png").to_bucket("gallery"))
        .await?;

    assert_eq!(
        library.regenerate(media.clone(), Vec::new(), false).await?,
        [] as [std::string::String; 0]
    );
    let mut forced = library
        .regenerate(media.clone(), vec!["thumb".to_owned()], true)
        .await?;
    forced.sort();
    assert_eq!(forced, ["thumb"]);

    let backfill = library.backfill_variant_sizes(&media, true).await?;
    assert_eq!(backfill.recorded, [] as [std::string::String; 0]);
    Ok(())
}

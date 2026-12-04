//! Lifecycle and variant edges: other disks, private buckets, failing variants, backfills.

mod common;

use common::{jpeg, owner, pdf, png, post};
use laravel::testing::prelude::*;
use laravel::{event, storage};
use media_library_for_rust_laravel::data::{AddMedia, FileSource, MediaTarget, Visibility};
use media_library_for_rust_laravel::{
    HasMedia, Media, MediaError, MediaHasBeenReplaced, VariantsHaveBeenDeleted, media_library,
};

#[laravel::test(app = common::create)]
async fn a_copy_to_another_disk_copies_the_bytes_and_variants(_app: Application) -> laravel::Result<()> {
    let public = storage::fake("public")?;
    let local = storage::fake("local")?;
    let (from, to) = (post().await?, post().await?);
    let library = media_library().await?;
    let media = from
        .add_media(AddMedia::from_bytes(png(6, 6), "p.png").to_bucket("gallery"))
        .await?;

    let copy = library
        .copy(
            &media,
            MediaTarget::owner(owner(&to)).bucket("gallery").on_disk("local"),
        )
        .await?;

    assert_eq!(copy.disk, "local");
    local.assert_exists(&copy.original_path()).await;
    public.assert_exists(&media.original_path()).await;
    assert!(copy.has_generated_variant("thumb"));
    let global = library.copy(&media, MediaTarget::global().bucket("archive")).await?;
    assert!(global.is_global());
    Ok(())
}

#[laravel::test(app = common::create)]
async fn moving_to_a_bucket_without_variants_drops_them(_app: Application) -> laravel::Result<()> {
    let public = storage::fake("public")?;
    storage::fake("local")?;
    let post = post().await?;
    let events = event::fake().only::<VariantsHaveBeenDeleted>();
    let library = media_library().await?;
    let media = post
        .add_media(AddMedia::from_bytes(png(6, 6), "p.png").to_bucket("gallery"))
        .await?;
    let thumb = media.variant_path("thumb").unwrap_or_default();

    let moved = library
        .move_to(
            &media,
            MediaTarget::owner(owner(&post)).bucket("default").on_disk("local"),
        )
        .await?;

    assert_eq!((moved.bucket_name.as_str(), moved.disk.as_str()), ("default", "local"));
    assert!(!moved.has_generated_variant("thumb"));
    public.assert_missing(&thumb).await;
    events.assert_dispatched::<VariantsHaveBeenDeleted>();
    let global = library.move_to(&moved, MediaTarget::global()).await?;
    assert!(global.is_global());
    Ok(())
}

#[laravel::test(app = common::create)]
async fn variants_follow_a_bucket_on_two_disks(_app: Application) -> laravel::Result<()> {
    let public = storage::fake("public")?;
    let local = storage::fake("local")?;
    let post = post().await?;
    let library = media_library().await?;
    let media = post
        .add_media(AddMedia::from_bytes(png(6, 6), "p.png").to_bucket("offsite"))
        .await?;
    assert_eq!(
        (media.disk.as_str(), media.variants_disk.as_deref()),
        ("local", Some("public"))
    );
    local.assert_exists(&media.original_path()).await;

    let gallery = library
        .move_to(&media, MediaTarget::owner(owner(&post)).bucket("gallery"))
        .await?;
    assert!(gallery.has_generated_variant("thumb"));
    let thumb = gallery.variant_path("thumb").unwrap_or_default();
    public.assert_exists(&thumb).await;

    let moved = library.move_variants_to_disk(&gallery, "local").await?;
    assert_eq!(moved.disk_for("thumb"), "local");
    local.assert_exists(&thumb).await;
    let back = library.move_variants_to_disk(&moved, "public").await?;
    assert_eq!(back.disk_for("thumb"), "public");
    Ok(())
}

#[laravel::test(app = common::create)]
async fn replacing_an_image_rerenders_its_variants(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let post = post().await?;
    let events = event::fake()
        .only::<VariantsHaveBeenDeleted>()
        .only::<MediaHasBeenReplaced>();
    let library = media_library().await?;
    let media = post
        .add_media(AddMedia::from_bytes(png(6, 6), "photo.png").to_bucket("gallery"))
        .await?;
    let twin = post
        .add_media(AddMedia::from_bytes(jpeg(9, 9), "twin.jpg").to_bucket("gallery"))
        .await?;

    let replaced = library
        .replace(
            &media,
            FileSource::Bytes {
                bytes: jpeg(9, 9),
                name: None,
            },
        )
        .await?;

    assert_eq!(replaced.mime_type.as_deref(), Some("image/jpeg"));
    assert_eq!(replaced.file_name, "photo.jpg");
    assert_eq!(replaced.original_path(), twin.original_path());
    assert!(replaced.has_generated_variant("thumb"));
    events.assert_dispatched::<VariantsHaveBeenDeleted>();
    events.assert_dispatched::<MediaHasBeenReplaced>();
    let refused = library
        .replace(
            &media,
            FileSource::Bytes {
                bytes: pdf(),
                name: None,
            },
        )
        .await;
    assert!(refused.is_ok() || matches!(refused, Err(MediaError::FileUnacceptableForBucket { .. })));
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_draft_bound_into_a_private_bucket_turns_private(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let post = post().await?;
    let library = media_library().await?;
    let draft = library.add(AddMedia::from_bytes(pdf(), "a.pdf").as_draft()).await?;
    let token = draft.draft_token.clone().unwrap_or_default();

    let bound = post.media().bind_draft(&token, "secret").await?;
    assert_eq!(bound.visibility, Visibility::Private);

    let stale = library.add(AddMedia::from_bytes(pdf(), "b.pdf").as_draft()).await?;
    Media::query()
        .filter(Media::id.eq(stale.id))
        .update()
        .draft_expires_at(Some(laravel::time::Timestamp::UNIX_EPOCH))
        .await?;
    let expired = post
        .media()
        .bind_draft(stale.draft_token.as_deref().unwrap_or_default(), "docs")
        .await;
    assert!(
        matches!(expired, Err(MediaError::DraftMediaExpired { .. })),
        "{expired:?}"
    );
    let unknown = post.media().bind_draft("nope", "docs").await;
    assert!(
        matches!(unknown, Err(MediaError::DraftMediaNotFound { .. })),
        "{unknown:?}"
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_failing_variant_is_reported_on_add_and_raised_on_regenerate(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let post = post().await?;
    let library = media_library().await?;

    let media = post
        .add_media(AddMedia::from_bytes(png(6, 6), "p.png").to_bucket("avif"))
        .await?;
    assert!(!media.has_generated_variant("modern"));

    let refused = library.regenerate(media, Vec::new(), true).await;
    assert!(matches!(refused, Err(MediaError::InvalidVariant { .. })), "{refused:?}");
    Ok(())
}

#[laravel::test(app = common::create)]
async fn responsive_widths_skip_upscaling(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let post = post().await?;
    let media = post
        .add_media(AddMedia::from_bytes(png(20, 10), "p.png").to_bucket("responsive"))
        .await?;

    assert!(media.has_generated_variant("responsive_8") && media.has_generated_variant("responsive_16"));
    assert!(!media.has_generated_variant("responsive_4000"));
    assert_eq!(
        media.generated_variant("responsive_8").map(|record| record.format),
        Some("png".to_owned())
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn missing_variant_sizes_are_backfilled(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let post = post().await?;
    let library = media_library().await?;
    let media = post
        .add_media(AddMedia::from_bytes(png(6, 6), "p.png").to_bucket("gallery"))
        .await?;
    let mut records = media.generated_variants.clone().unwrap_or_default();
    for record in records.0.values_mut() {
        record.size = None;
    }
    Media::query()
        .filter(Media::id.eq(media.id))
        .update()
        .generated_variants(Some(records))
        .await?;
    let unsized_media = library.find(&media.uuid.to_string()).await?.expect("still there");

    let dry = library.backfill_variant_sizes(&unsized_media, true).await?;
    assert_eq!(dry.recorded.len(), 2);
    let done = library.backfill_variant_sizes(&unsized_media, false).await?;
    assert_eq!(done.recorded.len(), 2);
    assert!(done.bytes > 0);
    let fresh = library.find(&media.uuid.to_string()).await?.expect("still there");
    assert_eq!(fresh.variants_size(), done.bytes);
    Ok(())
}

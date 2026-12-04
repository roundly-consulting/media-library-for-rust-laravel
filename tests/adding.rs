//! Adding files: buckets, deduplication, placeholders, variants, single-file buckets.

mod common;

use common::{Post, jpeg, owner, pdf, png, post};
use laravel::storage;
use laravel::testing::prelude::*;
use media_library_for_rust_laravel::data::{AddMedia, FileSource};
use media_library_for_rust_laravel::{HasMedia, Media, MediaError, media_library};

#[laravel::test(app = common::create)]
async fn a_file_lands_in_the_bucket_with_its_metadata(_app: Application) -> laravel::Result<()> {
    let disk = storage::fake("public")?;
    let post = post().await?;

    let media = post
        .add_media(AddMedia::from_bytes(png(20, 10), "Holiday Photo.png").to_bucket("gallery"))
        .await?;

    assert_eq!(media.bucket_name, "gallery");
    assert_eq!(media.name, "Holiday Photo");
    assert_eq!(media.file_name, "Holiday-Photo.png");
    assert_eq!(media.mime_type.as_deref(), Some("image/png"));
    assert_eq!((media.width, media.height), (Some(20), Some(10)));
    assert_eq!(media.order_column, Some(1));
    assert!(media.checksum.as_deref().is_some_and(|sum| sum.len() == 64));
    assert!(
        media
            .placeholders
            .as_ref()
            .is_some_and(|p| p.thumbhash.is_some() && p.blurhash.is_some())
    );
    disk.assert_exists(&media.original_path()).await;
    assert!(media.has_generated_variant("thumb"));
    assert!(media.has_generated_variant("small"));
    assert_eq!(
        media.generated_variant("small").map(|v| v.format),
        Some("webp".to_owned())
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_mime_type_outside_the_bucket_is_refused(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let post = post().await?;

    let refused = post
        .add_media(AddMedia::from_bytes(pdf(), "cv.pdf").to_bucket("avatar"))
        .await;

    assert!(
        matches!(refused, Err(MediaError::FileUnacceptableForBucket { .. })),
        "{refused:?}"
    );
    assert_eq!(Media::query().count().await?, 0);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_file_over_the_bucket_limit_is_refused(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let post = post().await?;

    let refused = post
        .add_media(AddMedia::from_bytes(vec![b'a'; 200], "notes.txt").to_bucket("docs"))
        .await;

    assert!(
        matches!(refused, Err(MediaError::FileUnacceptableForBucket { .. })),
        "{refused:?}"
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn an_image_below_the_minimum_dimensions_is_refused(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let post = post().await?;

    let refused = post
        .add_media(AddMedia::from_bytes(png(10, 10), "tiny.png").to_bucket("big"))
        .await;

    assert!(
        matches!(refused, Err(MediaError::FileUnacceptableForBucket { .. })),
        "{refused:?}"
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_single_file_bucket_keeps_only_the_newest(_app: Application) -> laravel::Result<()> {
    let disk = storage::fake("public")?;
    let post = post().await?;

    let first = post
        .add_media(AddMedia::from_bytes(png(4, 4), "a.png").to_bucket("avatar"))
        .await?;
    let second = post
        .add_media(AddMedia::from_bytes(jpeg(5, 5), "b.jpg").to_bucket("avatar"))
        .await?;

    let kept = media_library().await?.media_of(Some(owner(&post)), "avatar").await?;
    assert_eq!(kept.iter().map(|media| media.id).collect::<Vec<_>>(), vec![second.id]);
    disk.assert_missing(&first.original_path()).await;
    Ok(())
}

#[laravel::test(app = common::create)]
async fn identical_files_share_one_stored_original(_app: Application) -> laravel::Result<()> {
    let disk = storage::fake("public")?;
    let post = post().await?;
    let bytes = pdf();

    let first = post
        .add_media(AddMedia::from_bytes(bytes.clone(), "one.pdf").to_bucket("docs"))
        .await?;
    let second = post
        .add_media(AddMedia::from_bytes(bytes, "two.pdf").to_bucket("docs"))
        .await?;

    assert_eq!(first.original_path(), second.original_path());
    assert_eq!(second.order_column, Some(2));

    let library = media_library().await?;
    library.delete(&first).await?;
    disk.assert_exists(&second.original_path()).await;
    library.delete(&second).await?;
    disk.assert_missing(&second.original_path()).await;
    Ok(())
}

#[laravel::test(app = common::create)]
async fn global_media_has_no_owner(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;

    let media = media_library()
        .await?
        .add(AddMedia::from_string("hello").using_name("Greeting"))
        .await?;

    assert_eq!((media.model_type.as_deref(), media.model_id.as_deref()), (None, None));
    assert_eq!(media.name, "Greeting");
    assert_eq!(media.mime_type.as_deref(), Some("text/plain"));
    assert_eq!(media.extension.as_deref(), Some("txt"));
    Ok(())
}

#[laravel::test(app = common::create)]
async fn base64_and_disk_sources_are_read(_app: Application) -> laravel::Result<()> {
    let disk = storage::fake("public")?;
    let library = media_library().await?;

    let encoded = library
        .add(AddMedia::from_base64("data:text/plain;base64,aGVsbG8gd29ybGQ="))
        .await?;
    assert_eq!(encoded.size, 11);
    let broken = library.add(AddMedia::from_base64("!!!")).await;
    assert!(matches!(broken, Err(MediaError::InvalidBase64Data)), "{broken:?}");

    disk.put("incoming/report.pdf", pdf()).await?;
    let adopted = library
        .add(AddMedia::from_disk("public", "incoming/report.pdf"))
        .await?;
    assert_eq!(adopted.file_name, "report.pdf");
    let missing = library.add(AddMedia::from_disk("public", "incoming/none.pdf")).await;
    assert!(
        matches!(missing, Err(MediaError::FileDoesNotExist { .. })),
        "{missing:?}"
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_lying_extension_is_corrected(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;

    let media = media_library()
        .await?
        .add(AddMedia::from_bytes(png(3, 3), "invoice.php"))
        .await?;

    assert_eq!(media.mime_type.as_deref(), Some("image/png"));
    assert_eq!(media.extension.as_deref(), Some("png"));
    assert_eq!(
        std::path::Path::new(&media.file_name)
            .extension()
            .and_then(|ext| ext.to_str()),
        Some("png")
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn an_unsaved_owner_is_refused(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let ghost = media_library_for_rust_laravel::ModelRef::new(post().await?.media_owner().kind, 999_999);

    let refused = media_library().await?.add(AddMedia::from_string("x").to(ghost)).await;

    assert!(
        matches!(refused, Err(MediaError::MediaOwnerNotSaved { .. })),
        "{refused:?}"
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_missing_path_is_refused(_app: Application) -> laravel::Result<()> {
    let refused = media_library()
        .await?
        .add(AddMedia::from_path("/nonexistent/file.png"))
        .await;
    assert!(
        matches!(refused, Err(MediaError::FileDoesNotExist { .. })),
        "{refused:?}"
    );
    let _ = FileSource::Path("/x".into());
    let _: Option<Post> = None;
    Ok(())
}

fn scoped(scope: &'static str) -> Application {
    common::configure()
        .with_envs([("MEDIA_DEDUPLICATE_SCOPE", scope)])
        .create()
}

fn owner_scoped() -> Application {
    scoped("owner")
}

fn prefix_scoped() -> Application {
    scoped("path_prefix")
}

#[laravel::test(app = owner_scoped)]
async fn owner_scope_shares_only_within_one_owner(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let (a, b) = (post().await?, post().await?);

    let first = a
        .add_media(AddMedia::from_bytes(pdf(), "1.pdf").to_bucket("docs"))
        .await?;
    let same_owner = a
        .add_media(AddMedia::from_bytes(pdf(), "2.pdf").to_bucket("docs"))
        .await?;
    let other_owner = b
        .add_media(AddMedia::from_bytes(pdf(), "3.pdf").to_bucket("docs"))
        .await?;
    let global = media_library().await?.add(AddMedia::from_bytes(pdf(), "4.pdf")).await?;
    let global_twin = media_library().await?.add(AddMedia::from_bytes(pdf(), "5.pdf")).await?;

    assert_eq!(first.original_path(), same_owner.original_path());
    assert_ne!(first.original_path(), other_owner.original_path());
    assert_ne!(first.original_path(), global.original_path());
    assert_eq!(global.original_path(), global_twin.original_path());
    Ok(())
}

#[laravel::test(app = prefix_scoped)]
async fn path_prefix_scope_shares_under_one_prefix(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let library = media_library().await?;

    let first = library.add(AddMedia::from_bytes(pdf(), "1.pdf")).await?;
    let second = library.add(AddMedia::from_bytes(pdf(), "2.pdf")).await?;

    assert_eq!(first.original_path(), second.original_path());
    Ok(())
}

fn no_dedup() -> Application {
    common::configure()
        .with_envs([("MEDIA_DEDUPLICATE", "false"), ("MEDIA_PLACEHOLDERS_BLURHASH", "false")])
        .create()
}

#[laravel::test(app = no_dedup)]
async fn without_deduplication_every_file_is_its_own(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let library = media_library().await?;

    let first = library.add(AddMedia::from_bytes(png(4, 4), "1.png")).await?;
    let second = library.add(AddMedia::from_bytes(png(4, 4), "2.png")).await?;

    assert_ne!(first.original_path(), second.original_path());
    assert!(first.thumbhash().is_some() && first.blurhash().is_none());
    Ok(())
}

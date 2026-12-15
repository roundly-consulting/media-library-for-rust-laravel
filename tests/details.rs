//! The fake's every method, factories, model helpers, DNS fakes and the stream route's edges.

mod common;

use std::sync::Arc;

use common::{owner, pdf, png, post};
use laravel::storage;
use laravel::testing::prelude::*;
use media_library_for_rust_laravel::data::{
    AddMedia, Adoption, FileSource, Integrity, IssueDirectUpload, MediaTarget, UsageFilter,
};
use media_library_for_rust_laravel::remote::fetch::FetchOptions;
use media_library_for_rust_laravel::remote::resolver::{DnsFake, HostResolver, SystemResolver};
use media_library_for_rust_laravel::{
    HasMedia, Media, MediaError, MediaLibraryApi, MediaLibraryFake, MediaUpload, Recorded, TemporaryUrlOptions,
    media_library,
};

fn with_uploads() -> Application {
    common::configure()
        .with_env("MEDIA_DIRECT_UPLOADS_ENABLED", "true")
        .create()
}

#[laravel::test(app = with_uploads)]
async fn the_fake_records_every_write(app: Application) -> laravel::Result<()> {
    let disk = storage::fake("public")?;
    disk.put("a.pdf", pdf()).await?;
    let fake = Arc::new(MediaLibraryFake::default());
    app.swap_as(fake.clone() as Arc<dyn MediaLibraryApi>);
    let post = post().await?;
    let library = media_library().await?;
    let media = library
        .add(AddMedia::from_string("x").to(owner(&post)).to_bucket("docs"))
        .await?;

    library.attach(&media, Some(owner(&post)), "docs").await?;
    let draft = library.add(AddMedia::from_string("d").as_draft()).await?;
    library
        .bind_draft(draft.draft_token.as_deref().unwrap_or_default(), owner(&post), "docs")
        .await?;
    library.move_to(&media, MediaTarget::global()).await?;
    library.move_to_disk(&media, "local").await?;
    library.move_variants_to_disk(&media, "local").await?;
    library.copy(&media, MediaTarget::owner(owner(&post))).await?;
    library
        .replace(
            &media,
            FileSource::Bytes {
                bytes: pdf(),
                name: None,
            },
        )
        .await?;
    library.regenerate(media.clone(), vec!["thumb".into()], true).await?;
    library.backfill_variant_sizes(&media, false).await?;
    library.prune_drafts().await?;
    let ticket = library
        .issue_upload(IssueDirectUpload::new("a.pdf", 10).to_bucket("docs"))
        .await?;
    assert_ne!(ticket.token, "");
    library.adopt_upload(&ticket.token, Adoption::default()).await?;
    disk.put("_uploads/a.pdf", pdf()).await?;
    library
        .adopt_from_disk(AddMedia::from_disk("public", "_uploads/a.pdf"))
        .await?;
    let pending = library
        .issue_upload(IssueDirectUpload::new("b.pdf", 10).to_bucket("docs"))
        .await?;
    library.abort_upload(&pending.token).await?;
    library.prune_uploads().await?;
    library.clear(None, "docs").await?;

    assert_eq!(fake.recorded().len(), 18); // backfill is a read in the fake: a dry run
    fake.assert_recorded(|call| matches!(call, Recorded::Moved { .. }));
    fake.assert_recorded(|call| matches!(call, Recorded::UploadIssued { bucket, .. } if bucket == "docs"));
    assert_eq!(Media::query().count().await?, 0);

    assert!(library.media_of(Some(owner(&post)), "docs").await?.is_empty());
    assert!(library.find("nope").await?.is_none());
    assert_eq!(library.usage(UsageFilter::default()).await?.total_bytes(), 0);
    assert!(library.vet_url("http://10.0.0.1/").await.is_err());
    assert!(
        library
            .fetch_url("http://10.0.0.1/", FetchOptions::new())
            .await
            .is_err()
    );
    Ok(())
}

#[test]
#[should_panic(expected = "deleted")]
fn the_fake_fails_on_a_missing_delete() {
    MediaLibraryFake::default().assert_deleted(None);
}

#[test]
#[should_panic(expected = "no matching call")]
fn the_fake_fails_on_an_unexpected_call() {
    let fake = MediaLibraryFake::default();
    fake.assert_not_recorded(|_| true);
    fake.assert_recorded(|_| true);
}

#[laravel::test(app = common::create)]
async fn factories_and_model_helpers(_app: Application) -> laravel::Result<()> {
    let global = Media::factory().global().create().await?;
    let private = Media::factory().private().image().create().await?;
    let upload = MediaUpload::factory().create().await?;

    assert!(global.is_global() && global.owner().is_none() && !global.is_draft() && !global.is_trashed());
    assert!(private.is_private() && !private.is_public() && private.is_image());
    assert_eq!(private.width, Some(800));
    assert!(global.directory().contains(&global.uuid.to_string()));
    assert_eq!(global.variant_path("thumb"), None);
    assert_eq!(global.disk_for(""), "public");
    assert_eq!(global.thumbhash(), None);
    assert_eq!(global.placeholder_data_uri(), None);
    assert!(upload.path.starts_with("_uploads/"));
    Ok(())
}

#[laravel::test(app = common::create)]
async fn custom_properties_read_by_dotted_key(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let media = media_library()
        .await?
        .add(
            AddMedia::from_string("x")
                .with_custom_properties(serde_json::json!({ "seo": { "alt": "A cat" } }))
                .with_property("credit", serde_json::json!("Ada")),
        )
        .await?;

    assert_eq!(media.custom_property("seo.alt"), Some(serde_json::json!("A cat")));
    assert_eq!(media.custom_property("credit"), Some(serde_json::json!("Ada")));
    assert_eq!(media.custom_property("seo.none"), None);
    Ok(())
}

#[tokio::test]
async fn the_dns_fake_records_lookups() {
    let dns = DnsFake::new()
        .resolve("a.example", ["93.184.216.34", "93.184.216.34"])
        .unresolvable("b.example");
    dns.assert_nothing_looked_up();
    assert_eq!(HostResolver::resolve(&dns, "a.example").await, ["93.184.216.34"]);
    assert_eq!(
        HostResolver::resolve(&dns, "b.example").await,
        [] as [std::string::String; 0]
    );
    dns.assert_looked_up("a.example", Some(1));
    assert_eq!(dns.lookups(), ["a.example", "b.example"]);
    assert!(
        SystemResolver
            .resolve("localhost")
            .await
            .iter()
            .any(|address| address == "127.0.0.1" || address == "::1")
    );
}

#[laravel::test(app = common::create)]
async fn the_stream_route_serves_images_inline_and_refuses_the_rest(app: Application) -> laravel::Result<()> {
    let disk = storage::fake("public")?;
    let post = post().await?;
    let library = media_library().await?;
    let media = post
        .add_media(AddMedia::from_bytes(png(6, 6), "p.png").to_bucket("gallery"))
        .await?;
    let signed = |url: String| {
        url::Url::parse(&url)
            .map(|parsed| format!("{}?{}", parsed.path(), parsed.query().unwrap_or_default()))
            .unwrap_or(url)
    };

    let inline = library
        .temporary_url(
            &media,
            "",
            None,
            TemporaryUrlOptions {
                download: false,
                name: Some("x.png".into()),
            },
        )
        .await?;
    let response = app.get(signed(inline)).await;
    response.assert_ok();
    response.assert_header_contains("content-disposition", "inline");

    let unknown = library
        .temporary_url(&media, "huge", None, TemporaryUrlOptions::default())
        .await;
    assert!(unknown.is_err());

    let gone = library
        .temporary_url(
            &media,
            "thumb",
            Some(laravel::time::Moment::from(laravel::now())),
            TemporaryUrlOptions {
                download: true,
                name: None,
            },
        )
        .await?;
    disk.delete(&media.variant_path("thumb").unwrap_or_default()).await?;
    app.get(signed(gone)).await.assert_client_error();
    Ok(())
}

fn verifying() -> Application {
    common::configure()
        .with_envs([
            ("MEDIA_VERIFY_CHECKSUM_ON_READ", "true"),
            ("MEDIA_URL_FALLBACK_TO_ORIGINAL", "true"),
        ])
        .create()
}

#[laravel::test(app = verifying)]
async fn a_changed_file_is_not_streamed(app: Application) -> laravel::Result<()> {
    let disk = storage::fake("public")?;
    let library = media_library().await?;
    let media = library.add(AddMedia::from_bytes(pdf(), "a.pdf")).await?;

    assert_eq!(library.url(&media, "thumb").await?, library.url(&media, "").await?);
    let url = library
        .temporary_url(
            &media,
            "",
            None,
            TemporaryUrlOptions {
                download: true,
                name: None,
            },
        )
        .await?;
    let path = url::Url::parse(&url)
        .map(|parsed| format!("{}?{}", parsed.path(), parsed.query().unwrap_or_default()))
        .unwrap_or(url);
    app.get(&path).await.assert_ok();
    disk.put(&media.original_path(), b"changed".to_vec()).await?;
    app.get(&path).await.assert_server_error();
    assert_eq!(library.verify(&media).await?, Integrity::Mismatched);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_missing_disk_is_named(_app: Application) -> laravel::Result<()> {
    let refused = media_library()
        .await?
        .add(AddMedia::from_string("x").use_disk("nowhere"))
        .await;
    assert!(
        matches!(refused, Err(MediaError::DiskDoesNotExist { .. })),
        "{refused:?}"
    );
    Ok(())
}

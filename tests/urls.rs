//! Public URLs, temporary URLs and the signed stream route.

mod common;

use common::{pdf, png, post};
use laravel::storage;
use laravel::testing::prelude::*;
use media_library_for_rust_laravel::data::{AddMedia, Visibility};
use media_library_for_rust_laravel::{HasMedia, MediaError, TemporaryUrlOptions, media_library};

fn path_of(url: &str) -> String {
    url::Url::parse(url).map_or_else(
        |_| url.to_owned(),
        |parsed| {
            let mut path = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                path.push('?');
                path.push_str(query);
            }
            path
        },
    )
}

#[laravel::test(app = common::create)]
async fn public_media_has_a_url_per_variant(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let post = post().await?;
    let library = media_library().await?;
    let media = post
        .add_media(AddMedia::from_bytes(png(6, 6), "p.png").to_bucket("gallery"))
        .await?;

    let original = library.url(&media, "").await?;
    let thumb = library.url(&media, "thumb").await?;

    assert!(original.ends_with(&media.original_path()), "{original}");
    assert!(
        thumb.ends_with(&media.variant_path("thumb").unwrap_or_default()),
        "{thumb}"
    );
    let unknown = library.url(&media, "huge").await;
    assert!(matches!(unknown, Err(MediaError::InvalidVariant { .. })), "{unknown:?}");
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_bucket_without_media_gives_its_fallback_url(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let post = post().await?;

    assert_eq!(post.media().url("secret", "").await?, "https://example.com/none.png");
    Ok(())
}

#[laravel::test(app = common::create)]
async fn private_media_has_no_public_url(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let post = post().await?;
    let media = post
        .add_media(AddMedia::from_bytes(pdf(), "s.pdf").to_bucket("secret"))
        .await?;

    assert_eq!(media.visibility, Visibility::Private);
    let refused = media_library().await?.url(&media, "").await;
    assert!(matches!(refused, Err(MediaError::MediaCannotBeStreamed)), "{refused:?}");
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_signed_url_streams_the_file(app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let post = post().await?;
    let library = media_library().await?;
    let media = post
        .add_media(AddMedia::from_bytes(pdf(), "s.pdf").to_bucket("secret"))
        .await?;

    let options = TemporaryUrlOptions {
        download: true,
        name: Some("report.pdf".to_owned()),
    };
    let url = library.temporary_url(&media, "", None, options).await?;
    let response = app.get(path_of(&url)).await;
    response.assert_ok();
    assert_eq!(response.text().as_bytes(), pdf().as_slice());
    response.assert_download("report.pdf");

    app.get(format!("/media/{}", media.uuid)).await.assert_forbidden();
    Ok(())
}

#[laravel::test(app = common::create)]
async fn the_stream_route_refuses_unknown_variants(app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let post = post().await?;
    let library = media_library().await?;
    let media = post
        .add_media(AddMedia::from_bytes(png(6, 6), "p.png").to_bucket("gallery"))
        .await?;

    let thumb = library
        .temporary_url(
            &media,
            "thumb",
            None,
            TemporaryUrlOptions {
                download: true,
                name: None,
            },
        )
        .await?;
    let response = app.get(path_of(&thumb)).await;
    response.assert_ok();
    response.assert_header("content-type", "image/png");
    Ok(())
}

fn cdn() -> Application {
    common::configure()
        .with_envs([
            ("MEDIA_CDN_ENABLED", "true"),
            ("MEDIA_CDN_URL", "https://cdn.example.com/"),
        ])
        .create()
}

#[laravel::test(app = cdn)]
async fn a_cdn_rewrites_public_urls_with_a_cache_bust(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let media = media_library().await?.add(AddMedia::from_bytes(pdf(), "a.pdf")).await?;

    let url = media_library().await?.url(&media, "").await?;

    let stamp = media.updated_at.map_or_default(laravel::time::Timestamp::as_second);
    assert!(url.starts_with("https://cdn.example.com/"), "{url}");
    assert!(url.ends_with(&format!("{}?v={stamp}", media.original_path())), "{url}");
    Ok(())
}

fn cdn_without_url() -> Application {
    common::configure().with_envs([("MEDIA_CDN_ENABLED", "true")]).create()
}

#[laravel::test(app = cdn_without_url)]
async fn a_cdn_without_a_url_passes_urls_through(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let media = media_library().await?.add(AddMedia::from_bytes(pdf(), "a.pdf")).await?;

    let url = media_library().await?.url(&media, "").await?;

    assert!(!url.contains("cdn.example.com") && !url.contains("?v="), "{url}");
    Ok(())
}

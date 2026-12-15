//! The claude.ai chat review findings (2026-12-15), pinned.

mod common;

use std::sync::Arc;

use common::{owner, pdf, png, post};
use futures_util::StreamExt;
use laravel::event::Event;
use laravel::storage;
use laravel::testing::prelude::*;
use media_library_for_rust_laravel::data::{AddMedia, Adoption, FileSource, IssueDirectUpload};
use media_library_for_rust_laravel::jobs::GenerateVariantsJob;
use media_library_for_rust_laravel::{
    Media, MediaError, MediaHasBeenAdded, MediaLibraryApi, MediaLibraryFake, VariantHasBeenGenerated, media_library,
};

fn with_uploads() -> Application {
    common::configure()
        .with_envs([
            ("MEDIA_DIRECT_UPLOADS_ENABLED", "true"),
            ("MEDIA_DIRECT_UPLOADS_ADOPTABLE_PREFIXES", "incoming/"),
        ])
        .create()
}

/// Every file under `directory` on the fake `public` disk.
async fn files_under(directory: &str) -> Vec<String> {
    let disk = storage::disk("public").expect("the public disk");
    let mut files = disk.all_files(directory.trim_end_matches('/'));
    let mut found = Vec::new();
    while let Some(Ok(file)) = files.next().await {
        found.push(file);
    }
    found
}

// 1: a host rollback keeps the staged object, so the ticket can be adopted again.
#[laravel::test(app = with_uploads)]
async fn f1_a_rolled_back_adoption_keeps_the_staged_object(_app: Application) -> laravel::Result<()> {
    let disk = storage::fake("public")?;
    let post = post().await?;
    let library = media_library().await?;
    let ticket = library
        .issue_upload(
            IssueDirectUpload::new("report.pdf", 64)
                .to(owner(&post))
                .to_bucket("docs"),
        )
        .await?;
    disk.put(&ticket.key, pdf()).await?;

    let rolled_back: laravel::Result<()> = laravel::db::transaction(async |_| {
        library.adopt_upload(&ticket.token, Adoption::default()).await?;
        Err(laravel::Error::msg("the host rolls back"))
    })
    .await;
    assert!(rolled_back.is_err());
    disk.assert_exists(&ticket.key).await;

    let media = library.adopt_upload(&ticket.token, Adoption::default()).await?;
    disk.assert_exists(&media.original_path()).await;
    disk.assert_missing(&ticket.key).await;
    Ok(())
}

// 2: `--ids` given with no integer matches nothing; absent, it means every media.
#[laravel::test(app = common::create)]
async fn f2_ids_that_are_not_integers_match_nothing(app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let post = post().await?;
    let media = library_add(&post).await?;
    for ids in ["abc", "12a", " , "] {
        app.command(&format!("media:regenerate --force --ids={ids}"))
            .await
            .assert_successful()
            .assert_error_output_contains("Regenerated variants for 0 media.");
    }
    app.command(&format!("media:regenerate --force --ids=abc,{}", media.id))
        .await
        .assert_successful()
        .assert_error_output_contains("Regenerated variants for 1 media.");
    Ok(())
}

async fn library_add(post: &common::Post) -> laravel::Result<Media> {
    Ok(media_library()
        .await?
        .add(
            AddMedia::from_bytes(png(6, 6), "p.png")
                .to(owner(post))
                .to_bucket("gallery"),
        )
        .await?)
}

// 3a: a replace whose own transaction fails removes the bytes it wrote.
#[laravel::test(app = common::create)]
async fn f3_a_failed_replace_removes_the_file_it_wrote(_app: Application) -> laravel::Result<()> {
    if !common::on_sqlite() {
        return Ok(());
    }
    storage::fake("public")?;
    let library = media_library().await?;
    let media = library.add(AddMedia::from_bytes(b"hello".to_vec(), "a.txt")).await?;
    let before = files_under(&media.directory()).await;
    laravel::db::default_connection()?
        .query(laravel::db::sqlx::AssertSqlSafe(
            "create trigger refuse_media_update before update on media begin select raise(abort, 'refused'); end",
        ))
        .statement()
        .await?;
    let replaced = library
        .replace(
            &media,
            FileSource::Bytes {
                bytes: b"changed!".to_vec(),
                name: Some("a.txt".to_owned()),
            },
        )
        .await;
    assert!(replaced.is_err(), "{replaced:?}");
    assert_eq!(files_under(&media.directory()).await, before);
    Ok(())
}

async fn refuse_additions(_event: Event<MediaHasBeenAdded>) -> laravel::Result<()> {
    Err(laravel::Error::msg("a listener refused the media"))
}

fn with_uploads_and_a_failing_listener() -> Application {
    common::configure()
        .with_envs([("MEDIA_DIRECT_UPLOADS_ENABLED", "true")])
        .with_events(|events, _| {
            events.listen_at_dispatch(refuse_additions);
        })
        .create()
}

// 3b: an adoption whose own transaction fails leaves no file under the media's directory.
#[laravel::test(app = with_uploads_and_a_failing_listener)]
async fn f3_a_failed_adoption_leaves_no_file_behind(_app: Application) -> laravel::Result<()> {
    let disk = storage::fake("public")?;
    let post = post().await?;
    let library = media_library().await?;
    let ticket = library
        .issue_upload(
            IssueDirectUpload::new("p.png", 4096)
                .to(owner(&post))
                .to_bucket("gallery"),
        )
        .await?;
    disk.put(&ticket.key, png(6, 6)).await?;
    let adopted = library.adopt_upload(&ticket.token, Adoption::default()).await;
    assert!(adopted.is_err(), "{adopted:?}");
    assert_eq!(
        files_under(&format!("{}/", ticket.media_uuid)).await,
        Vec::<String>::new()
    );
    disk.assert_exists(&ticket.key).await;
    Ok(())
}

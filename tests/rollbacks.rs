//! Files written inside a host transaction that rolls back go with the rows (Laravel Rust 0.4's
//! transaction observers): the PHP twin's `deleteAfterRollBack`.

mod common;

use std::time::Duration;

use common::{owner, pdf, png, post};
use futures_util::StreamExt;
use laravel::storage;
use laravel::testing::prelude::*;
use media_library_for_rust_laravel::data::{AddMedia, Adoption, FileSource, IssueDirectUpload};
use media_library_for_rust_laravel::{Media, media_library};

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
    found.sort();
    found
}

/// Waits until no file is left under `directory`: the cleanup runs in the background.
async fn until_empty(directory: &str) -> Vec<String> {
    let waited = tokio::time::timeout(Duration::from_secs(5), async {
        while !files_under(directory).await.is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    if waited.is_err() {
        return files_under(directory).await;
    }
    Vec::new()
}

/// Time for a background cleanup that should keep the files to have run.
async fn settle() {
    tokio::time::sleep(Duration::from_millis(200)).await;
}

#[laravel::test(app = common::create)]
async fn an_add_the_host_rolls_back_leaves_no_file(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let post = post().await?;
    let library = media_library().await?;
    let mut directory = String::new();
    let rolled_back: laravel::Result<()> = laravel::db::transaction(async |_| {
        let media = library
            .add(
                AddMedia::from_bytes(png(20, 20), "p.png")
                    .to(owner(&post))
                    .to_bucket("gallery"),
            )
            .await?;
        directory = media.directory();
        assert!(media.variant_path("thumb").is_some(), "a variant rendered inline");
        assert_eq!(files_under(&directory).await.len(), 3, "the original and both variants");
        Err(laravel::Error::msg("the host rolls back"))
    })
    .await;
    assert!(rolled_back.is_err());
    assert_eq!(until_empty(&directory).await, Vec::<String>::new());
    assert_eq!(Media::query().count().await?, 0);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn an_add_the_host_commits_keeps_its_files(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let post = post().await?;
    let library = media_library().await?;
    let media = laravel::db::transaction(async |_| {
        Ok(library
            .add(
                AddMedia::from_bytes(png(20, 20), "p.png")
                    .to(owner(&post))
                    .to_bucket("gallery"),
            )
            .await?)
    })
    .await?;
    settle().await;
    assert_eq!(files_under(&media.directory()).await.len(), 3);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_rolled_back_savepoint_takes_its_files_while_the_host_commits(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let library = media_library().await?;
    let mut doomed = String::new();
    let kept = laravel::db::transaction(async |_| {
        let kept = library.add(AddMedia::from_bytes(b"kept".to_vec(), "a.txt")).await?;
        let inner: laravel::Result<()> = laravel::db::transaction(async |_| {
            doomed = library
                .add(AddMedia::from_bytes(b"doomed".to_vec(), "b.txt"))
                .await?
                .directory();
            Err(laravel::Error::msg("the savepoint rolls back"))
        })
        .await;
        assert!(inner.is_err());
        Ok(kept)
    })
    .await?;
    assert_eq!(until_empty(&doomed).await, Vec::<String>::new());
    assert_eq!(files_under(&kept.directory()).await, vec![kept.original_path()]);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn a_replace_the_host_rolls_back_keeps_only_the_old_bytes(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let library = media_library().await?;
    let media = library.add(AddMedia::from_bytes(b"hello".to_vec(), "a.txt")).await?;
    let rolled_back: laravel::Result<()> = laravel::db::transaction(async |_| {
        let replaced = library
            .replace(
                &media,
                FileSource::Bytes {
                    bytes: b"changed!".to_vec(),
                    name: Some("b.txt".to_owned()),
                },
            )
            .await?;
        assert_ne!(replaced.original_path(), media.original_path());
        Err(laravel::Error::msg("the host rolls back"))
    })
    .await;
    assert!(rolled_back.is_err());
    let waited = tokio::time::timeout(Duration::from_secs(5), async {
        while files_under(&media.directory()).await.len() > 1 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(waited.is_ok(), "{:?}", files_under(&media.directory()).await);
    assert_eq!(files_under(&media.directory()).await, vec![media.original_path()]);
    let restored = Media::query().find(media.id).await?.expect("the restored row");
    assert_eq!(
        storage::disk("public")?.get(&restored.original_path()).await?,
        b"hello".to_vec()
    );
    Ok(())
}

#[laravel::test(app = with_uploads)]
async fn an_adoption_the_host_rolls_back_leaves_only_the_staged_object(_app: Application) -> laravel::Result<()> {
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
    let directory = format!("{}/", ticket.media_uuid);

    let rolled_back: laravel::Result<()> = laravel::db::transaction(async |_| {
        library.adopt_upload(&ticket.token, Adoption::default()).await?;
        assert_eq!(files_under(&directory).await.len(), 1, "the adopted copy");
        Err(laravel::Error::msg("the host rolls back"))
    })
    .await;
    assert!(rolled_back.is_err());
    assert_eq!(until_empty(&directory).await, Vec::<String>::new());
    disk.assert_exists(&ticket.key).await;

    let media = library.adopt_upload(&ticket.token, Adoption::default()).await?;
    disk.assert_exists(&media.original_path()).await;
    Ok(())
}

// The adoption retried at once, before the cleanup ran: its ticket is no longer pending, so the
// cleanup keeps the file the retry wrote at the same path.
#[laravel::test(app = with_uploads)]
async fn an_adoption_retried_at_once_keeps_its_file(_app: Application) -> laravel::Result<()> {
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
    let media = library.adopt_upload(&ticket.token, Adoption::default()).await?;
    settle().await;
    disk.assert_exists(&media.original_path()).await;
    Ok(())
}

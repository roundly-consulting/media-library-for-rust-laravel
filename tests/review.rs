//! Fixes from the wave 2a dual review, each pinned by the test that failed before it.

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use common::{owner, pdf, png, post};
use laravel::db::Builder;
use laravel::event::Event;
use laravel::storage;
use laravel::testing::prelude::*;
use laravel::time::Moment;
use media_library_for_rust_laravel::data::{AddMedia, Adoption, FileSource, IssueDirectUpload};
use media_library_for_rust_laravel::remote::fetch::FetchOptions;
use media_library_for_rust_laravel::{
    BucketRejection, DeduplicationScope, HasMedia, Media, MediaError, MediaHasBeenAdded, MediaHasBeenDeleted,
    MediaLibraryApi, MediaLibraryFake, MediaUpload, ModelRef, RemoteFetchReason, TemporaryUrlOptions, UrlGenerator,
    media_library,
};
use package_toolkit_for_rust_laravel::async_trait;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// Answers 200 with `body`, the bytes `pause` apart (all at once without a pause).
async fn serve(body: &'static [u8], pause: Duration) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
    let port = listener.local_addr().expect("has an address").port();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buffer = vec![0_u8; 4096];
                let _ = socket.read(&mut buffer).await;
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = socket.write_all(head.as_bytes()).await;
                for byte in body {
                    if !pause.is_zero() {
                        tokio::time::sleep(pause).await;
                    }
                    let _ = socket.write_all(&[*byte]).await;
                    let _ = socket.flush().await;
                }
                let _ = socket.shutdown().await;
            });
        }
    });
    port
}

fn allowing_loopback() -> Application {
    common::configure()
        .with_envs([("MEDIA_REMOTE_ALLOWED_PRIVATE_HOSTS", "127.0.0.1")])
        .create()
}

// A10/B17: the one time budget covers the body, not only the headers.
#[laravel::test(app = allowing_loopback)]
async fn the_time_budget_covers_the_body(_app: Application) -> laravel::Result<()> {
    let port = serve(b"xxxxxxxxxx", Duration::from_millis(500)).await;
    let started = Instant::now();
    let fetched = media_library()
        .await?
        .fetch_url(
            &format!("http://127.0.0.1:{port}/drip"),
            FetchOptions::new().timeout(Duration::from_secs(1)),
        )
        .await;
    assert!(
        started.elapsed() < Duration::from_millis(2500),
        "{:?}",
        started.elapsed()
    );
    match fetched {
        Err(MediaError::Remote(failed)) => assert_eq!(failed.reason(), RemoteFetchReason::Timeout),
        other => panic!("expected a timeout, got {other:?}"),
    }
    Ok(())
}

// A17: a budget too large for the clock doesn't panic.
#[laravel::test(app = allowing_loopback)]
async fn an_endless_budget_does_not_panic(_app: Application) -> laravel::Result<()> {
    let port = serve(b"ok", Duration::ZERO).await;
    let fetched = media_library()
        .await?
        .fetch_url(
            &format!("http://127.0.0.1:{port}/"),
            FetchOptions::new().timeout(Duration::MAX),
        )
        .await?;
    assert_eq!(fetched.body, b"ok");
    Ok(())
}

fn unguarded() -> Application {
    common::configure()
        .with_envs([("MEDIA_REMOTE_BLOCK_PRIVATE_NETWORKS", "false")])
        .create()
}

// B22: vetting refuses private targets whatever the fetch switch says.
#[laravel::test(app = unguarded)]
async fn vetting_ignores_the_fetch_switch(_app: Application) -> laravel::Result<()> {
    let library = media_library().await?;
    for url in ["http://127.0.0.1/", "http://localhost/", "http://169.254.169.254/"] {
        match library.vet_url(url).await {
            Err(MediaError::Remote(failed)) => assert_eq!(failed.reason(), RemoteFetchReason::Blocked, "{url}"),
            other => panic!("{url}: expected a refusal, got {other:?}"),
        }
    }
    Ok(())
}

// B21: base64 as PHP's strict decode takes it: wrapped lines, no padding.
#[laravel::test(app = common::create)]
async fn base64_takes_wrapped_and_unpadded_input(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let library = media_library().await?;
    for encoded in [
        "aGVsbG8g\nd29ybGQ=",
        "aGVsbG8gd29ybGQ",
        "data:text/plain;base64,aGVsbG8g\r\n\td29ybGQ=",
    ] {
        let media = library.add(AddMedia::from_base64(encoded)).await?;
        assert_eq!(media.size, 11, "{encoded}");
    }
    Ok(())
}

// A14: with direct uploads off, no ticket is adopted or aborted.
#[laravel::test(app = common::create)]
async fn the_upload_switch_stops_every_ticket(_app: Application) -> laravel::Result<()> {
    let library = media_library().await?;
    let token = format!("{}.secret", laravel::str::ulid().to_string().to_ascii_lowercase());
    let adopted = library.adopt_upload(&token, Adoption::default()).await;
    assert!(matches!(adopted, Err(MediaError::DirectUploadsDisabled)), "{adopted:?}");
    let aborted = library.abort_upload(&token).await;
    assert!(matches!(aborted, Err(MediaError::DirectUploadsDisabled)), "{aborted:?}");
    Ok(())
}

fn uploads() -> Application {
    common::configure()
        .with_envs([("MEDIA_DIRECT_UPLOADS_ENABLED", "true")])
        .create()
}

// A15: a declared type the bucket refuses gets no ticket.
#[laravel::test(app = uploads)]
async fn a_ticket_checks_the_declared_type(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let post = post().await?;
    let refused = media_library()
        .await?
        .issue_upload(
            IssueDirectUpload::new("a.html", 10)
                .mime_type("text/html")
                .to(owner(&post))
                .to_bucket("avatar"),
        )
        .await;
    assert!(
        matches!(
            refused,
            Err(MediaError::FileUnacceptableForBucket {
                rejection: BucketRejection::MimeType { .. }
            })
        ),
        "{refused:?}"
    );
    assert_eq!(MediaUpload::query().count().await?, 0);
    Ok(())
}

// A13: a draft borrows its owner's bucket: its rules, disk and visibility.
#[laravel::test(app = uploads)]
async fn a_draft_borrows_its_owners_bucket(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    storage::fake("local")?;
    let post = post().await?;
    let secret = post
        .add_media(
            AddMedia::from_bytes(pdf(), "contract.pdf")
                .as_draft()
                .to_bucket("secret"),
        )
        .await?;
    assert!(secret.is_private());
    assert!(secret.is_draft() && secret.model_type.is_none() && secret.model_id.is_none());

    let refused = post
        .add_media(AddMedia::from_bytes(png(40, 40), "p.png").as_draft().to_bucket("docs"))
        .await;
    assert!(
        matches!(
            refused,
            Err(MediaError::FileUnacceptableForBucket {
                rejection: BucketRejection::MimeType { .. }
            })
        ),
        "{refused:?}"
    );
    let ticket = media_library()
        .await?
        .issue_upload(
            IssueDirectUpload::new("big.pdf", 1000)
                .to(owner(&post))
                .to_bucket("docs")
                .as_draft(),
        )
        .await;
    assert!(
        matches!(ticket, Err(MediaError::FileUnacceptableForBucket { .. })),
        "{ticket:?}"
    );
    Ok(())
}

static ADDED_FAILED: AtomicBool = AtomicBool::new(false);

fn uploads_with_a_hiccup() -> Application {
    common::configure()
        .with_envs([("MEDIA_DIRECT_UPLOADS_ENABLED", "true")])
        .with_events(|events, _| {
            events.listen_at_dispatch(async |_: Event<MediaHasBeenAdded>| -> laravel::Result<()> {
                if ADDED_FAILED.swap(true, Ordering::SeqCst) {
                    Ok(())
                } else {
                    Err(laravel::Error::msg("listener hiccup"))
                }
            });
        })
        .create()
}

// A11/B18: a failed adoption leaves no row, and the ticket can be adopted again.
#[laravel::test(app = uploads_with_a_hiccup)]
async fn a_failed_adoption_can_be_retried(_app: Application) -> laravel::Result<()> {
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

    let first = library.adopt_upload(&ticket.token, Adoption::default()).await;
    assert!(first.is_err(), "{first:?}");
    assert_eq!(Media::query().count().await?, 0);

    let media = library.adopt_upload(&ticket.token, Adoption::default()).await?;
    assert_eq!(media.uuid.to_string(), ticket.media_uuid);
    assert_eq!(Media::query().count().await?, 1);
    Ok(())
}

static DELETED_FAILS: AtomicBool = AtomicBool::new(true);

fn failing_deletes() -> Application {
    common::configure()
        .with_events(|events, _| {
            events.listen_at_dispatch(async |_: Event<MediaHasBeenDeleted>| -> laravel::Result<()> {
                if DELETED_FAILS.load(Ordering::SeqCst) {
                    Err(laravel::Error::msg("the sweep fails"))
                } else {
                    Ok(())
                }
            });
        })
        .create()
}

// A12: the single-file sweep deletes inside its locked transaction: a failed sweep deletes nothing.
#[laravel::test(app = failing_deletes)]
async fn the_single_file_sweep_runs_under_the_lock(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let post = post().await?;
    DELETED_FAILS.store(false, Ordering::SeqCst);
    let first = post
        .add_media(AddMedia::from_bytes(png(4, 4), "a.png").to_bucket("avatar"))
        .await?;
    DELETED_FAILS.store(true, Ordering::SeqCst);
    let second = post
        .add_media(AddMedia::from_bytes(png(5, 5), "b.png").to_bucket("avatar"))
        .await;
    assert!(second.is_err(), "{second:?}");
    assert!(
        Media::query().find(first.id).await?.is_some(),
        "the sweep committed half its work"
    );
    Ok(())
}

// A18/B19: trashed media are out of every read; the single-file sweep and draft binding leave them.
#[laravel::test(app = common::create)]
async fn trashed_media_stay_trashed(app: Application) -> laravel::Result<()> {
    let disk = storage::fake("public")?;
    let post = post().await?;
    let library = media_library().await?;

    let first = post
        .add_media(AddMedia::from_bytes(png(4, 4), "a.png").to_bucket("avatar"))
        .await?;
    let trashed = library.trash(&first).await?;
    assert!(trashed.is_trashed());
    assert!(post.media().get("avatar").await?.is_empty());
    post.add_media(AddMedia::from_bytes(png(5, 5), "b.png").to_bucket("avatar"))
        .await?;
    assert!(
        Media::query().find(first.id).await?.is_some(),
        "the sweep deleted a trashed row"
    );
    disk.assert_exists(&first.original_path()).await;

    let restored = library.restore(&trashed).await?;
    assert!(!restored.is_trashed());
    assert_eq!(Media::only_trashed().count().await?, 0);
    assert_eq!(Media::not_trashed().count().await?, 2);

    let draft = library.add(AddMedia::from_bytes(pdf(), "d.pdf").as_draft()).await?;
    library.trash(&draft).await?;
    let token = draft.draft_token.clone().unwrap_or_default();
    let bound = library.bind_draft(&token, owner(&post), "docs").await;
    assert!(matches!(bound, Err(MediaError::DraftMediaNotFound { .. })), "{bound:?}");

    let global = library.add(AddMedia::from_bytes(pdf(), "g.pdf")).await?;
    library.trash(&global).await?;
    app.command("media:clear").await.assert_successful();
    assert!(
        Media::query().find(global.id).await?.is_some(),
        "media:clear deleted a trashed row"
    );
    Ok(())
}

// A16/B20: a rolled-back replace finds the old bytes where the restored row points.
#[laravel::test(app = common::create)]
async fn a_rolled_back_replace_keeps_the_old_bytes(_app: Application) -> laravel::Result<()> {
    let disk = storage::fake("public")?;
    let library = media_library().await?;
    let media = library.add(AddMedia::from_bytes(b"hello".to_vec(), "a.txt")).await?;
    let rolled_back: laravel::Result<()> = laravel::db::transaction(async |_| {
        library
            .replace(
                &media,
                FileSource::Bytes {
                    bytes: b"changed!".to_vec(),
                    name: Some("a.txt".to_owned()),
                },
            )
            .await?;
        Err(laravel::Error::msg("the host rolls back"))
    })
    .await;
    assert!(rolled_back.is_err());
    let fresh = Media::query().find(media.id).await?.expect("the row is back");
    assert_eq!(&disk.get(&fresh.original_path()).await?[..], b"hello");
    assert_eq!(
        library.verify(&fresh).await?,
        media_library_for_rust_laravel::data::Integrity::Intact
    );

    let replaced = library
        .replace(
            &fresh,
            FileSource::Bytes {
                bytes: b"changed!".to_vec(),
                name: Some("a.txt".to_owned()),
            },
        )
        .await?;
    assert_eq!(&disk.get(&replaced.original_path()).await?[..], b"changed!");
    disk.assert_missing(&fresh.original_path()).await;
    Ok(())
}

// B24: the fake refuses what the manager refuses.
#[laravel::test(app = common::create)]
async fn the_fake_refuses_like_the_manager(app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let fake = Arc::new(MediaLibraryFake::default());
    app.swap_as(fake.clone() as Arc<dyn MediaLibraryApi>);
    let library = media_library().await?;
    let post = post().await?;

    let unsaved = library
        .add(AddMedia::from_bytes(pdf(), "a.pdf").to(ModelRef::new("posts", 0)))
        .await;
    assert!(
        matches!(unsaved, Err(MediaError::MediaOwnerNotSaved { .. })),
        "{unsaved:?}"
    );
    let refused = library
        .add(
            AddMedia::from_bytes(png(4, 4), "p.png")
                .to(owner(&post))
                .to_bucket("docs"),
        )
        .await;
    assert!(
        matches!(refused, Err(MediaError::FileUnacceptableForBucket { .. })),
        "{refused:?}"
    );
    let unknown = library.bind_draft("no-such-token", owner(&post), "docs").await;
    assert!(
        matches!(unknown, Err(MediaError::DraftMediaNotFound { .. })),
        "{unknown:?}"
    );

    let draft = library.add(AddMedia::from_bytes(pdf(), "d.pdf").as_draft()).await?;
    let bound = library
        .bind_draft(draft.draft_token.as_deref().unwrap_or_default(), owner(&post), "docs")
        .await?;
    assert_eq!(bound.model_id.as_deref(), Some(post.id.to_string().as_str()));
    fake.assert_nothing_deleted();
    Ok(())
}

// B24: srcset and the responsive image tag, from the generated `responsive-{width}` ladder.
#[laravel::test(app = common::create)]
async fn the_responsive_ladder_renders_a_srcset(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let post = post().await?;
    let library = media_library().await?;
    let media = post
        .add_media(AddMedia::from_bytes(png(20, 10), "p.png").to_bucket("responsive"))
        .await?;
    let srcset = library.srcset(&media).await?;
    let eight = library.url(&media, "responsive-8").await?;
    let sixteen = library.url(&media, "responsive-16").await?;
    assert_eq!(srcset, format!("{eight} 8w, {sixteen} 16w"));

    let attributes = BTreeMap::from([("alt".to_owned(), "A \"photo\"".to_owned())]);
    let tag = library.responsive_image(&media, "", &attributes).await?;
    assert!(
        tag.starts_with(&format!("<img src=\"{eight}\" srcset=\"{srcset}\"")),
        "{tag}"
    );
    assert!(tag.contains("alt=\"A &quot;photo&quot;\""), "{tag}");

    let text = library.add(AddMedia::from_bytes(pdf(), "a.pdf")).await?;
    assert_eq!(library.srcset(&text).await?, "");
    let refused = library.responsive_image(&text, "", &BTreeMap::new()).await;
    assert!(
        matches!(refused, Err(MediaError::MediaIsNotAnImage { .. })),
        "{refused:?}"
    );
    Ok(())
}

struct Signed;

#[async_trait]
impl UrlGenerator for Signed {
    async fn url(&self, media: &Media, variant: &str) -> Result<String, MediaError> {
        Ok(format!("https://cdn.test/{}/{variant}", media.uuid))
    }

    async fn temporary_url(
        &self,
        media: &Media,
        _variant: &str,
        _expiry: Moment,
        _options: &TemporaryUrlOptions,
    ) -> Result<String, MediaError> {
        Ok(format!("https://cdn.test/signed/{}", media.uuid))
    }
}

struct NeverShare;

impl DeduplicationScope for NeverShare {
    fn constrain(&self, _candidates: Builder<Media>, _media: &Media) -> Option<Builder<Media>> {
        None
    }
}

// B24: the URL generator and the dedup scope are seams the host can bind.
#[laravel::test(app = common::create)]
async fn the_url_and_dedup_seams_can_be_swapped(app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let library = media_library().await?;
    let first = library.add(AddMedia::from_bytes(pdf(), "1.pdf")).await?;
    let twin = library.add(AddMedia::from_bytes(pdf(), "2.pdf")).await?;
    assert_eq!(first.original_path(), twin.original_path());

    app.swap_as(Arc::new(Signed) as Arc<dyn UrlGenerator>);
    app.swap_as(Arc::new(NeverShare) as Arc<dyn DeduplicationScope>);
    assert_eq!(
        library.url(&first, "").await?,
        format!("https://cdn.test/{}/", first.uuid)
    );
    let temporary = library
        .temporary_url(&first, "", None, TemporaryUrlOptions::default())
        .await?;
    assert_eq!(temporary, format!("https://cdn.test/signed/{}", first.uuid));
    let own = library.add(AddMedia::from_bytes(pdf(), "3.pdf")).await?;
    assert_ne!(own.original_path(), first.original_path());
    Ok(())
}

// Docs triage: deleting through a handle refuses another owner's media.
#[laravel::test(app = common::create)]
async fn a_handle_deletes_only_its_own_media(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let (mine, theirs) = (post().await?, post().await?);
    let media = theirs
        .add_media(AddMedia::from_bytes(pdf(), "a.pdf").to_bucket("docs"))
        .await?;
    let refused = mine.media().delete(&media).await;
    assert!(
        matches!(refused, Err(MediaError::MediaDoesNotBelongToModel { .. })),
        "{refused:?}"
    );
    theirs.media().delete(&media).await?;
    assert_eq!(Media::query().count().await?, 0);
    Ok(())
}

// Docs triage: an owner the provider doesn't know is refused, not given an empty rule set.
#[laravel::test(app = common::create)]
async fn an_unregistered_owner_is_refused(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let library = media_library().await?;
    for add in [
        AddMedia::from_bytes(pdf(), "a.pdf").to(ModelRef::new("ghosts", 1)),
        AddMedia::from_bytes(pdf(), "a.pdf")
            .to(ModelRef::new("ghosts", 1))
            .as_draft(),
    ] {
        let refused = library.add(add).await;
        assert!(matches!(refused, Err(MediaError::UnknownModel { .. })), "{refused:?}");
    }
    Ok(())
}

fn small_pixel_cap() -> Application {
    common::configure()
        .with_envs([("MEDIA_MAX_IMAGE_PIXELS", "1000")])
        .create()
}

// Docs triage: dimensions come from the header, so the pixel cap doesn't hide them from the rules.
#[laravel::test(app = small_pixel_cap)]
async fn dimensions_are_read_past_the_pixel_cap(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let post = post().await?;
    let media = post
        .add_media(AddMedia::from_bytes(png(200, 150), "big.png").to_bucket("big"))
        .await?;
    assert_eq!((media.width, media.height), (Some(200), Some(150)));
    Ok(())
}

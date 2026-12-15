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

fn fake(app: &Application) -> Arc<MediaLibraryFake> {
    let fake = Arc::new(MediaLibraryFake::default());
    app.swap_as(fake.clone() as Arc<dyn MediaLibraryApi>);
    fake
}

// 4: the fake consumes a bound draft and gives drafts their expiry.
#[laravel::test(app = common::create)]
async fn f4_the_fake_binds_a_draft_once_and_drafts_expire(app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let _fake = fake(&app);
    let post = post().await?;
    let library = media_library().await?;
    let draft = library.add(AddMedia::from_bytes(pdf(), "d.pdf").as_draft()).await?;
    let expires = draft.draft_expires_at.expect("a draft expires");
    let ttl = expires.as_second() - laravel::now().timestamp().as_second();
    assert!((1430 * 60..=1450 * 60).contains(&ttl), "{ttl}");

    let token = draft.draft_token.clone().unwrap_or_default();
    library.bind_draft(&token, owner(&post), "docs").await?;
    let again = library.bind_draft(&token, owner(&post), "docs").await;
    assert!(matches!(again, Err(MediaError::DraftMediaNotFound { .. })), "{again:?}");
    Ok(())
}

// 5: the fake's attach answers a new media, as the real one inserts a new row.
#[laravel::test(app = common::create)]
async fn f5_the_fake_attach_answers_a_new_media(app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let library = media_library().await?;
    let global = library.add(AddMedia::from_bytes(pdf(), "g.pdf")).await?;
    let _fake = fake(&app);
    let post = post().await?;
    let attached = media_library()
        .await?
        .attach(&global, Some(owner(&post)), "docs")
        .await?;
    assert_eq!(attached.id, 0);
    assert_ne!(attached.uuid, global.uuid);
    assert!(attached.generated_variants.is_none());
    assert!(attached.order_column.is_none());
    Ok(())
}

// 6: the fake's ticket operations honour the switch, the token's shape and the prefixes.
#[laravel::test(app = common::create)]
async fn f6_the_fake_refuses_ticket_calls_with_uploads_off(app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let _fake = fake(&app);
    let library = media_library().await?;
    let token = format!("{}.secret", laravel::str::ulid().to_string().to_ascii_lowercase());
    let adopted = library.adopt_upload(&token, Adoption::default()).await;
    assert!(matches!(adopted, Err(MediaError::DirectUploadsDisabled)), "{adopted:?}");
    let aborted = library.abort_upload(&token).await;
    assert!(matches!(aborted, Err(MediaError::DirectUploadsDisabled)), "{aborted:?}");
    Ok(())
}

#[laravel::test(app = with_uploads)]
async fn f6_the_fake_checks_tokens_and_adoptable_paths(app: Application) -> laravel::Result<()> {
    let disk = storage::fake("public")?;
    let _fake = fake(&app);
    let library = media_library().await?;
    for token in ["token", "nope.nope", "01j0000000000000000000000x."] {
        let adopted = library.adopt_upload(token, Adoption::default()).await;
        assert!(
            matches!(adopted, Err(MediaError::DirectUploadNotFound)),
            "{token}: {adopted:?}"
        );
    }
    disk.put("elsewhere/a.pdf", pdf()).await?;
    disk.put("incoming/../a.pdf", pdf()).await.ok();
    for path in ["elsewhere/a.pdf", "incoming/../a.pdf"] {
        let refused = library.adopt_from_disk(AddMedia::from_disk("public", path)).await;
        assert!(
            matches!(refused, Err(MediaError::NotAdoptable { .. })),
            "{path}: {refused:?}"
        );
    }
    disk.put("incoming/a.pdf", pdf()).await?;
    library
        .adopt_from_disk(AddMedia::from_disk("public", "incoming/a.pdf"))
        .await?;
    Ok(())
}

fn with_a_small_quota() -> Application {
    common::configure()
        .with_envs([
            ("MEDIA_DIRECT_UPLOADS_ENABLED", "true"),
            ("MEDIA_DIRECT_UPLOADS_MAX_PENDING_PER_OWNER", "1"),
        ])
        .create()
}

// 7: the fake's tickets: an unknown draft owner, the pending quota, an unknown disk.
#[laravel::test(app = with_a_small_quota)]
async fn f7_the_fake_issues_tickets_under_the_real_checks(app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let fake = fake(&app);
    let post = post().await?;
    let library = media_library().await?;
    let unknown = library
        .issue_upload(
            IssueDirectUpload::new("a.pdf", 10)
                .to(media_library_for_rust_laravel::ModelRef::new("nobody", 1))
                .as_draft(),
        )
        .await;
    assert!(matches!(unknown, Err(MediaError::UnknownModel { .. })), "{unknown:?}");

    let first = library
        .issue_upload(IssueDirectUpload::new("a.pdf", 10).to(owner(&post)).to_bucket("docs"))
        .await?;
    let second = library
        .issue_upload(IssueDirectUpload::new("b.pdf", 10).to(owner(&post)).to_bucket("docs"))
        .await;
    assert!(
        matches!(second, Err(MediaError::TooManyPendingDirectUploads { limit: 1 })),
        "{second:?}"
    );
    library.abort_upload(&first.token).await?;
    library
        .issue_upload(IssueDirectUpload::new("b.pdf", 10).to(owner(&post)).to_bucket("docs"))
        .await?;

    // A ticket naming no owner counts against its actor, as do the actor's owned tickets.
    let actor = owner(&common::post().await?);
    let other = common::post().await?;
    library
        .issue_upload(
            IssueDirectUpload::new("c.pdf", 10)
                .to(owner(&other))
                .to_bucket("docs")
                .by(actor.clone()),
        )
        .await?;
    let again = library
        .issue_upload(IssueDirectUpload::new("d.pdf", 10).to_bucket("docs").by(actor))
        .await;
    assert!(
        matches!(again, Err(MediaError::TooManyPendingDirectUploads { limit: 1 })),
        "{again:?}"
    );
    drop(fake);
    Ok(())
}

fn with_a_missing_disk() -> Application {
    common::configure()
        .with_envs([("MEDIA_DIRECT_UPLOADS_ENABLED", "true"), ("MEDIA_DISK", "nowhere")])
        .create()
}

#[laravel::test(app = with_a_missing_disk)]
async fn f7_the_fake_refuses_a_ticket_for_a_missing_disk(app: Application) -> laravel::Result<()> {
    let _fake = fake(&app);
    let refused = media_library()
        .await?
        .issue_upload(IssueDirectUpload::new("a.pdf", 10))
        .await;
    assert!(
        matches!(refused, Err(MediaError::DiskDoesNotExist { .. })),
        "{refused:?}"
    );
    Ok(())
}

// 8: a duration jiff can't add to now stops the app at boot.
#[test]
#[should_panic(expected = "MEDIA_DRAFTS_TTL")]
fn f8_a_draft_ttl_past_the_calendar_stops_the_app() {
    let _ = common::configure()
        .with_envs([("MEDIA_DRAFTS_TTL", "99999999999")])
        .create();
}

#[test]
#[should_panic(expected = "MEDIA_DIRECT_UPLOADS_PRUNE_GRACE")]
fn f8_a_prune_grace_past_the_calendar_stops_the_app() {
    let _ = common::configure()
        .with_envs([("MEDIA_DIRECT_UPLOADS_PRUNE_GRACE", "99999999999")])
        .create();
}

async fn record_variant(event: Event<VariantHasBeenGenerated>) -> laravel::Result<()> {
    assert!(
        event.media.has_generated_variant(&event.variant),
        "{} isn't on the event's media",
        event.variant
    );
    Ok(())
}

fn with_a_variant_listener() -> Application {
    common::configure()
        .with_events(|events, _| {
            events.listen_at_dispatch(record_variant);
        })
        .create()
}

// 9: the event's media already holds the variant it announces.
#[laravel::test(app = with_a_variant_listener)]
async fn f9_the_variant_event_carries_its_record(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let post = post().await?;
    let media = library_add(&post).await?;
    assert!(media.has_generated_variant("thumb"));
    Ok(())
}

fn with_queued_variants() -> Application {
    common::configure()
        .with_env("MEDIA_QUEUE_VARIANTS_BY_DEFAULT", "true")
        .create()
}

// 10: a draft's queued variants wait for its bind, which queues them on the owner; a job for
// the draft itself would find no owner and render nothing.
#[laravel::test(app = with_queued_variants)]
async fn f10_a_drafts_queued_variants_are_queued_when_it_is_bound(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let queue = laravel::queue::fake();
    let post = post().await?;
    let library = media_library().await?;
    let draft = library
        .add(
            AddMedia::from_bytes(png(6, 6), "p.png")
                .to(owner(&post))
                .to_bucket("gallery")
                .as_draft(),
        )
        .await?;
    queue.assert_not_pushed::<GenerateVariantsJob>();
    library
        .bind_draft(
            draft.draft_token.as_deref().unwrap_or_default(),
            owner(&post),
            "gallery",
        )
        .await?;
    queue.assert_pushed_where::<GenerateVariantsJob>(|job| job.media_id == draft.id);
    Ok(())
}

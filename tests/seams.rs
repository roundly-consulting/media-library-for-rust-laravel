//! The fake, events, queued variants and the console commands.

mod common;

use std::sync::Arc;

use common::{owner, pdf, png, post};
use laravel::testing::prelude::*;
use laravel::{event, queue, storage};
use media_library_for_rust_laravel::data::AddMedia;
use media_library_for_rust_laravel::jobs::GenerateVariantsJob;
use media_library_for_rust_laravel::{
    HasMedia, Media, MediaHasBeenAdded, MediaHasBeenDeleted, MediaLibraryApi, MediaLibraryFake, Recorded,
    VariantHasBeenGenerated, VariantsHaveBeenGenerated, media_library,
};

#[laravel::test(app = common::create)]
async fn the_fake_records_writes_and_touches_nothing(app: Application) -> laravel::Result<()> {
    let disk = storage::fake("public")?;
    let fake = Arc::new(MediaLibraryFake::default());
    app.swap_as(fake.clone() as Arc<dyn MediaLibraryApi>);
    let post = post().await?;
    fake.assert_nothing_added();
    fake.assert_nothing_deleted();

    let media = post
        .add_media(AddMedia::from_bytes(pdf(), "a.pdf").to_bucket("docs"))
        .await?;
    assert_eq!(media.id, 0);
    assert_eq!(media.bucket_name, "docs");
    fake.assert_added(Some("docs"), Some(&owner(&post)));
    disk.assert_missing(&media.original_path()).await;
    assert_eq!(Media::query().count().await?, 0);

    media_library().await?.delete(&media).await?;
    fake.assert_deleted(Some(&media));
    post.media().clear("docs").await?;
    fake.assert_recorded(|call| matches!(call, Recorded::Cleared { bucket, .. } if bucket == "docs"));
    fake.assert_not_recorded(|call| matches!(call, Recorded::DraftsPruned));
    Ok(())
}

#[test]
#[should_panic(expected = "added")]
fn the_fake_fails_on_a_missing_add() {
    MediaLibraryFake::default().assert_added(Some("docs"), None);
}

#[laravel::test(app = common::create)]
async fn adding_and_deleting_dispatch_events(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let events = event::fake();
    let post = post().await?;

    let media = post
        .add_media(AddMedia::from_bytes(png(6, 6), "p.png").to_bucket("gallery"))
        .await?;
    media_library().await?.delete(&media).await?;

    events.assert_dispatched_where::<MediaHasBeenAdded>(|event| event.media.id == media.id);
    events.assert_dispatched_times::<VariantHasBeenGenerated>(2);
    events.assert_dispatched_where::<VariantsHaveBeenGenerated>(|event| {
        let mut names = event.variants.clone();
        names.sort();
        names == ["small", "thumb"] && event.size > 0
    });
    events.assert_dispatched_where::<MediaHasBeenDeleted>(|event| event.media.uuid == media.uuid);
    Ok(())
}

fn queued() -> Application {
    common::configure()
        .with_envs([("MEDIA_QUEUE_VARIANTS_BY_DEFAULT", "true"), ("MEDIA_QUEUE", "media")])
        .create()
}

#[laravel::test(app = queued)]
async fn queued_variants_go_through_the_job(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let queue = queue::fake();
    let post = post().await?;

    let media = post
        .add_media(AddMedia::from_bytes(png(6, 6), "p.png").to_bucket("gallery"))
        .await?;

    assert!(!media.has_generated_variant("thumb"));
    queue.assert_pushed_where::<GenerateVariantsJob>(|job| {
        let mut names = job.variant_names.clone();
        names.sort();
        job.media_id == media.id && names == ["small", "thumb"] && job.queue() == "media"
    });
    Ok(())
}

#[laravel::test(app = queued)]
async fn the_variants_job_renders_on_a_sync_queue(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let post = post().await?;

    let media = post
        .add_media(AddMedia::from_bytes(png(6, 6), "p.png").to_bucket("gallery"))
        .await?;

    assert!(media.has_generated_variant("thumb"), "{:?}", media.generated_variants);
    Ok(())
}

#[laravel::test(app = common::create)]
async fn the_commands_run(app: Application) -> laravel::Result<()> {
    let disk = storage::fake("public")?;
    let post = post().await?;
    let media = post
        .add_media(AddMedia::from_bytes(png(6, 6), "p.png").to_bucket("gallery"))
        .await?;
    let kind = owner(&post).kind;

    app.command("media:regenerate --force")
        .await
        .assert_successful()
        .assert_error_output_contains("Regenerated variants for 1 media.");
    app.command("media:verify").await.assert_successful();
    app.command(&format!("media:backfill-variant-sizes --ids={}", media.id))
        .await
        .assert_successful();
    app.command("media:prune-drafts").await.assert_successful();
    app.command("media:prune-uploads").await.assert_successful();

    let orphan = format!("{}stale.webp", media.variants_directory());
    disk.put(&orphan, b"x".to_vec()).await?;
    app.command("media:clean").await.assert_successful();
    disk.assert_missing(&orphan).await;

    disk.delete(&media.original_path()).await?;
    app.command("media:verify")
        .await
        .assert_exit_code(1)
        .assert_error_output_contains("Missing: media");

    app.command(&format!("media:clear {kind} gallery"))
        .await
        .assert_successful();
    assert_eq!(Media::query().count().await?, 0);
    Ok(())
}

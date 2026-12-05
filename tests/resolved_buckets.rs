//! Buckets a model resolves at runtime (one per database row, like the advertisements twin's
//! per-placement creative buckets), on top of the ones it registers up front.

#![allow(missing_docs, dead_code)]

mod common;

use laravel::model::create;
use laravel::storage;
use laravel::testing::prelude::*;
use media_library_for_rust_laravel::data::AddMedia;
use media_library_for_rust_laravel::{
    Fit, HasMedia, MediaBucket, MediaBuckets, MediaError, MediaLibraryServiceProvider, Variant,
};

/// A host model whose `slot:<name>` buckets exist only at runtime.
#[laravel::model::model(table = "posts")]
pub struct Board {
    pub id: i64,
    pub title: String,
}

impl HasMedia for Board {
    fn register_media_buckets(buckets: &mut MediaBuckets) {
        buckets.add(MediaBucket::new("slot:static").responsive_widths(None));
    }

    fn resolve_media_bucket(name: &str) -> impl Future<Output = Option<MediaBucket>> + Send {
        std::future::ready(resolve(name))
    }
}

fn resolve(name: &str) -> Option<MediaBucket> {
    let slot = name.strip_prefix("slot:")?;
    Some(
        MediaBucket::new(name)
            .single_file()
            .accepts_mime_types(["image/png"])
            .responsive_widths(None)
            .register_variants(move |variants| {
                if slot == "wide" {
                    variants.add(Variant::new("display").width(8).height(4).fit(Fit::Cover));
                }
            }),
    )
}

fn create() -> Application {
    testing_for_rust_laravel::app::configure(
        env!("CARGO_MANIFEST_DIR"),
        MediaLibraryServiceProvider::default()
            .model::<common::Post>()
            .model::<Board>(),
    )
    .with_envs(common::database())
    .with_env("QUEUE_CONNECTION", "sync")
    .with_migrations(common::host_migrations())
    .refresh_database()
    .create()
}

async fn board() -> laravel::Result<Board> {
    create!(Board { title: "b" }).await
}

#[laravel::test(app = create)]
async fn a_resolved_bucket_applies_its_rules(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let board = board().await?;

    let refused = board
        .add_media(AddMedia::from_bytes(common::pdf(), "cv.pdf").to_bucket("slot:wide"))
        .await;
    assert!(
        matches!(refused, Err(MediaError::FileUnacceptableForBucket { .. })),
        "{refused:?}"
    );

    let first = board
        .add_media(AddMedia::from_bytes(common::png(20, 10), "a.png").to_bucket("slot:wide"))
        .await?;
    assert!(first.has_generated_variant("display"));
    board
        .add_media(AddMedia::from_bytes(common::png(20, 10), "b.png").to_bucket("slot:wide"))
        .await?;
    let kept = board.get_media("slot:wide").await?;
    assert_eq!(kept.len(), 1, "a single-file resolved bucket keeps one file");
    assert_eq!(kept[0].file_name, "b.png");
    Ok(())
}

#[laravel::test(app = create)]
async fn a_registered_bucket_wins_and_unknown_names_stay_open(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let board = board().await?;

    board
        .add_media(AddMedia::from_bytes(common::pdf(), "cv.pdf").to_bucket("slot:static"))
        .await?;
    board
        .add_media(AddMedia::from_bytes(common::pdf(), "cv.pdf").to_bucket("other"))
        .await?;
    assert_eq!(board.get_media("slot:static").await?.len(), 1);
    Ok(())
}

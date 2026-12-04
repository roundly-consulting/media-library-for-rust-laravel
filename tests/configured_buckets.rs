//! Buckets built from the application's settings, and the config ladder outside an application.

#![allow(missing_docs, dead_code)]

mod common;

use laravel::config::{Config, Section};
use laravel::model::model;
use laravel::testing::prelude::*;
use media_library_for_rust_laravel::data::Visibility;
use media_library_for_rust_laravel::{HasMedia, MediaBucket, MediaBuckets, MediaLibraryServiceProvider, ModelRegistry};

/// A host model whose bucket comes from its own settings section.
#[model(table = "users")]
pub struct Album {
    pub id: i64,
}

/// The host's settings for [`Album`].
#[derive(Clone, Debug, Section)]
pub struct AlbumSettings {
    #[env("ALBUM_BUCKET", default = "shots")]
    pub bucket: String,
    #[env("ALBUM_PRIVATE", default = false)]
    pub private: bool,
}

impl HasMedia for Album {
    fn register_media_buckets_with(buckets: &mut MediaBuckets, config: &Config) {
        let settings = config.section::<AlbumSettings>();
        let bucket = MediaBucket::new(settings.bucket.clone()).responsive_widths(None);
        buckets.add(if settings.private { bucket.private() } else { bucket });
    }
}

/// A host model with the config ladder, registered outside any application.
#[model(table = "users")]
pub struct Ladder {
    pub id: i64,
}

impl HasMedia for Ladder {
    fn register_media_buckets(buckets: &mut MediaBuckets) {
        buckets.add(MediaBucket::new("photos").responsive_widths(None));
    }
}

#[test]
fn the_config_ladder_needs_no_application() {
    let bucket = MediaBucket::new("photos").responsive_widths(None);
    assert_eq!(bucket.responsive_widths_list(), Some(vec![320, 640, 960, 1280, 1920]));
    let _provider = MediaLibraryServiceProvider::default().model::<Ladder>();
}

fn create() -> Application {
    testing_for_rust_laravel::app::configure(
        env!("CARGO_MANIFEST_DIR"),
        MediaLibraryServiceProvider::default()
            .model::<common::Post>()
            .model::<Album>()
            .model::<Ladder>(),
    )
    .with_config(|config, env| {
        config.discover(env!("CARGO_CRATE_NAME"), env);
    })
    .with_envs(common::database())
    .with_env("ALBUM_BUCKET", "covers")
    .with_env("ALBUM_PRIVATE", "true")
    .with_env("MEDIA_RESPONSIVE_WIDTHS", "200,100")
    .create()
}

#[laravel::test(app = create)]
async fn a_bucket_reads_the_applications_settings(app: Application) -> laravel::Result<()> {
    let _ = &app;
    let registry = laravel::resolve::<ModelRegistry>().await?;
    let album = registry.get("album").expect("registered");
    let bucket = album.buckets.get("covers").expect("the configured bucket");
    assert_eq!(bucket.visibility(), Some(Visibility::Private));
    assert!(album.buckets.get("shots").is_none());
    assert_eq!(bucket.responsive_widths_list(), Some(vec![100, 200]));
    let ladder = registry.get("ladder").expect("registered");
    assert_eq!(
        ladder
            .buckets
            .get("photos")
            .and_then(MediaBucket::responsive_widths_list),
        Some(vec![100, 200])
    );
    Ok(())
}

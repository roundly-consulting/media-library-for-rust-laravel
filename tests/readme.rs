//! The README's usage example, run as written.

mod common;

use laravel::model::{create, model};
use laravel::storage;
use laravel::testing::prelude::*;
use media_library_for_rust_laravel::data::AddMedia;
use media_library_for_rust_laravel::{
    Fit, Format, HasMedia, MediaBucket, MediaBuckets, MediaError, MediaLibraryServiceProvider, Variant,
};

/// The README's host model.
#[model(table = "users")]
pub struct User {
    /// The key.
    pub id: i64,
    /// The name.
    pub name: String,
}

impl HasMedia for User {
    fn register_media_buckets(buckets: &mut MediaBuckets) {
        buckets.add(
            MediaBucket::new("avatar")
                .single_file() // a new upload replaces the old one
                .accepts_mime_types(["image/jpeg", "image/png", "image/webp"])
                .register_variants(|variants| {
                    variants.add(
                        Variant::new("thumb")
                            .fit(Fit::Crop)
                            .width(120)
                            .height(120)
                            .format(Format::Webp),
                    );
                }),
        );
    }
}

fn create() -> Application {
    testing_for_rust_laravel::app::configure(
        env!("CARGO_MANIFEST_DIR"),
        MediaLibraryServiceProvider::default().model::<User>(),
    )
    .with_envs(common::database())
    .with_migrations(common::host_migrations())
    .refresh_database()
    .create()
}

struct Upload(std::path::PathBuf);

impl Upload {
    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

#[laravel::test(app = create)]
async fn the_readme_example_works(_app: Application) -> laravel::Result<()> {
    let disk = storage::fake("public")?;
    let user = create!(User { name: "Ada" }).await?;
    let directory = std::env::temp_dir().join(format!("media-readme-{}", laravel::str::uuid()));
    std::fs::create_dir_all(&directory)?;
    let upload = Upload(directory.join("ada.png"));
    std::fs::write(upload.path(), common::png(300, 200))?;

    // The README's example:
    let avatar = user.media();

    let media = avatar
        .add(AddMedia::from_path(upload.path()).to_bucket("avatar"))
        .await?; // validated, stored, thumb rendered

    let original = avatar.url("avatar", "").await?; // the original's URL
    let thumb = avatar.url("avatar", "thumb").await?; // the 120×120 WebP variant
    let placeholder = media.placeholder_data_uri(); // a tiny blur-up image to show while it loads

    assert!(original.ends_with(&media.original_path()), "{original}");
    assert!(
        std::path::Path::new(&thumb)
            .extension()
            .is_some_and(|ext| ext == "webp"),
        "{thumb}"
    );
    assert!(placeholder.is_some_and(|uri| uri.starts_with("data:image/png;base64,")));
    let rendered = media.variant_path("thumb").unwrap_or_default();
    let (width, height) =
        image::load_from_memory(&disk.get(&rendered).await?).map_or((0, 0), |image| (image.width(), image.height()));
    assert_eq!((width, height), (120, 120));

    avatar.clear("avatar").await?; // delete the media and its files
    disk.assert_missing(&media.original_path()).await;
    disk.assert_missing(&rendered).await;

    let refused = avatar
        .add(AddMedia::from_bytes(common::pdf(), "cv.pdf").to_bucket("avatar"))
        .await;
    assert!(matches!(refused, Err(MediaError::FileUnacceptableForBucket { .. })));
    std::fs::remove_dir_all(&directory)?;
    Ok(())
}

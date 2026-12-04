//! The test application: the provider with a `Post` host model, an in-memory database, the
//! `sync` queue.

#![allow(dead_code)]

use std::io::Cursor;

use laravel::Application;
use laravel::foundation::ApplicationBuilder;
use laravel::model::{Faker, IntoCreate, create, factory, model};
use media_library_for_rust_laravel::{
    Fit, Format, HasMedia, MediaBucket, MediaBuckets, MediaLibraryServiceProvider, ModelRef, Variant, VariantRegistrar,
};

laravel::db::migrations!(pub fn host_migrations = "tests/migrations");

/// A host model that owns media.
#[model(table = "posts")]
pub struct Post {
    pub id: i64,
    pub title: String,
}

#[factory(Post)]
pub struct PostFactory;

impl PostFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<Post> {
        create!(Post { title: fake.word() })
    }
}

impl HasMedia for Post {
    fn register_media_buckets(buckets: &mut MediaBuckets) {
        buckets
            .add(
                MediaBucket::new("avatar")
                    .single_file()
                    .accepts_mime_types(["image/png", "image/jpeg"]),
            )
            .add(MediaBucket::new("gallery").register_variants(|variants| {
                variants.add(Variant::new("thumb").width(16).height(16).fit(Fit::Cover));
            }))
            .add(
                MediaBucket::new("docs")
                    .accepts_mime_types(["application/pdf", "text/plain"])
                    .max_file_size(64),
            )
            .add(
                MediaBucket::new("secret")
                    .private()
                    .use_fallback_url("https://example.com/none.png"),
            )
            .add(MediaBucket::new("big").min_dimensions(100, 100))
            .add(
                MediaBucket::new("responsive")
                    .responsive_widths(Some(vec![8, 16, 4000]))
                    .responsive_format(Format::Png),
            )
            .add(MediaBucket::new("avif").register_variants(|variants| {
                variants.add(Variant::new("modern").width(4).format(Format::Avif));
            }))
            .add(
                MediaBucket::new("offsite")
                    .use_disk("local")
                    .storing_variants_on_disk("public"),
            );
    }

    fn register_media_variants(variants: &mut VariantRegistrar) {
        variants.add(
            Variant::new("small")
                .width(8)
                .format(Format::Webp)
                .perform_on_buckets(["gallery"]),
        );
    }
}

/// In-memory SQLite, unless the CI leg sets `DB_CONNECTION` and `DATABASE_URL`.
pub fn database() -> [(&'static str, String); 2] {
    [
        (
            "DB_CONNECTION",
            std::env::var("DB_CONNECTION").unwrap_or_else(|_| "sqlite".to_owned()),
        ),
        (
            "DATABASE_URL",
            std::env::var("DATABASE_URL").unwrap_or_else(|_| "sqlite::memory:".to_owned()),
        ),
    ]
}

/// Whether the tests run on SQLite.
pub fn on_sqlite() -> bool {
    std::env::var("DB_CONNECTION").map_or(true, |connection| connection == "sqlite")
}

/// The application builder every test starts from.
pub fn configure() -> ApplicationBuilder {
    testing_for_rust_laravel::app::configure(
        env!("CARGO_MANIFEST_DIR"),
        MediaLibraryServiceProvider::default().model::<Post>(),
    )
    .with_envs(database())
    .with_env("QUEUE_CONNECTION", "sync")
    .with_migrations(host_migrations())
    .refresh_database()
}

/// The default test application.
pub fn create() -> Application {
    configure().create()
}

/// A post, saved.
pub async fn post() -> laravel::Result<Post> {
    Post::factory().create().await
}

/// The post as a media owner.
pub fn owner(post: &Post) -> ModelRef {
    post.media_owner()
}

/// A `width`×`height` PNG.
pub fn png(width: u32, height: u32) -> Vec<u8> {
    let image = image::RgbaImage::from_fn(width, height, |x, y| {
        image::Rgba([(x * 7 % 255) as u8, (y * 13 % 255) as u8, 120, 255])
    });
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgba8(image)
        .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
        .expect("encodes");
    bytes
}

/// A `width`×`height` JPEG.
pub fn jpeg(width: u32, height: u32) -> Vec<u8> {
    let image = image::RgbImage::from_fn(width, height, |x, y| {
        image::Rgb([(x * 5 % 255) as u8, (y * 3 % 255) as u8, 60])
    });
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgb8(image)
        .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Jpeg)
        .expect("encodes");
    bytes
}

/// A minimal PDF.
pub fn pdf() -> Vec<u8> {
    b"%PDF-1.4\n1 0 obj<<>>endobj\ntrailer<<>>\n%%EOF\n".to_vec()
}

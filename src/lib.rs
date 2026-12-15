//! Media Library for Laravel Rust: files on host models, with buckets, image variants,
//! placeholders, deduplication, direct uploads and an SSRF-guarded remote fetcher.
//!
//! The public API comes in three layers that run the same code:
//!
//! - [`media_library()`]: the facade stand-in, resolving the [`MediaLibraryApi`] contract
//!   from the container (a test can swap in [`MediaLibraryFake`]);
//! - [`MediaLibraryManager`]: the contract's implementation, for dependency injection;
//! - [`actions`]: the use cases themselves.
//!
//! Register [`MediaLibraryServiceProvider`] in your application, with the host models that own
//! media:
//!
//! ```ignore
//! Application::configure().with_providers(|providers| {
//!     providers.add(MediaLibraryServiceProvider::default().model::<Post>());
//! });
//! ```

use laravel::container::Inject;

pub mod actions;
mod buckets;
pub mod commands;
mod config;
mod contract;
pub mod data;
mod dedup;
mod error;
mod events;
mod fake;
mod handles;
pub mod http;
pub mod imaging;
pub mod jobs;
mod manager;
mod models;
mod provider;
pub mod remote;
mod rules;
pub mod support;
mod variants;

pub use buckets::{HasMedia, MediaBucket, MediaBuckets, ModelDefinition, ModelRegistry};
pub use config::{
    ChecksumAlgorithm, DeduplicateScope, ImageDriverName, Limit, MAX_MINUTES, MediaConfig, RemoteHeaders,
};
pub use contract::MediaLibraryApi;
pub use dedup::{DeduplicationScope, GlobalDeduplicationScope, OwnerDeduplicationScope, PathPrefixDeduplicationScope};
pub use error::{
    BucketRejection, IncompleteReason, MediaError, RemoteFetchFailed, RemoteFetchReason, TargetMismatch, VariantProblem,
};
pub use events::{
    DirectUploadHasBeenAdopted, DirectUploadHasBeenRejected, DraftMediaHasBeenBound, MediaHasBeenAdded,
    MediaHasBeenDeleted, MediaHasBeenMoved, MediaHasBeenReplaced, VariantHasBeenGenerated, VariantsHaveBeenDeleted,
    VariantsHaveBeenGenerated,
};
pub use fake::{MediaLibraryFake, Recorded};
pub use handles::ModelMedia;
pub use manager::MediaLibraryManager;
pub use models::{Media, MediaFactory, MediaUpload, MediaUploadFactory};
pub use package_toolkit_for_rust_laravel::async_trait;
pub use package_toolkit_for_rust_laravel::reference::{ModelRef, RefKey};
pub use provider::MediaLibraryServiceProvider;
pub use rules::SafeRemoteUrl;
pub use support::urls::{DefaultUrlGenerator, TemporaryUrlOptions, UrlGenerator};
pub use variants::{Fit, Format, Manipulations, Variant, VariantRegistrar};

/// The translation namespace: `media::validation.remote_url`.
pub const NAMESPACE: &str = "media";

/// The package's API, as registered in the container: the manager, or a fake in tests.
///
/// # Errors
///
/// [`NoApplication`](package_toolkit_for_rust_laravel::app::NoApplication) outside a running
/// application, or when the provider isn't registered.
pub async fn media_library() -> laravel::Result<Inject<dyn MediaLibraryApi>> {
    package_toolkit_for_rust_laravel::app::resolve::<dyn MediaLibraryApi>().await
}

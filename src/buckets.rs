//! Media buckets on host models: the PHP twin's `MediaBucket`, `HasMedia` and the bucket guard.

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::Arc;

use futures_util::future::BoxFuture;
use laravel::model::Model;
use package_toolkit_for_rust_laravel::database::query;
use package_toolkit_for_rust_laravel::reference::ModelRef;

use crate::config::MediaConfig;
use crate::data::Visibility;
use crate::error::{BucketRejection, MediaError};
use crate::models::Media;

use crate::variants::VariantRegistrar;

/// A named group of media on a host model, with its rules.
#[derive(Clone, Default)]
pub struct MediaBucket {
    name: String,
    disk: Option<String>,
    variants_disk: Option<String>,
    accepted_mime_types: Vec<String>,
    accepts_any_mime_type: bool,
    single_file: bool,
    max_file_size: Option<u64>,
    min_dimensions: Option<(u32, u32)>,
    max_dimensions: Option<(u32, u32)>,
    visibility: Option<Visibility>,
    fallback_url: Option<String>,
    fallback_path: Option<String>,
    responsive_widths: Option<Vec<u32>>,
    responsive_ladder: bool,
    responsive_format: Option<crate::variants::Format>,
    variants: VariantRegistrar,
}

impl std::fmt::Debug for MediaBucket {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MediaBucket")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl MediaBucket {
    /// A bucket named `name` with no rules.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }

    /// The bucket's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Stores originals on `disk`.
    #[must_use]
    pub fn use_disk(mut self, disk: impl Into<String>) -> Self {
        self.disk = Some(disk.into());
        self
    }

    /// The bucket's disk.
    pub fn disk(&self) -> Option<&str> {
        self.disk.as_deref()
    }

    /// Stores variants on `disk`.
    #[must_use]
    pub fn storing_variants_on_disk(mut self, disk: impl Into<String>) -> Self {
        self.variants_disk = Some(disk.into());
        self
    }

    /// The bucket's variants disk.
    pub fn variants_disk(&self) -> Option<&str> {
        self.variants_disk.as_deref()
    }

    /// Accepts only these mime types.
    #[must_use]
    pub fn accepts_mime_types<I, S>(mut self, mime_types: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.accepted_mime_types = mime_types.into_iter().map(Into::into).collect();
        self
    }

    /// Accepts any type, even in strict mode.
    #[must_use]
    pub fn accepts_any_mime_type(mut self) -> Self {
        self.accepts_any_mime_type = true;
        self
    }

    /// Keeps one file: adding another deletes the previous one.
    #[must_use]
    pub fn single_file(mut self) -> Self {
        self.single_file = true;
        self
    }

    /// Whether it keeps one file.
    pub fn is_single_file(&self) -> bool {
        self.single_file
    }

    /// Caps a file at `bytes`.
    #[must_use]
    pub fn max_file_size(mut self, bytes: u64) -> Self {
        self.max_file_size = Some(bytes);
        self
    }

    /// Images must be at least `width × height`.
    #[must_use]
    pub fn min_dimensions(mut self, width: u32, height: u32) -> Self {
        self.min_dimensions = Some((width, height));
        self
    }

    /// Images must be at most `width × height`.
    #[must_use]
    pub fn max_dimensions(mut self, width: u32, height: u32) -> Self {
        self.max_dimensions = Some((width, height));
        self
    }

    /// Private media.
    #[must_use]
    pub fn private(mut self) -> Self {
        self.visibility = Some(Visibility::Private);
        self
    }

    /// Public media.
    #[must_use]
    pub fn public(mut self) -> Self {
        self.visibility = Some(Visibility::Public);
        self
    }

    /// Media with `visibility`.
    #[must_use]
    pub fn with_visibility(mut self, visibility: Visibility) -> Self {
        self.visibility = Some(visibility);
        self
    }

    /// The bucket's visibility.
    pub fn visibility(&self) -> Option<Visibility> {
        self.visibility
    }

    /// The URL an empty bucket answers with.
    #[must_use]
    pub fn use_fallback_url(mut self, url: impl Into<String>) -> Self {
        self.fallback_url = Some(url.into());
        self
    }

    /// The bucket's fallback URL.
    pub fn fallback_url(&self) -> Option<&str> {
        self.fallback_url.as_deref()
    }

    /// The path an empty bucket answers with.
    #[must_use]
    pub fn use_fallback_path(mut self, path: impl Into<String>) -> Self {
        self.fallback_path = Some(path.into());
        self
    }

    /// The bucket's fallback path.
    pub fn fallback_path(&self) -> Option<&str> {
        self.fallback_path.as_deref()
    }

    /// Generates responsive variants at `widths` (`None`: the config's ladder, read when the
    /// variants are resolved, so building the bucket needs no application).
    #[must_use]
    pub fn responsive_widths(mut self, widths: Option<Vec<u32>>) -> Self {
        let Some(widths) = widths else {
            self.responsive_widths = None;
            self.responsive_ladder = true;
            return self;
        };
        self.responsive_ladder = false;
        self.responsive_widths = Some(clean_widths(widths));
        self
    }

    /// The responsive widths, ascending, when the bucket has them. The config's ladder is read
    /// from the running application, or the default ladder outside one.
    pub fn responsive_widths_list(&self) -> Option<Vec<u32>> {
        let mut widths = if self.responsive_ladder {
            clean_widths(config_ladder())
        } else {
            self.responsive_widths.clone()?
        };
        widths.sort_unstable();
        Some(widths)
    }

    pub(crate) fn responsive_widths_inner(&self) -> Option<Vec<u32>> {
        self.responsive_widths_list()
    }

    /// The responsive variants' format.
    #[must_use]
    pub fn responsive_format(mut self, format: crate::variants::Format) -> Self {
        self.responsive_format = Some(format);
        self
    }

    pub(crate) fn responsive_format_inner(&self) -> Option<crate::variants::Format> {
        self.responsive_format
    }

    /// Registers the bucket's own variants.
    #[must_use]
    pub fn register_variants(mut self, register: impl FnOnce(&mut VariantRegistrar)) -> Self {
        let mut registrar = VariantRegistrar::new();
        register(&mut registrar);
        self.variants = registrar;
        self
    }

    /// The bucket's own variants.
    pub fn variants(&self) -> &VariantRegistrar {
        &self.variants
    }

    /// The types it accepts: its own list, else the strict-mode default, else any (empty).
    pub fn accepted_mime_types(bucket: Option<&Self>, config: &MediaConfig) -> Vec<String> {
        let own = bucket.map_or_default(|bucket| bucket.accepted_mime_types.clone());
        if !own.is_empty() || bucket.is_some_and(|bucket| bucket.accepts_any_mime_type) || !config.mime_types_strict {
            return own;
        }
        config.default_mime_types()
    }

    /// The size cap: the bucket's own, else the package's.
    pub fn max_file_size_for(bucket: Option<&Self>, config: &MediaConfig) -> Option<u64> {
        bucket
            .and_then(|bucket| bucket.max_file_size)
            .or_else(|| config.max_file_size.get())
    }

    /// Whether the dimensions fit the bounds (no bounds: always; bounds without dimensions: never).
    pub fn fits_dimensions(
        min: Option<(u32, u32)>,
        max: Option<(u32, u32)>,
        width: Option<u32>,
        height: Option<u32>,
    ) -> bool {
        if min.is_none() && max.is_none() {
            return true;
        }
        let (Some(width), Some(height)) = (width, height) else {
            return false;
        };
        if let Some((min_width, min_height)) = min
            && (width < min_width || height < min_height)
        {
            return false;
        }
        max.is_none_or(|(max_width, max_height)| width <= max_width && height <= max_height)
    }

    /// Refuses a file the bucket doesn't take, with the PHP twin's messages.
    ///
    /// # Errors
    ///
    /// `FileUnacceptableForBucket` for a mime type, size or dimensions outside the rules.
    pub fn ensure_accepts(
        bucket: Option<&Self>,
        bucket_name: &str,
        config: &MediaConfig,
        mime_type: Option<&str>,
        size: u64,
        dimensions: Option<(u32, u32)>,
    ) -> Result<(), MediaError> {
        let accepted = Self::accepted_mime_types(bucket, config);
        if !accepted.is_empty() && !mime_type.is_some_and(|mime| accepted.iter().any(|accepted| accepted == mime)) {
            return Err(MediaError::FileUnacceptableForBucket {
                rejection: BucketRejection::MimeType {
                    bucket: bucket_name.to_owned(),
                    mime_type: mime_type.unwrap_or("unknown").to_owned(),
                },
            });
        }
        if let Some(max) = Self::max_file_size_for(bucket, config)
            && size > max
        {
            return Err(MediaError::FileUnacceptableForBucket {
                rejection: BucketRejection::TooLarge {
                    bucket: bucket_name.to_owned(),
                    size,
                    max_bytes: max,
                },
            });
        }
        if let Some(bucket) = bucket
            && mime_type.is_some_and(|mime| mime.starts_with("image/"))
            && !Self::fits_dimensions(
                bucket.min_dimensions,
                bucket.max_dimensions,
                dimensions.map(|(width, _)| width),
                dimensions.map(|(_, height)| height),
            )
        {
            return Err(MediaError::FileUnacceptableForBucket {
                rejection: BucketRejection::Dimensions {
                    bucket: bucket_name.to_owned(),
                    actual: dimensions,
                },
            });
        }
        Ok(())
    }
}

/// Positive widths, first occurrence kept.
fn clean_widths(widths: Vec<u32>) -> Vec<u32> {
    let mut clean: Vec<u32> = Vec::new();
    for width in widths {
        if width > 0 && !clean.contains(&width) {
            clean.push(width);
        }
    }
    clean
}

/// The running application's ladder (`MEDIA_RESPONSIVE_WIDTHS`), or the default one outside an
/// application.
fn config_ladder() -> Vec<u32> {
    laravel::context::Context::current()
        .and_then(|_| {
            laravel::config()
                .get::<MediaConfig>()
                .map(MediaConfig::responsive_widths)
        })
        .unwrap_or_else(|| crate::config::DEFAULT_RESPONSIVE_WIDTHS.to_vec())
}

/// The buckets a host model registers.
#[derive(Debug, Clone, Default)]
pub struct MediaBuckets {
    buckets: BTreeMap<String, MediaBucket>,
}

impl MediaBuckets {
    /// Adds (or replaces) a bucket.
    pub fn add(&mut self, bucket: MediaBucket) -> &mut Self {
        self.buckets.insert(bucket.name.clone(), bucket);
        self
    }

    /// The bucket named `name`.
    pub fn get(&self, name: &str) -> Option<&MediaBucket> {
        self.buckets.get(name)
    }

    /// Every bucket.
    pub fn all(&self) -> impl Iterator<Item = &MediaBucket> {
        self.buckets.values()
    }
}

/// A host model that owns media. Implement it with the buckets and variants it registers, and
/// register the type with the provider so stored media can find their rules again:
///
/// ```ignore
/// impl HasMedia for Post {
///     fn register_media_buckets(buckets: &mut MediaBuckets) {
///         buckets.add(MediaBucket::new("cover").single_file().accepts_mime_types(["image/jpeg"]));
///     }
/// }
///
/// providers.add(MediaLibraryServiceProvider::default().model::<Post>());
/// ```
///
/// The default methods go through the [`media_library()`](crate::media_library) helper, so a
/// test's fake sees every call.
pub trait HasMedia: Model + Send + Sync {
    /// Registers the model's buckets.
    fn register_media_buckets(buckets: &mut MediaBuckets) {
        let _ = buckets;
    }

    /// Registers the model's buckets from the application's settings. The provider calls it once
    /// the configuration is final (in `register`), so a bucket may depend on the host's or a
    /// package's own section; the default calls [`register_media_buckets`](Self::register_media_buckets).
    fn register_media_buckets_with(buckets: &mut MediaBuckets, config: &laravel::config::Config) {
        let _ = config;
        Self::register_media_buckets(buckets);
    }

    /// A bucket the model builds at runtime when none of its registered buckets is called `name`:
    /// for models whose buckets come from database rows (one per placement, per channel, …),
    /// which a registration at boot can't list. Runs in the application's context, so it may read
    /// the database and the settings. The default resolves none, so an unregistered name stays an
    /// open bucket without rules.
    fn resolve_media_bucket(name: &str) -> impl Future<Output = Option<MediaBucket>> + Send {
        let _ = name;
        std::future::ready(None)
    }

    /// Registers variants for every bucket (limit one with `perform_on_buckets`).
    fn register_media_variants(variants: &mut VariantRegistrar) {
        let _ = variants;
    }

    /// The model as a media owner: its morph name and key.
    fn media_owner(&self) -> ModelRef {
        ModelRef::new(
            Self::META.morph,
            crate::models::media::owner_key(&Self::META.key.get(self).to_string()),
        )
    }

    /// The model's media handle: add, list, clear.
    fn media(&self) -> crate::handles::ModelMedia {
        crate::handles::ModelMedia::new(self.media_owner())
    }

    /// Adds a file to one of the model's buckets.
    fn add_media(&self, add: crate::data::AddMedia) -> impl Future<Output = Result<Media, MediaError>> + Send {
        let owner = self.media_owner();
        async move { crate::handles::ModelMedia::new(owner).add(add).await }
    }

    /// The model's media in `bucket`, ordered.
    fn get_media(&self, bucket: &str) -> impl Future<Output = Result<Vec<Media>, MediaError>> + Send {
        let owner = self.media_owner();
        let bucket = bucket.to_owned();
        async move { crate::handles::ModelMedia::new(owner).get(&bucket).await }
    }

    /// The first media in `bucket`.
    fn first_media(&self, bucket: &str) -> impl Future<Output = Result<Option<Media>, MediaError>> + Send {
        let owner = self.media_owner();
        let bucket = bucket.to_owned();
        async move { crate::handles::ModelMedia::new(owner).first(&bucket).await }
    }

    /// Deletes every media in `bucket`, with its files.
    fn clear_media_bucket(&self, bucket: &str) -> impl Future<Output = Result<u64, MediaError>> + Send {
        let owner = self.media_owner();
        let bucket = bucket.to_owned();
        async move { crate::handles::ModelMedia::new(owner).clear(&bucket).await }
    }
}

/// What the media library knows about one registered host model.
#[derive(Clone)]
pub struct ModelDefinition {
    /// Its morph name.
    pub morph: &'static str,
    /// Its buckets.
    pub buckets: MediaBuckets,
    /// Its model-level variants.
    pub variants: VariantRegistrar,
    exists: fn(String, bool) -> BoxFuture<'static, laravel::Result<bool>>,
    resolve: fn(String) -> BoxFuture<'static, Option<MediaBucket>>,
}

impl std::fmt::Debug for ModelDefinition {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ModelDefinition")
            .field("morph", &self.morph)
            .finish_non_exhaustive()
    }
}

impl ModelDefinition {
    /// The definition of `M`, without the application's settings.
    pub fn of<M: HasMedia>() -> Self {
        let mut buckets = MediaBuckets::default();
        M::register_media_buckets(&mut buckets);
        Self::with_buckets::<M>(buckets)
    }

    /// The definition of `M`, with its buckets built from `config`.
    pub fn configured<M: HasMedia>(config: &laravel::config::Config) -> Self {
        let mut buckets = MediaBuckets::default();
        M::register_media_buckets_with(&mut buckets, config);
        Self::with_buckets::<M>(buckets)
    }

    fn with_buckets<M: HasMedia>(buckets: MediaBuckets) -> Self {
        let mut variants = VariantRegistrar::new();
        M::register_media_variants(&mut variants);
        Self {
            morph: M::META.morph,
            buckets,
            variants,
            exists: exists::<M>,
            resolve: resolve::<M>,
        }
    }

    /// The bucket called `name`: a registered one, else the one the model resolves at runtime
    /// ([`HasMedia::resolve_media_bucket`]).
    pub async fn bucket(&self, name: &str) -> Option<MediaBucket> {
        match self.buckets.get(name) {
            Some(bucket) => Some(bucket.clone()),
            None => (self.resolve)(name.to_owned()).await,
        }
    }

    /// Whether the row keyed `id` exists; with `lock`, locks it for update (inside a transaction).
    ///
    /// # Errors
    ///
    /// When the query fails.
    pub async fn exists(&self, id: &str, lock: bool) -> laravel::Result<bool> {
        (self.exists)(id.to_owned(), lock).await
    }
}

fn resolve<M: HasMedia>(name: String) -> BoxFuture<'static, Option<MediaBucket>> {
    Box::pin(async move { M::resolve_media_bucket(&name).await })
}

fn exists<M: HasMedia>(id: String, lock: bool) -> BoxFuture<'static, laravel::Result<bool>> {
    Box::pin(async move {
        let key = match package_toolkit_for_rust_laravel::reference::parse_int_key(&id) {
            Some(number) => serde_json::from_value::<M::Key>(serde_json::json!(number))
                .or_else(|_| serde_json::from_value::<M::Key>(serde_json::json!(id))),
            _ => serde_json::from_value::<M::Key>(serde_json::json!(id)),
        };
        let Ok(key) = key else {
            return Ok(false);
        };
        let builder = if lock {
            query::<M>().lock_for_update()
        } else {
            query::<M>()
        };
        Ok(builder.find(key).await?.is_some())
    })
}

/// The registered host models, by morph name.
#[derive(Debug, Clone, Default)]
pub struct ModelRegistry {
    models: BTreeMap<&'static str, ModelDefinition>,
}

impl ModelRegistry {
    /// Registers `M`.
    pub fn register<M: HasMedia>(&mut self) {
        self.insert(ModelDefinition::of::<M>());
    }

    /// Registers a definition (replacing one with the same morph name).
    pub fn insert(&mut self, definition: ModelDefinition) {
        self.models.insert(definition.morph, definition);
    }

    /// The model stored under `morph`.
    pub fn get(&self, morph: &str) -> Option<&ModelDefinition> {
        self.models.get(morph)
    }

    /// Every registered morph name.
    pub fn morphs(&self) -> Vec<&'static str> {
        self.models.keys().copied().collect()
    }

    /// Every disk a registered bucket names for its originals or variants.
    pub(crate) fn bucket_disks(&self) -> Vec<String> {
        self.models
            .values()
            .flat_map(|definition| definition.buckets.all())
            .flat_map(|bucket| [bucket.disk(), bucket.variants_disk()])
            .flatten()
            .map(str::to_owned)
            .collect()
    }
}

/// The registry in the container (empty when the provider registered none).
pub(crate) async fn registry() -> Arc<ModelRegistry> {
    match package_toolkit_for_rust_laravel::app::resolve::<ModelRegistry>().await {
        Ok(registry) => Arc::new((*registry).clone()),
        Err(_) => Arc::new(ModelRegistry::default()),
    }
}

/// The registered definition of `owner`'s model.
pub(crate) async fn definition_for(owner: Option<&ModelRef>) -> Option<ModelDefinition> {
    let owner = owner?;
    registry().await.get(&owner.kind).cloned()
}

/// `owner`'s bucket `name`, when its model registers one.
pub(crate) async fn bucket_for(owner: Option<&ModelRef>, name: &str) -> Option<MediaBucket> {
    definition_for(owner).await?.bucket(name).await
}

/// Refuses an owner whose row doesn't exist: a registered model is looked up (and, with `lock`,
/// locked); an unregistered one only needs a non-empty key.
pub(crate) async fn ensure_saved_owner(owner: Option<&ModelRef>, lock: bool) -> Result<(), MediaError> {
    let Some(owner) = owner else {
        return Ok(());
    };
    let id = owner.id.to_string();
    let unsaved = || MediaError::MediaOwnerNotSaved {
        model: owner.kind.clone(),
    };
    if id.is_empty() || id == "0" {
        return Err(unsaved());
    }
    if !known_owner(owner).await?.exists(&id, lock).await? {
        return Err(unsaved());
    }
    Ok(())
}

/// The definition of `owner`'s model, or `UnknownModel`: an owner the provider doesn't know
/// would otherwise get none of its buckets' rules (the PHP twin's models carry their own).
pub(crate) async fn known_owner(owner: &ModelRef) -> Result<ModelDefinition, MediaError> {
    definition_for(Some(owner))
        .await
        .ok_or_else(|| MediaError::UnknownModel {
            morph: owner.kind.clone(),
        })
}

/// The variants a media gets: its bucket's (with responsive widths) and its model's.
pub(crate) async fn variants_for(media: &Media) -> Vec<crate::variants::Variant> {
    variants_for_owner(media.owner().as_ref(), media).await
}

/// The variants `media` gets in `owner`'s bucket (a draft borrows its owner's).
pub(crate) async fn variants_for_owner(owner: Option<&ModelRef>, media: &Media) -> Vec<crate::variants::Variant> {
    let Some(definition) = definition_for(owner).await else {
        return Vec::new();
    };
    let bucket = definition.bucket(&media.bucket_name).await;
    crate::variants::resolve(bucket.as_ref(), &definition.variants, &media.bucket_name, Some(media))
}

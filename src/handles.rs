//! Scoped handles: one owner's media.

use package_toolkit_for_rust_laravel::reference::ModelRef;

use crate::data::AddMedia;
use crate::error::MediaError;
use crate::models::Media;

/// One owner's media. Every call goes through [`media_library()`](crate::media_library), so a
/// test's fake sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelMedia {
    owner: ModelRef,
}

impl ModelMedia {
    /// The handle for `owner`.
    pub fn new(owner: ModelRef) -> Self {
        Self { owner }
    }

    /// The owner.
    pub fn owner(&self) -> &ModelRef {
        &self.owner
    }

    /// Adds a file to the owner (the input's owner is replaced).
    ///
    /// # Errors
    ///
    /// As [`MediaLibraryApi::add`](crate::MediaLibraryApi::add).
    pub async fn add(&self, add: AddMedia) -> Result<Media, MediaError> {
        crate::media_library().await?.add(add.to(self.owner.clone())).await
    }

    /// The owner's media in `bucket`, in order.
    ///
    /// # Errors
    ///
    /// When the query fails.
    pub async fn get(&self, bucket: &str) -> Result<Vec<Media>, MediaError> {
        crate::media_library()
            .await?
            .media_of(Some(self.owner.clone()), bucket)
            .await
    }

    /// The first media in `bucket`.
    ///
    /// # Errors
    ///
    /// When the query fails.
    pub async fn first(&self, bucket: &str) -> Result<Option<Media>, MediaError> {
        Ok(self.get(bucket).await?.into_iter().next())
    }

    /// Whether `bucket` holds any media.
    ///
    /// # Errors
    ///
    /// When the query fails.
    pub async fn has(&self, bucket: &str) -> Result<bool, MediaError> {
        Ok(!self.get(bucket).await?.is_empty())
    }

    /// Deletes every media in `bucket` with its files; returns how many.
    ///
    /// # Errors
    ///
    /// When a query fails.
    pub async fn clear(&self, bucket: &str) -> Result<u64, MediaError> {
        crate::media_library()
            .await?
            .clear(Some(self.owner.clone()), bucket)
            .await
    }

    /// Deletes one of the owner's media (row and files).
    ///
    /// # Errors
    ///
    /// `MediaDoesNotBelongToModel` for global media or another model's, else as
    /// [`MediaLibraryApi::delete`](crate::MediaLibraryApi::delete).
    pub async fn delete(&self, media: &Media) -> Result<(), MediaError> {
        let owns = media.model_type.as_deref() == Some(self.owner.kind.as_str())
            && media.model_id.as_deref() == Some(self.owner.id.to_string().as_str());
        if !owns {
            return Err(MediaError::MediaDoesNotBelongToModel {
                uuid: media.uuid.to_string(),
                owner: format!("{}#{}", self.owner.kind, self.owner.id),
            });
        }
        crate::media_library().await?.delete(media).await
    }

    /// Attaches `media` to the owner's `bucket`, sharing its file.
    ///
    /// # Errors
    ///
    /// As [`MediaLibraryApi::attach`](crate::MediaLibraryApi::attach).
    pub async fn attach(&self, media: &Media, bucket: &str) -> Result<Media, MediaError> {
        crate::media_library()
            .await?
            .attach(media, Some(self.owner.clone()), bucket)
            .await
    }

    /// Binds the draft `token` to the owner's `bucket`.
    ///
    /// # Errors
    ///
    /// As [`MediaLibraryApi::bind_draft`](crate::MediaLibraryApi::bind_draft).
    pub async fn bind_draft(&self, token: &str, bucket: &str) -> Result<Media, MediaError> {
        crate::media_library()
            .await?
            .bind_draft(token, self.owner.clone(), bucket)
            .await
    }

    /// The URL of the first media in `bucket` (`variant` `""`: the original), else the bucket's
    /// fallback URL, else `""`.
    ///
    /// # Errors
    ///
    /// As [`MediaLibraryApi::url`](crate::MediaLibraryApi::url).
    pub async fn url(&self, bucket: &str, variant: &str) -> Result<String, MediaError> {
        let library = crate::media_library().await?;
        match library
            .media_of(Some(self.owner.clone()), bucket)
            .await?
            .into_iter()
            .next()
        {
            Some(media) => library.url(&media, variant).await,
            None => Ok(crate::buckets::bucket_for(Some(&self.owner), bucket)
                .await
                .and_then(|bucket| bucket.fallback_url().map(str::to_owned))
                .unwrap_or_default()),
        }
    }
}

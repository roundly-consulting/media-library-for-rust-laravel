//! Queued work.

use laravel::queue::{Queueable, job};

use crate::models::Media;

/// Generates a media's queued variants. Dispatched after the commit; a media deleted in the
/// meantime is skipped.
#[derive(Debug, Clone, Queueable)]
pub struct GenerateVariantsJob {
    /// The media's key.
    pub media_id: i64,
    /// The variants to (re)generate.
    pub variant_names: Vec<String>,
}

#[job(name = "media-library.generate-variants")]
impl GenerateVariantsJob {
    async fn handle(self) -> laravel::Result<()> {
        if self.variant_names.is_empty() {
            return Ok(());
        }
        let Some(media) = Media::query().find(self.media_id).await? else {
            return Ok(());
        };
        if media.deleted_at.is_some() {
            return Ok(());
        }
        crate::media_library()
            .await?
            .regenerate(media, self.variant_names, true)
            .await?;
        Ok(())
    }
}

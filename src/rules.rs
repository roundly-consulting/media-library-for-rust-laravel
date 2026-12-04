//! Validation rules.

use laravel::validation::{Field, RuleError, ValidationRule};
use package_toolkit_for_rust_laravel::translation;

/// A public `http(s)` URL the guard would fetch. Every refusal shows the same message
/// (`media::validation.remote_url`), so a user can't tell which internal names exist; call
/// [`MediaLibraryApi::vet_url`](crate::MediaLibraryApi::vet_url) for the exact reason. The URL
/// is vetted again when it is fetched: DNS can change in between.
///
/// ```ignore
/// #[validate(required, max_length(2048), SafeRemoteUrl)]
/// source: String,
/// ```
#[derive(Debug, Clone, Copy, Default)]
pub struct SafeRemoteUrl;

impl ValidationRule for SafeRemoteUrl {
    async fn validate(&self, field: &Field<'_>) -> Result<(), RuleError> {
        let refuse = || field.reject(translation::trans("media::validation.remote_url"));
        let Some(url) = field.value.and_then(|value| value.as_str()) else {
            return Err(refuse());
        };
        let library = crate::media_library().await?;
        match library.vet_url(url).await {
            Ok(_) => Ok(()),
            Err(crate::MediaError::Remote(_)) => Err(refuse()),
            Err(error) => Err(laravel::Error::from(error).into()),
        }
    }
}

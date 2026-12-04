//! The SSRF-guarded remote URL fetcher, on its own.

use crate::config;
use crate::data::{FetchOptions, RemoteResponse, VettedUrl};
use crate::error::MediaError;
use crate::remote::{fetch, guard};

/// Vets a URL: canonical, allowed scheme and port, no credentials, resolving only to public
/// addresses (unless allowlisted).
#[derive(Debug, Clone, Copy, Default)]
pub struct VetRemoteUrl;

impl VetRemoteUrl {
    /// The action.
    pub fn new() -> Self {
        Self
    }

    /// Vets `url`.
    ///
    /// # Errors
    ///
    /// `Remote(..)` naming the reason the URL is refused.
    pub async fn execute(&self, url: &str) -> Result<VettedUrl, MediaError> {
        let config = config::current();
        Ok(guard::vet(url, &guard::GuardSettings::from_config(&config)).await?)
    }
}

/// Fetches a URL through the guard, every redirect hop vetted and pinned.
#[derive(Debug, Clone, Copy, Default)]
pub struct FetchRemoteUrl;

impl FetchRemoteUrl {
    /// The action.
    pub fn new() -> Self {
        Self
    }

    /// Fetches `url`.
    ///
    /// # Errors
    ///
    /// `Remote(..)` with the reason, retryability and status.
    pub async fn execute(&self, url: &str, options: &FetchOptions) -> Result<RemoteResponse, MediaError> {
        let config = config::current();
        Ok(fetch::fetch(&config, url, options).await?)
    }
}

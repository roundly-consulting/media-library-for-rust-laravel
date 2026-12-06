//! Which rows a new or replaced original may share a stored file with: the PHP twin's
//! `DeduplicationScope` and its three built-in scopes.

use std::sync::Arc;

use laravel::db::Builder;

use crate::config::{DeduplicateScope, MediaConfig};
use crate::models::Media;

/// Narrows the rows an original may be shared with (`MEDIA_DEDUPLICATE_SCOPE`).
///
/// Dedup finds rows that already store identical bytes on the same disk with the same
/// visibility; a scope narrows those candidates, so in a multi-tenant application one tenant's
/// media never points at a file another tenant's upload wrote. The package runs the scope again
/// on the chosen row under its row lock, so a row that left the scope in between isn't shared.
///
/// Bind your own in place of the configured one:
///
/// ```ignore
/// app.instance_as(Arc::new(TenantScope) as Arc<dyn DeduplicationScope>);
/// ```
pub trait DeduplicationScope: Send + Sync {
    /// Narrows `candidates` to the rows `media` may share an original with, or `None` when
    /// `media` must store its own copy. `media` is the row being stored (not saved yet on an add,
    /// so its `id` is 0) with its owner, bucket, disk, visibility and draft token set.
    fn constrain(&self, candidates: Builder<Media>, media: &Media) -> Option<Builder<Media>>;
}

/// `global`: any row with identical bytes on the same disk and visibility.
#[derive(Debug, Clone, Copy, Default)]
pub struct GlobalDeduplicationScope;

impl DeduplicationScope for GlobalDeduplicationScope {
    fn constrain(&self, candidates: Builder<Media>, _media: &Media) -> Option<Builder<Media>> {
        Some(candidates)
    }
}

/// `owner`: only media of the same owner (any bucket); global media only with global media; a
/// draft never shares, since whose file it would point at can't be known before it is bound.
#[derive(Debug, Clone, Copy, Default)]
pub struct OwnerDeduplicationScope;

impl DeduplicationScope for OwnerDeduplicationScope {
    fn constrain(&self, candidates: Builder<Media>, media: &Media) -> Option<Builder<Media>> {
        if media.draft_token.is_some() {
            return None;
        }
        Some(match (&media.model_type, &media.model_id) {
            (Some(kind), Some(id)) => candidates
                .filter(Media::model_type.eq(kind.as_str()))
                .filter(Media::model_id.eq(id.as_str())),
            _ => candidates
                .filter(Media::model_type.is_null())
                .filter(Media::model_id.is_null())
                .filter(Media::draft_token.is_null()),
        })
    }
}

/// `path_prefix`: only files stored under the same directory prefix ahead of the media's own
/// `{uuid}` segment (`tenants/42/` for `tenants/42/{uuid}/…`). Rows without a stored `path` are
/// never shared under this scope.
#[derive(Debug, Clone, Copy, Default)]
pub struct PathPrefixDeduplicationScope;

impl PathPrefixDeduplicationScope {
    /// The directory prefix `media`'s original is stored under, ending in a slash (or empty).
    pub fn prefix_for(media: &Media) -> String {
        let path = media.original_path();
        let uuid = media.uuid.to_string();
        let mut segments: Vec<&str> = path.trim_matches('/').split('/').collect();
        if let Some(own) = segments.iter().position(|segment| *segment == uuid) {
            segments.truncate(own);
        } else {
            segments.pop();
        }
        let segments: Vec<&str> = segments.into_iter().filter(|segment| !segment.is_empty()).collect();
        if segments.is_empty() {
            String::new()
        } else {
            format!("{}/", segments.join("/"))
        }
    }
}

impl DeduplicationScope for PathPrefixDeduplicationScope {
    fn constrain(&self, candidates: Builder<Media>, media: &Media) -> Option<Builder<Media>> {
        let prefix = Self::prefix_for(media);
        let candidates = candidates.filter(!Media::path.is_null());
        if prefix.is_empty() {
            return Some(candidates);
        }
        // `starts_with` takes the prefix literally but ignores case; the case-sensitive pattern
        // keeps `Tenant/` and `tenant/` apart, as the PHP twin's `substr(path, 1, n) = prefix`.
        Some(
            candidates
                .filter(Media::path.starts_with(&prefix))
                .filter(Media::path.like_case_sensitive(format!("{prefix}%"))),
        )
    }
}

/// The scope in force: the container's `dyn DeduplicationScope`, else the configured built-in.
pub(crate) async fn scope(config: &MediaConfig) -> Arc<dyn DeduplicationScope> {
    if let Ok(scope) = package_toolkit_for_rust_laravel::app::resolve::<dyn DeduplicationScope>().await {
        return scope.into();
    }
    match config.deduplicate_scope {
        DeduplicateScope::Global => Arc::new(GlobalDeduplicationScope),
        DeduplicateScope::Owner => Arc::new(OwnerDeduplicationScope),
        DeduplicateScope::PathPrefix => Arc::new(PathPrefixDeduplicationScope),
    }
}

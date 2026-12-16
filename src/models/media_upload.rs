//! The `media_uploads` row: one direct-upload ticket, from issue to adoption, rejection, abort
//! or expiry.

use laravel::model::{Faker, IntoCreate, create, factory, model};
use laravel::str::Uuid;
use laravel::time::Timestamp;
use package_toolkit_for_rust_laravel::ulid::LowerUlid;

use crate::data::{DirectUploadStatus, Visibility};

/// A direct-upload ticket. Only the sha256 of its bearer token is stored, and it is never
/// serialized.
#[model(table = "media_uploads")]
pub struct MediaUpload {
    /// The key: a ULID, stored lower case as PHP's `HasUlids` stores it.
    pub id: LowerUlid,
    /// sha256 of the bearer token.
    #[serde(skip)]
    pub token_hash: String,
    /// The uuid the adopted media gets.
    pub media_uuid: Uuid,
    /// The disk the client uploads to.
    pub disk: String,
    /// The object key the client uploads to.
    pub path: String,
    /// Whether the upload lands at its final path (no move on adoption).
    #[default]
    pub in_place: bool,
    /// The target bucket.
    pub bucket_name: String,
    /// The target owner's morph name.
    pub model_type: Option<String>,
    /// The target owner's key.
    pub model_id: Option<String>,
    /// Whether adoption makes a draft.
    #[default]
    pub draft: bool,
    /// Who the ticket was issued to.
    pub actor_type: Option<String>,
    /// Who the ticket was issued to.
    pub actor_id: Option<String>,
    /// The client's file name.
    pub file_name: String,
    /// The size the client declared.
    pub declared_size: Option<i64>,
    /// The mime type the client declared.
    pub declared_mime: Option<String>,
    /// The checksum the client declared.
    pub declared_checksum: Option<String>,
    /// The most bytes adoption accepts.
    pub max_size: i64,
    /// The adopted media's visibility.
    pub visibility: Visibility,
    /// Adoption options (name, custom properties).
    pub options: Option<serde_json::Value>,
    /// Multipart upload id (unused: single PUT only).
    pub multipart_upload_id: Option<String>,
    /// Multipart part size (unused).
    pub part_size: Option<i64>,
    /// Multipart part count (unused).
    pub part_count: Option<i64>,
    /// The ticket's state.
    pub status: DirectUploadStatus,
    /// Why it was rejected.
    pub failure_reason: Option<String>,
    /// The adopted media's id.
    pub media_id: Option<i64>,
    /// When the ticket expires.
    pub expires_at: Timestamp,
    /// When adoption claimed it.
    pub claimed_at: Option<Timestamp>,
    /// When it was created.
    pub created_at: Option<Timestamp>,
    /// When it was last changed.
    pub updated_at: Option<Timestamp>,
}

impl MediaUpload {
    /// An adoption option, such as `name`.
    pub fn option(&self, key: &str) -> Option<serde_json::Value> {
        self.options.as_ref()?.get(key).cloned()
    }
}

/// Builds pending `MediaUpload` tickets for tests.
#[factory(MediaUpload)]
pub struct MediaUploadFactory;

impl MediaUploadFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<MediaUpload> {
        let uuid = laravel::str::uuid();
        let word = fake.word();
        create!(MediaUpload {
            token_hash: crate::support::checksum::digest(crate::config::ChecksumAlgorithm::Sha256, word.as_bytes()),
            media_uuid: uuid,
            disk: "public",
            path: format!("_uploads/{uuid}"),
            bucket_name: "default",
            file_name: format!("{word}.txt"),
            max_size: 1_048_576_i64,
            visibility: Visibility::Public,
            status: DirectUploadStatus::Pending,
            expires_at: laravel::now() + std::time::Duration::from_mins(15),
        })
    }
}

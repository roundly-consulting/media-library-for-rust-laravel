//! The `media` row: one stored file, global or attached to a host model's bucket.

use laravel::model::{Faker, IntoCreate, create, factory, model};
use laravel::str::Uuid;
use laravel::time::Timestamp;
use package_toolkit_for_rust_laravel::reference::{ModelRef, RefKey};
use serde::Deserialize;

use crate::data::{GeneratedVariant, GeneratedVariants, Placeholders, Visibility};

/// A stored file. Global when `model_type` and `model_id` are both null (and it isn't a draft);
/// otherwise it belongs to the host model they name, in the bucket `bucket_name`.
///
/// Trashing sets `deleted_at` and keeps the files; the manager's `delete` removes the row and,
/// after the commit, every file no other row shares.
#[model(table = "media", route_key = "uuid")]
#[derive(Deserialize)]
pub struct Media {
    /// The key.
    pub id: i64,
    /// The public identifier, used in paths and the stream route.
    pub uuid: Uuid,
    /// The owner's morph name, or `None` for global media and unbound drafts.
    pub model_type: Option<String>,
    /// The owner's key, as text.
    pub model_id: Option<String>,
    /// The owner's bucket.
    #[default]
    pub bucket_name: String,
    /// The display name.
    pub name: String,
    /// The safe stored file name.
    pub file_name: String,
    /// The sniffed mime type.
    pub mime_type: Option<String>,
    /// The file name's extension, lower-case.
    pub extension: Option<String>,
    /// The disk the original is on.
    pub disk: String,
    /// The disk variants go to, when not the original's.
    pub variants_disk: Option<String>,
    /// The stored original's path; on dedup, the canonical row's file.
    pub path: Option<String>,
    /// The original's size in bytes.
    pub size: i64,
    /// Who may read the files.
    #[default]
    pub visibility: Visibility,
    /// Free-form properties.
    pub custom_properties: Option<serde_json::Value>,
    /// The variants generated so far.
    pub generated_variants: Option<GeneratedVariants>,
    /// The content hash: dedup key and integrity baseline.
    pub checksum: Option<String>,
    /// The image's width, for images.
    pub width: Option<i64>,
    /// The image's height, for images.
    pub height: Option<i64>,
    /// `ThumbHash` and `BlurHash` placeholders, for images.
    pub placeholders: Option<Placeholders>,
    /// The bearer token of an unbound draft. Never serialized.
    #[serde(skip_serializing, default)]
    pub draft_token: Option<String>,
    /// When an unbound draft becomes prunable.
    pub draft_expires_at: Option<Timestamp>,
    /// The position within the owner's bucket.
    pub order_column: Option<i64>,
    /// When it was created.
    pub created_at: Option<Timestamp>,
    /// When it was last changed.
    pub updated_at: Option<Timestamp>,
    /// When it was trashed.
    pub deleted_at: Option<Timestamp>,
}

impl Media {
    /// Rows not trashed: the PHP twin's soft-delete scope, which every read of live media applies.
    pub fn not_trashed() -> laravel::db::Builder<Self> {
        Self::query().filter(Self::deleted_at.is_null())
    }

    /// Trashed rows only.
    pub fn only_trashed() -> laravel::db::Builder<Self> {
        Self::query().filter(!Self::deleted_at.is_null())
    }

    /// The owner, or `None` for global media and unbound drafts.
    pub fn owner(&self) -> Option<ModelRef> {
        match (&self.model_type, &self.model_id) {
            (Some(kind), Some(id)) => Some(ModelRef::new(kind.clone(), owner_key(id))),
            _ => None,
        }
    }

    /// Whether it is global: no owner and not a draft.
    pub fn is_global(&self) -> bool {
        self.model_type.is_none() && self.model_id.is_none() && self.draft_token.is_none()
    }

    /// Whether it is an unbound draft.
    pub fn is_draft(&self) -> bool {
        self.draft_token.is_some()
    }

    /// Whether it was trashed.
    pub fn is_trashed(&self) -> bool {
        self.deleted_at.is_some()
    }

    /// Whether anyone with the URL may read it.
    pub fn is_public(&self) -> bool {
        self.visibility == Visibility::Public
    }

    /// Whether only signed URLs may read it.
    pub fn is_private(&self) -> bool {
        self.visibility == Visibility::Private
    }

    /// Whether the mime type is an image type.
    pub fn is_image(&self) -> bool {
        self.mime_type.as_deref().is_some_and(|mime| mime.starts_with("image/"))
    }

    /// The directory of the original: `{uuid}/`.
    pub fn directory(&self) -> String {
        format!("{}/", self.uuid)
    }

    /// The directory of the variants: `{uuid}/variants/`.
    pub fn variants_directory(&self) -> String {
        format!("{}/variants/", self.uuid)
    }

    /// The stored original's path: the recorded `path`, else `{uuid}/{file_name}`.
    pub fn original_path(&self) -> String {
        match self.path.as_deref() {
            Some(path) if !path.is_empty() => path.to_owned(),
            _ => format!("{}{}", self.directory(), self.file_name),
        }
    }

    /// A generated variant's path: `{uuid}/variants/{file_name}`, or `None` when it wasn't generated.
    pub fn variant_path(&self, variant: &str) -> Option<String> {
        self.generated_variant(variant)
            .map(|record| format!("{}{}", self.variants_directory(), record.file_name))
    }

    /// Every generated variant, by name.
    pub fn generated_variant_records(&self) -> Vec<(String, GeneratedVariant)> {
        self.generated_variants.as_ref().map_or_default(|records| {
            records
                .0
                .iter()
                .filter(|(_, record)| !record.file_name.is_empty() && !record.disk.is_empty())
                .map(|(name, record)| (name.clone(), record.clone()))
                .collect()
        })
    }

    /// One generated variant's record.
    pub fn generated_variant(&self, name: &str) -> Option<GeneratedVariant> {
        if name.is_empty() {
            return None;
        }
        self.generated_variants
            .as_ref()
            .and_then(|records| records.0.get(name))
            .filter(|record| !record.file_name.is_empty() && !record.disk.is_empty())
            .cloned()
    }

    /// Whether `name` has been generated.
    pub fn has_generated_variant(&self, name: &str) -> bool {
        self.generated_variant(name).is_some()
    }

    /// A variant's recorded size.
    pub fn variant_size(&self, name: &str) -> Option<u64> {
        self.generated_variant(name).and_then(|record| record.size)
    }

    /// The recorded size of every variant.
    pub fn variants_size(&self) -> u64 {
        self.generated_variant_records()
            .iter()
            .map(|(_, record)| record.size.unwrap_or(0))
            .sum()
    }

    /// The original plus its variants.
    pub fn stored_size(&self) -> u64 {
        u64::try_from(self.size).unwrap_or(0) + self.variants_size()
    }

    /// The disk a variant (or, for `""`, the original) is read from.
    pub fn disk_for(&self, variant: &str) -> String {
        if variant.is_empty() {
            return self.disk.clone();
        }
        match self.generated_variant(variant) {
            Some(record) => record.disk,
            None => self.variants_disk.clone().unwrap_or_else(|| self.disk.clone()),
        }
    }

    /// A custom property by dot path (`"meta.author"`).
    pub fn custom_property(&self, key: &str) -> Option<serde_json::Value> {
        let mut value = self.custom_properties.as_ref()?;
        for segment in key.split('.') {
            value = match value {
                serde_json::Value::Object(map) => map.get(segment)?,
                serde_json::Value::Array(items) => items.get(segment.parse::<usize>().ok()?)?,
                _ => return None,
            };
        }
        Some(value.clone())
    }

    /// The `ThumbHash` placeholder.
    pub fn thumbhash(&self) -> Option<&str> {
        self.placeholders
            .as_ref()
            .and_then(|placeholders| placeholders.thumbhash.as_deref())
            .filter(|hash| !hash.is_empty())
    }

    /// The `BlurHash` placeholder.
    pub fn blurhash(&self) -> Option<&str> {
        self.placeholders
            .as_ref()
            .and_then(|placeholders| placeholders.blurhash.as_deref())
            .filter(|hash| !hash.is_empty())
    }

    /// A tiny PNG data URI rendered from the `ThumbHash` (else the `BlurHash`), for an inline
    /// `background-image` while the real image loads.
    pub fn placeholder_data_uri(&self) -> Option<String> {
        crate::imaging::placeholders::data_uri(self.placeholders.as_ref()?)
    }
}

/// An owner key as stored: a canonical integer (`"5"`) becomes an integer key, anything else
/// (`"05"`, a UUID) stays a string.
pub(crate) fn owner_key(id: &str) -> RefKey {
    package_toolkit_for_rust_laravel::reference::parse_int_key(id)
        .map_or_else(|| RefKey::String(id.to_owned()), RefKey::Int)
}

/// Builds `Media` rows for tests and seeders: a public text file on the `public` disk.
#[factory(Media)]
pub struct MediaFactory;

impl MediaFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<Media> {
        let uuid = laravel::str::uuid();
        let word = fake.word();
        create!(Media {
            uuid,
            name: word.clone(),
            file_name: format!("{word}.txt"),
            mime_type: Some("text/plain".to_owned()),
            extension: Some("txt".to_owned()),
            disk: "public",
            size: 1024_i64,
        })
    }

    /// Global media: no owner.
    #[must_use]
    pub fn global(self) -> Self {
        self.state(|media, _| media.model_type(None::<String>).model_id(None::<String>))
    }

    /// Private media.
    #[must_use]
    pub fn private(self) -> Self {
        self.state(|media, _| media.visibility(Visibility::Private))
    }

    /// An image (`image/jpeg`, 800×600).
    #[must_use]
    pub fn image(self) -> Self {
        self.state(|media, fake| {
            let word = fake.word();
            media
                .file_name(format!("{word}.jpg"))
                .mime_type(Some("image/jpeg".to_owned()))
                .extension(Some("jpg".to_owned()))
                .width(Some(800_i64))
                .height(Some(600_i64))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_canonical_integer_owner_key_reads_as_an_integer() {
        assert_eq!(owner_key("5"), RefKey::Int(5));
        assert_eq!(owner_key("0"), RefKey::Int(0));
        for spelling in ["05", "+5", " 5", "-5", "0193b6a2-6f1e-7c3a-9d2b-4c5e6f708192"] {
            assert_eq!(owner_key(spelling), RefKey::String(spelling.to_owned()), "{spelling:?}");
        }
    }
}

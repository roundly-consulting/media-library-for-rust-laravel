//! Variant definitions: the PHP twin's `Variant`, `VariantRegistrar` and `VariantResolver`.

use std::fmt;
use std::str::FromStr;

use crate::buckets::MediaBucket;
use crate::error::{MediaError, VariantProblem};
use crate::models::Media;

/// The formats a variant may ask for (`jpeg` is stored as `jpg`).
pub const FORMATS: &[&str] = &["jpg", "jpeg", "png", "webp", "avif", "gif"];

/// A variant's output format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Format {
    /// JPEG, stored as `jpg` (`"jpeg"` parses to it).
    Jpg,
    /// PNG.
    Png,
    /// WebP.
    Webp,
    /// AVIF. The built-in driver can't write it, so its variants fail as `UnsupportedFormat`.
    Avif,
    /// GIF.
    Gif,
}

impl Format {
    /// The extension the variant is stored with.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Jpg => "jpg",
            Self::Png => "png",
            Self::Webp => "webp",
            Self::Avif => "avif",
            Self::Gif => "gif",
        }
    }
}

impl fmt::Display for Format {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for Format {
    type Err = MediaError;

    /// `jpg`, `jpeg`, `png`, `webp`, `avif` or `gif`, in any case.
    fn from_str(format: &str) -> Result<Self, Self::Err> {
        match format.to_ascii_lowercase().as_str() {
            "jpg" | "jpeg" => Ok(Self::Jpg),
            "png" => Ok(Self::Png),
            "webp" => Ok(Self::Webp),
            "avif" => Ok(Self::Avif),
            "gif" => Ok(Self::Gif),
            other => Err(MediaError::InvalidVariant {
                problem: VariantProblem::UnsupportedFormat {
                    driver: "media".to_owned(),
                    format: other.to_owned(),
                },
            }),
        }
    }
}

/// How a variant fits its box.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Fit {
    /// Scale to fit inside, keeping the ratio.
    #[default]
    Contain,
    /// Scale to cover, then crop the middle.
    Cover,
    /// The same as `Cover`.
    Crop,
    /// Scale to fit inside, then pad to the box with the background.
    Fill,
    /// Scale to the box, ignoring the ratio.
    Stretch,
}

impl FromStr for Fit {
    type Err = MediaError;

    fn from_str(mode: &str) -> Result<Self, Self::Err> {
        match mode {
            "contain" => Ok(Self::Contain),
            "cover" => Ok(Self::Cover),
            "crop" => Ok(Self::Crop),
            "fill" => Ok(Self::Fill),
            "stretch" => Ok(Self::Stretch),
            other => Err(MediaError::InvalidVariant {
                problem: VariantProblem::FitMode { mode: other.to_owned() },
            }),
        }
    }
}

impl fmt::Display for Fit {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Contain => "contain",
            Self::Cover => "cover",
            Self::Crop => "crop",
            Self::Fill => "fill",
            Self::Stretch => "stretch",
        })
    }
}

/// A named image variant: size, fit, format, quality.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variant {
    /// The name (`thumb`, `responsive-640`).
    pub name: String,
    width: Option<u32>,
    height: Option<u32>,
    fit: Fit,
    format: Option<Format>,
    quality: Option<u8>,
    background: Option<String>,
    sharpen: u32,
    buckets: Vec<String>,
    queued: Option<bool>,
    disk: Option<String>,
}

impl Variant {
    /// A variant named `name` that keeps the original's size and format.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            width: None,
            height: None,
            fit: Fit::Contain,
            format: None,
            quality: None,
            background: None,
            sharpen: 0,
            buckets: Vec::new(),
            queued: None,
            disk: None,
        }
    }

    /// The box width.
    #[must_use]
    pub fn width(mut self, width: u32) -> Self {
        self.width = Some(width);
        self
    }

    /// The box height.
    #[must_use]
    pub fn height(mut self, height: u32) -> Self {
        self.height = Some(height);
        self
    }

    /// How it fits the box.
    #[must_use]
    pub fn fit(mut self, fit: Fit) -> Self {
        self.fit = fit;
        self
    }

    /// The output format.
    #[must_use]
    pub fn format(mut self, format: Format) -> Self {
        self.format = Some(format);
        self
    }

    /// The quality, 1–100.
    ///
    /// # Errors
    ///
    /// Outside 1–100.
    pub fn quality(mut self, quality: i64) -> Result<Self, MediaError> {
        match u8::try_from(quality) {
            Ok(value @ 1..=100) => {
                self.quality = Some(value);
                Ok(self)
            }
            _ => Err(MediaError::InvalidVariant {
                problem: VariantProblem::Quality { quality },
            }),
        }
    }

    /// The flatten/padding colour (`#rrggbb`).
    #[must_use]
    pub fn background(mut self, color: impl Into<String>) -> Self {
        self.background = Some(color.into());
        self
    }

    /// Sharpening amount (0 for none).
    #[must_use]
    pub fn sharpen(mut self, amount: u32) -> Self {
        self.sharpen = amount;
        self
    }

    /// Limits a model-level variant to these buckets.
    #[must_use]
    pub fn perform_on_buckets<I, S>(mut self, names: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.buckets = names.into_iter().map(Into::into).collect();
        self
    }

    /// Generates it on the queue.
    #[must_use]
    pub fn queued(mut self) -> Self {
        self.queued = Some(true);
        self
    }

    /// Generates it right away, even when `MEDIA_QUEUE_VARIANTS_BY_DEFAULT` is on.
    #[must_use]
    pub fn non_queued(mut self) -> Self {
        self.queued = Some(false);
        self
    }

    /// Stores it on `disk`.
    #[must_use]
    pub fn store_on_disk(mut self, disk: impl Into<String>) -> Self {
        self.disk = Some(disk.into());
        self
    }

    /// The buckets it is limited to (empty: all).
    pub fn buckets(&self) -> &[String] {
        &self.buckets
    }

    /// Whether it applies to `bucket`.
    pub fn applies_to_bucket(&self, bucket: &str) -> bool {
        self.buckets.is_empty() || self.buckets.iter().any(|name| name == bucket)
    }

    /// Whether it was marked queued (`Some(true)`), non-queued (`Some(false)`) or neither.
    pub fn is_queued(&self) -> Option<bool> {
        self.queued
    }

    /// The disk it is stored on, when set.
    pub fn disk(&self) -> Option<&str> {
        self.disk.as_deref()
    }

    /// The format it writes for a source with `source_extension`.
    pub fn output_format(&self, source_extension: &str) -> String {
        self.format.map_or_else(
            || inherited_format(source_extension),
            |format| format.as_str().to_owned(),
        )
    }

    /// The manipulations for `source_extension`, with the config's quality and background.
    pub fn manipulations(&self, source_extension: &str, quality: u8, background: &str) -> Manipulations {
        Manipulations {
            name: self.name.clone(),
            width: self.width,
            height: self.height,
            fit: self.fit,
            format: self.output_format(source_extension),
            quality: self.quality.unwrap_or(quality),
            background: self.background.clone().unwrap_or_else(|| background.to_owned()),
            sharpen: self.sharpen,
        }
    }
}

/// The format a variant without its own inherits: the source's, if a variant format, else `jpg`.
pub fn inherited_format(source_extension: &str) -> String {
    let extension = source_extension.to_ascii_lowercase();
    let extension = if extension == "jpeg" {
        "jpg".to_owned()
    } else {
        extension
    };
    if FORMATS.contains(&extension.as_str()) {
        extension
    } else {
        "jpg".to_owned()
    }
}

/// What the driver does for one variant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manipulations {
    /// The variant's name.
    pub name: String,
    /// Box width.
    pub width: Option<u32>,
    /// Box height.
    pub height: Option<u32>,
    /// Fit mode.
    pub fit: Fit,
    /// Output format.
    pub format: String,
    /// Quality, 1–100.
    pub quality: u8,
    /// Background colour.
    pub background: String,
    /// Sharpening.
    pub sharpen: u32,
}

/// Collects variant definitions.
#[derive(Debug, Clone, Default)]
pub struct VariantRegistrar {
    variants: Vec<Variant>,
}

impl VariantRegistrar {
    /// An empty registrar.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a variant (a later one with the same name replaces it).
    pub fn add(&mut self, variant: Variant) -> &mut Self {
        self.variants.retain(|existing| existing.name != variant.name);
        self.variants.push(variant);
        self
    }

    /// Every variant, in order.
    pub fn all(&self) -> &[Variant] {
        &self.variants
    }

    /// The variants that apply to `bucket`.
    pub fn for_bucket(&self, bucket: &str) -> Vec<Variant> {
        self.variants
            .iter()
            .filter(|variant| variant.applies_to_bucket(bucket))
            .cloned()
            .collect()
    }
}

/// The prefix of the responsive variants' names.
pub(crate) const RESPONSIVE_PREFIX: &str = "responsive-";

/// The responsive variant name of `width`: `responsive-{width}`, as the PHP twin stores it.
pub fn responsive_name(width: u32) -> String {
    format!("{RESPONSIVE_PREFIX}{width}")
}

/// The variants a bucket's media gets: the bucket's own, its responsive widths no wider than
/// the original, then the model-level ones for the bucket.
pub fn resolve(
    bucket: Option<&MediaBucket>,
    model_level: &VariantRegistrar,
    bucket_name: &str,
    media: Option<&Media>,
) -> Vec<Variant> {
    let mut definitions: Vec<Variant> = Vec::new();
    if let Some(bucket) = bucket {
        definitions.extend(bucket.variants().all().iter().cloned());
        if let Some(widths) = bucket.responsive_widths_inner() {
            let original = media.and_then(|media| media.width).filter(|width| *width > 0);
            for width in widths {
                if original.is_some_and(|original| i64::from(width) > original) {
                    continue;
                }
                let mut variant = Variant::new(responsive_name(width)).width(width).fit(Fit::Contain);
                if let Some(format) = bucket.responsive_format_inner() {
                    variant.format = Some(format);
                }
                definitions.push(variant);
            }
        }
    }
    definitions.extend(model_level.for_bucket(bucket_name));
    definitions
}

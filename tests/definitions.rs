//! Buckets, variants, value types and error messages, without an application.

use std::str::FromStr;

use media_library_for_rust_laravel::data::{
    AddMedia, FileSource, GeneratedVariant, IssueDirectUpload, MediaTarget, Placeholders, StorageUsage, Visibility,
};
use media_library_for_rust_laravel::support::{checksum, file_names, sniff};
use media_library_for_rust_laravel::{
    BucketRejection, ChecksumAlgorithm, Fit, Format, MediaBucket, MediaBuckets, MediaError, ModelRef, RemoteHeaders,
    Variant, VariantProblem, VariantRegistrar,
};

#[test]
fn fits_and_formats_parse_and_print() {
    for (text, fit) in [
        ("contain", Fit::Contain),
        ("cover", Fit::Cover),
        ("crop", Fit::Crop),
        ("fill", Fit::Fill),
        ("stretch", Fit::Stretch),
    ] {
        assert_eq!(Fit::from_str(text).ok(), Some(fit));
        assert_eq!(fit.to_string(), text);
    }
    assert!(matches!(
        Fit::from_str("squash"),
        Err(MediaError::InvalidVariant { .. })
    ));
    assert_eq!(Format::from_str("JPEG").ok(), Some(Format::Jpg));
    for format in [Format::Jpg, Format::Png, Format::Webp, Format::Avif, Format::Gif] {
        assert_eq!(Format::from_str(format.as_str()).ok(), Some(format));
        assert_eq!(format.to_string(), format.as_str());
    }
    assert!(matches!(
        Format::from_str("bmp"),
        Err(MediaError::InvalidVariant { .. })
    ));
    assert_eq!(Visibility::from_str("private").ok(), Some(Visibility::Private));
    assert_eq!(Visibility::Public.to_string(), "public");
    assert!(Visibility::from_str("secret").is_err());
}

#[test]
fn a_variant_carries_its_options() {
    let variant = Variant::new("card")
        .width(300)
        .height(200)
        .fit(Fit::Cover)
        .format(Format::Webp)
        .background("#000000")
        .sharpen(10)
        .perform_on_buckets(["gallery"])
        .queued()
        .store_on_disk("s3")
        .quality(60)
        .expect("in range");
    assert_eq!(variant.buckets(), ["gallery"]);
    assert!(variant.applies_to_bucket("gallery") && !variant.applies_to_bucket("avatar"));
    assert_eq!(variant.is_queued(), Some(true));
    assert_eq!(variant.clone().non_queued().is_queued(), Some(false));
    assert_eq!(variant.disk(), Some("s3"));
    let manipulations = variant.manipulations("png", 75, "#ffffff");
    assert_eq!(
        (manipulations.width, manipulations.height, manipulations.quality),
        (Some(300), Some(200), 60)
    );
    assert_eq!(
        (
            manipulations.format.as_str(),
            manipulations.background.as_str(),
            manipulations.sharpen
        ),
        ("webp", "#000000", 10)
    );
    assert!(matches!(
        Variant::new("x").quality(0),
        Err(MediaError::InvalidVariant {
            problem: VariantProblem::Quality { quality: 0 }
        })
    ));
    assert!(Variant::new("x").quality(101).is_err());

    let plain = Variant::new("plain");
    assert_eq!(plain.output_format("JPEG"), "jpg");
    assert_eq!(plain.output_format("tiff"), "jpg");
    assert_eq!(plain.output_format("gif"), "gif");
    assert!(plain.applies_to_bucket("anything"));

    let mut registrar = VariantRegistrar::new();
    registrar.add(plain).add(variant);
    assert_eq!(registrar.all().len(), 2);
    assert_eq!(registrar.for_bucket("avatar").len(), 1);
}

#[test]
fn a_bucket_carries_its_rules() {
    let bucket = MediaBucket::new("docs")
        .use_disk("s3")
        .storing_variants_on_disk("cdn")
        .accepts_mime_types(["application/pdf"])
        .max_file_size(100)
        .min_dimensions(10, 10)
        .max_dimensions(50, 50)
        .private()
        .use_fallback_url("https://example.com/none.png")
        .use_fallback_path("/srv/none.png")
        .responsive_widths(Some(vec![640, 320, 640]))
        .responsive_format(Format::Webp);
    assert_eq!(bucket.name(), "docs");
    assert_eq!((bucket.disk(), bucket.variants_disk()), (Some("s3"), Some("cdn")));
    assert_eq!(bucket.visibility(), Some(Visibility::Private));
    assert_eq!(bucket.clone().public().visibility(), Some(Visibility::Public));
    assert_eq!(
        bucket.clone().with_visibility(Visibility::Public).visibility(),
        Some(Visibility::Public)
    );
    assert_eq!(
        (bucket.fallback_url(), bucket.fallback_path()),
        (Some("https://example.com/none.png"), Some("/srv/none.png"))
    );
    assert_eq!(bucket.responsive_widths_list(), Some(vec![320, 640]));
    assert!(!bucket.is_single_file());
    assert_eq!(bucket.variants().all(), []);
    assert!(MediaBucket::fits_dimensions(
        Some((10, 10)),
        Some((50, 50)),
        Some(20),
        Some(20)
    ));
    assert!(!MediaBucket::fits_dimensions(Some((10, 10)), None, Some(5), Some(20)));
    assert!(!MediaBucket::fits_dimensions(None, Some((50, 50)), Some(60), Some(20)));
    assert!(!MediaBucket::fits_dimensions(Some((1, 1)), None, None, None));
    assert!(MediaBucket::fits_dimensions(None, None, None, None));

    let mut buckets = MediaBuckets::default();
    buckets.add(bucket).add(MediaBucket::new("any").accepts_any_mime_type());
    assert!(buckets.get("docs").is_some() && buckets.get("none").is_none());
    assert_eq!(buckets.all().count(), 2);
}

#[test]
fn errors_explain_themselves() {
    let rejections = [
        BucketRejection::MimeType {
            bucket: "a".into(),
            mime_type: "text/x".into(),
        },
        BucketRejection::TooLarge {
            bucket: "a".into(),
            size: 10,
            max_bytes: 5,
        },
        BucketRejection::Dimensions {
            bucket: "a".into(),
            actual: Some((1, 2)),
        },
        BucketRejection::Dimensions {
            bucket: "a".into(),
            actual: None,
        },
        BucketRejection::Checksum { bucket: "a".into() },
        BucketRejection::OwnerGone { bucket: "a".into() },
    ];
    for rejection in rejections {
        let message = MediaError::FileUnacceptableForBucket { rejection }.to_string();
        assert!(message.contains("[a]"), "{message}");
    }
    let problems = [
        VariantProblem::Unknown { name: "x".into() },
        VariantProblem::UnsupportedFormat {
            driver: "image".into(),
            format: "avif".into(),
        },
        VariantProblem::FitMode { mode: "x".into() },
        VariantProblem::Quality { quality: 0 },
        VariantProblem::NotRaster {
            mime_type: "application/pdf".into(),
        },
        VariantProblem::TooManyPixels {
            width: 1,
            height: 2,
            max_pixels: 1,
        },
        VariantProblem::Undecodable {
            reason: "broken".into(),
        },
    ];
    for problem in problems {
        assert_ne!(MediaError::InvalidVariant { problem }.to_string(), "");
    }
    let errors = [
        MediaError::DirectUploadNotFound,
        MediaError::DirectUploadExpired,
        MediaError::DirectUploadsDisabled,
        MediaError::DirectUploadActorMismatch,
        MediaError::MediaCannotBeStreamed,
        MediaError::InvalidBase64Data,
        MediaError::DiskDoesNotExist { disk: "x".into() },
        MediaError::DiskHasNoPublicUrl { disk: "x".into() },
        MediaError::TemporaryUrlNotSupported { disk: "x".into() },
        MediaError::TooManyPendingDirectUploads { limit: 2 },
        MediaError::ChecksumMismatch { uuid: "u".into() },
        MediaError::NotAdoptable { path: "p".into() },
        MediaError::VariantDriverUnavailable { reason: "r".into() },
        MediaError::FileDoesNotExist {
            path: "p".into(),
            disk: Some("d".into()),
        },
        MediaError::FileDoesNotExist {
            path: "p".into(),
            disk: None,
        },
    ];
    for error in errors {
        assert!(!error.to_string().is_empty(), "{error:?}");
    }
    let wrapped = MediaError::from(laravel::Error::msg("boom"));
    assert!(matches!(wrapped, MediaError::Framework(_)));
}

#[test]
fn value_types_hide_their_secrets() {
    let source = FileSource::Bytes {
        bytes: vec![1, 2, 3],
        name: Some("secret.bin".into()),
    };
    assert!(!format!("{source:?}").contains("1, 2, 3"));
    assert!(!format!("{:?}", FileSource::Base64("c2VjcmV0".into())).contains("c2VjcmV0"));
    assert!(format!("{:?}", FileSource::Url("https://user:pw@example.com/".into())).contains("example.com"));
    let headers = RemoteHeaders::new([("Authorization", "Bearer secret")]);
    assert!(!format!("{headers:?}").contains("secret"));
    assert_eq!(headers.headers().len(), 1);

    let add = AddMedia::from_url("https://example.com/a.png")
        .to(ModelRef::new("posts", 1))
        .to_bucket_on_disk("gallery", "s3")
        .using_name("A")
        .using_file_name("a.png")
        .storing_variants_on_disk("cdn")
        .with_visibility(Visibility::Private)
        .with_custom_properties(serde_json::json!({ "alt": "x" }))
        .with_property("credit", serde_json::json!("me"))
        .as_draft()
        .on_queue(true);
    assert_eq!(
        (add.bucket.as_str(), add.disk.as_deref(), add.variants_disk.as_deref()),
        ("gallery", Some("s3"), Some("cdn"))
    );
    assert_eq!(
        add.custom_properties
            .as_ref()
            .and_then(|props| props.get("credit").cloned()),
        Some(serde_json::json!("me"))
    );
    assert!(add.draft && add.queue == Some(true));

    let upload = IssueDirectUpload::new("a.pdf", 10)
        .to(ModelRef::new("posts", 1))
        .to_bucket("docs")
        .by(ModelRef::new("users", 2))
        .as_draft()
        .mime_type("application/pdf")
        .checksum("ab")
        .with_visibility(Visibility::Private)
        .using_name("A")
        .with_custom_properties(serde_json::json!({}));
    assert!(format!("{upload:?}").contains("a.pdf"));
    let target = MediaTarget::global().bucket("x").on_disk("s3");
    assert_eq!((target.bucket.as_str(), target.disk.as_deref()), ("x", Some("s3")));

    let usage = StorageUsage {
        original_bytes: 10,
        variant_bytes: 5,
        referenced_original_bytes: 30,
    };
    assert_eq!((usage.total_bytes(), usage.saved_bytes()), (15, 20));
    assert!(Placeholders::default().is_empty());
    let record = GeneratedVariant {
        file_name: "a.webp".into(),
        format: "webp".into(),
        disk: "public".into(),
        size: None,
    };
    assert_eq!(record.clone(), record);
}

#[test]
fn sniffing_checksums_and_extensions() {
    assert_eq!(sniff::mime_type(b"GIF89a\x01\x00"), "image/gif");
    assert_eq!(sniff::mime_type(b"RIFF\x00\x00\x00\x00WEBPVP8 "), "image/webp");
    assert_eq!(sniff::mime_type(b"%PDF-1.7"), "application/pdf");
    assert_eq!(sniff::mime_type(b"{\"a\": 1}"), "application/json");
    assert_eq!(
        sniff::mime_type(b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>"),
        "image/svg+xml"
    );
    assert_eq!(sniff::mime_type(b"plain words"), "text/plain");
    assert_eq!(sniff::mime_type(&[0, 159, 146, 150, 0, 1]), "application/octet-stream");
    assert_eq!(sniff::mime_type(b""), "application/x-empty");
    for algorithm in ChecksumAlgorithm::ALL {
        assert_eq!(
            checksum::digest(algorithm, b"x").len(),
            algorithm.digest_length(),
            "{}",
            algorithm.name()
        );
        assert_eq!(ChecksumAlgorithm::from_str(algorithm.name()).ok(), Some(algorithm));
    }
    assert!(ChecksumAlgorithm::from_str("sha3-256").is_err());
    assert!(file_names::extensions_for("image/jpeg").contains(&"jpg".to_owned()));
    assert_eq!(
        file_names::extensions_for("application/x-unknown-thing"),
        [] as [std::string::String; 0]
    );
}

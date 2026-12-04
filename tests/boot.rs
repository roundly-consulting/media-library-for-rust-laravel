//! A bad setting stops the application at boot, naming the variable.

mod common;

use media_library_for_rust_laravel::{ChecksumAlgorithm, DeduplicateScope, ImageDriverName, Limit, MediaConfig};

fn boot_with(name: &'static str, value: &'static str) {
    let _ = common::configure().with_envs([(name, value)]).create();
}

/// Boots an app with `name=value` and returns the boot error's message.
async fn refused(name: &'static str, value: &'static str) -> String {
    let app = common::configure().with_envs([(name, value)]).create();
    match app.boot().await {
        Ok(()) => panic!("{name}={value} booted"),
        Err(error) => error.to_string(),
    }
}

#[tokio::test]
async fn a_port_outside_the_range_stops_the_app() {
    let message = refused("MEDIA_REMOTE_ALLOWED_PORTS", "443,70000").await;
    assert!(message.contains("MEDIA_REMOTE_ALLOWED_PORTS"), "{message}");
}

#[tokio::test]
async fn a_bad_responsive_width_stops_the_app() {
    let message = refused("MEDIA_RESPONSIVE_WIDTHS", "320,wide").await;
    assert!(message.contains("MEDIA_RESPONSIVE_WIDTHS"), "{message}");
}

#[tokio::test]
async fn a_bad_private_host_range_stops_the_app() {
    let message = refused("MEDIA_REMOTE_ALLOWED_PRIVATE_HOSTS", "10.0.0.0/99").await;
    assert!(message.contains("MEDIA_REMOTE_ALLOWED_PRIVATE_HOSTS"), "{message}");
}

#[test]
#[should_panic(expected = "MEDIA_VARIANT_QUALITY")]
fn a_quality_out_of_range_stops_the_app() {
    boot_with("MEDIA_VARIANT_QUALITY", "0");
}

#[test]
#[should_panic(expected = "MEDIA_DEFAULT_VISIBILITY")]
fn an_unknown_visibility_stops_the_app() {
    boot_with("MEDIA_DEFAULT_VISIBILITY", "secret");
}

#[tokio::test]
async fn malformed_remote_headers_stop_the_app() {
    let message = refused("MEDIA_REMOTE_HEADERS", "not json").await;
    assert!(message.contains("MEDIA_REMOTE_HEADERS"), "{message}");
}

#[tokio::test]
async fn the_defaults_boot() {
    common::create().boot().await.expect("boots");
}

#[tokio::test]
async fn bad_directories_and_lists_stop_the_app() {
    for (name, value) in [
        ("MEDIA_DIRECT_UPLOADS_STAGING_PREFIX", "../up"),
        ("MEDIA_DIRECT_UPLOADS_ADOPTABLE_PREFIXES", "ok/, ../x"),
        ("MEDIA_REMOTE_HEADERS", r#"{"Host": "evil"}"#),
        ("MEDIA_REMOTE_HEADERS", r#"{"X-Count": 1}"#),
    ] {
        let message = refused(name, value).await;
        assert!(message.contains(name), "{name}: {message}");
        assert!(!message.contains("evil"), "{message}");
    }
}

#[test]
#[should_panic(expected = "MEDIA_MAX_FILE_SIZE")]
fn a_zero_cap_stops_the_app() {
    boot_with("MEDIA_MAX_FILE_SIZE", "0");
}

#[test]
#[should_panic(expected = "MEDIA_CHECKSUM_ALGORITHM")]
fn an_unknown_checksum_algorithm_stops_the_app() {
    boot_with("MEDIA_CHECKSUM_ALGORITHM", "sha3-256");
}

#[test]
#[should_panic(expected = "MEDIA_DEDUPLICATE_SCOPE")]
fn an_unknown_dedup_scope_stops_the_app() {
    boot_with("MEDIA_DEDUPLICATE_SCOPE", "planet");
}

#[test]
#[should_panic(expected = "MEDIA_IMAGE_DRIVER")]
fn an_unknown_image_driver_stops_the_app() {
    boot_with("MEDIA_IMAGE_DRIVER", "vips");
}

#[tokio::test]
async fn every_setting_reads_from_the_environment() {
    let app = common::configure()
        .with_envs([
            ("MEDIA_MAX_FILE_SIZE", "none"),
            ("MEDIA_MAX_IMAGE_PIXELS", "none"),
            ("MEDIA_IMAGE_DRIVER", "gd"),
            ("MEDIA_CHECKSUM_ALGORITHM", "sha512/256"),
            ("MEDIA_DEDUPLICATE_SCOPE", "path_prefix"),
            ("MEDIA_REMOTE_ALLOWED_PORTS", "443, 8443,443"),
            (
                "MEDIA_REMOTE_ALLOWED_PRIVATE_HOSTS",
                "[::1],[fd00::]/8,10.0.0.0/8,intranet.local",
            ),
            ("MEDIA_RESPONSIVE_WIDTHS", "640,320,640"),
            ("MEDIA_MIME_TYPES_STRICT", "true"),
            ("MEDIA_MIME_TYPES_DEFAULT", "Image/PNG, image/png,text/plain"),
            ("MEDIA_DIRECT_UPLOADS_STAGING_PREFIX", "/staging/"),
            ("MEDIA_DIRECT_UPLOADS_ADOPTABLE_PREFIXES", "/inbox/,drop"),
            ("MEDIA_REMOTE_HEADERS", r#"{"Authorization": "Bearer secret"}"#),
        ])
        .create();
    app.boot().await.expect("boots");
    let config = app.config().section::<MediaConfig>();
    assert_eq!(config.max_file_size.get(), None);
    assert_eq!(config.image_driver, ImageDriverName::Gd);
    assert_eq!(config.checksum_algorithm, ChecksumAlgorithm::Sha512_256);
    assert_eq!(config.deduplicate_scope, DeduplicateScope::PathPrefix);
    assert_eq!(config.allowed_ports(), Some(vec![443, 8443]));
    assert_eq!(
        config.allowed_private_hosts(),
        ["::1", "fd00::/8", "10.0.0.0/8", "intranet.local"]
    );
    assert_eq!(config.responsive_widths(), [640, 320]);
    assert_eq!(config.default_mime_types(), ["image/png", "text/plain"]);
    assert_eq!(config.staging_prefix(), "staging/");
    assert_eq!(config.adoptable_prefixes(), ["inbox/", "drop/"]);
    assert_eq!(
        config.remote_headers.headers().get("Authorization").map(String::as_str),
        Some("Bearer secret")
    );
    assert!(!format!("{:?}", config.remote_headers).contains("secret"));
    assert_eq!(Limit::of(5).get(), Some(5));
    assert_eq!(Limit::NONE.get(), None);
}

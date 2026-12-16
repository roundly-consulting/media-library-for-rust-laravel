//! The crate follows the package rules.

mod common;

use laravel::testing::prelude::*;

const DIR: &str = env!("CARGO_MANIFEST_DIR");

#[test]
fn runtime_dependencies_follow_the_policy() {
    testing_for_rust_laravel::deps::assert_runtime_deps_allowed(DIR, &["async-trait", "image", "simd-adler32", "sha3"]);
}

#[test]
fn the_manifest_keeps_the_package_rules() {
    testing_for_rust_laravel::manifest::assert_manifest_conforms(DIR);
}

#[test]
fn every_language_has_the_same_lines() {
    testing_for_rust_laravel::lang::assert_locales_match(DIR, &["en", "sk"]);
}

#[test]
fn the_manager_reaches_every_action() {
    testing_for_rust_laravel::api::assert_manager_reaches_every_action(DIR, 23);
}

#[laravel::test(app = common::create)]
async fn the_schema_matches_the_php_twin(_app: Application) -> laravel::Result<()> {
    // The golden is PHP's SQLite schema; the PostgreSQL leg proves the migrations run there.
    if !common::on_sqlite() {
        return Ok(());
    }
    testing_for_rust_laravel::schema::assert_matches_golden(
        DIR,
        "contract/schema.sqlite.json",
        &["media", "media_uploads"],
    )
    .await
}

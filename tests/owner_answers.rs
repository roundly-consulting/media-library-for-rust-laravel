//! Owner answers Q2 (SHA-3 checksums) and Q30 (the orphan sweep for files a rolled-back host
//! transaction left behind).

mod common;

use std::str::FromStr;

use common::{owner, png, post};
use laravel::storage;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use media_library_for_rust_laravel::data::{AddMedia, Integrity, OrphanSweep};
use media_library_for_rust_laravel::support::checksum;
use media_library_for_rust_laravel::{ChecksumAlgorithm, Media, MediaConfig, MediaError, media_library};

/// PHP's `hash($algorithm, …)` output (PHP 8.5), for the empty string and the pangram.
const PHP_SHA3: [(&str, &str, &str); 3] = [
    (
        "sha3-256",
        "a7ffc6f8bf1ed76651c14756a061d662f580ff4de43b49fa82d80a4b80f8434a",
        "69070dda01975c8c120c3aada1b282394e7f032fa9cf32f4cb2259a0897dfc04",
    ),
    (
        "sha3-384",
        "0c63a75b845e4f7d01107d852e4c2485c51a50aaaa94fc61995e71bbee983a2ac3713831264adb47fb6bd1e058d5f004",
        "7063465e08a93bce31cd89d2e3ca8f602498696e253592ed26f07bf7e703cf328581e1471a7ba7ab119b1a9ebdf8be41",
    ),
    (
        "sha3-512",
        "a69f73cca23a9ac5c8b567dc185a756e97c982164fe25859e0d1dcc1475c80a615b2123af1f5f94c11e3e9402c3ac558f500199d95b6d3e301758586281dcd26",
        "01dedd5de4ef14642445ba5f5b97c15e47b9ad931326e4b0727cd94cefc44fff23f07bf543139939b49128caf436dc1bdee54fcb24023a08d9403f9b4bf0d450",
    ),
];

#[test]
fn sha3_checksums_match_php() {
    for (name, empty, pangram) in PHP_SHA3 {
        let algorithm = ChecksumAlgorithm::from_str(name).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(algorithm.name(), name);
        assert_eq!(checksum::digest(algorithm, b""), empty, "{name}");
        assert_eq!(
            checksum::digest(algorithm, b"The quick brown fox jumps over the lazy dog"),
            pangram,
            "{name}"
        );
        assert_eq!(empty.len(), algorithm.digest_length(), "{name}");
    }
    assert_eq!(ChecksumAlgorithm::ALL.len(), 7, "PHP's seven algorithms");
}

fn sha3_app() -> Application {
    common::configure()
        .with_env("MEDIA_CHECKSUM_ALGORITHM", "sha3-256")
        .create()
}

#[laravel::test(app = sha3_app)]
async fn a_sha3_checksum_boots_records_and_verifies(app: Application) -> laravel::Result<()> {
    assert_eq!(
        app.config().section::<MediaConfig>().checksum_algorithm.name(),
        "sha3-256"
    );
    let disk = storage::fake("public")?;
    let post = post().await?;
    let bytes = png(6, 6);
    let media = media_library()
        .await?
        .add(AddMedia::from_bytes(bytes.clone(), "p.png").to(owner(&post)))
        .await?;
    let sha3 = ChecksumAlgorithm::from_str("sha3-256").expect("sha3-256");
    assert_eq!(media.checksum.as_deref(), Some(checksum::digest(sha3, &bytes).as_str()));
    assert_eq!(media_library().await?.verify(&media).await?, Integrity::Intact);
    disk.put(&media.original_path(), b"changed".to_vec()).await?;
    assert_eq!(media_library().await?.verify(&media).await?, Integrity::Mismatched);
    Ok(())
}

/// Adds a file inside a host transaction that then rolls back: the file stays, no row does.
async fn rolled_back_add(post: &common::Post) -> laravel::Result<String> {
    let mut stored = String::new();
    let rolled_back: laravel::Result<()> = laravel::db::transaction(async |_| {
        let media = media_library()
            .await?
            .add(AddMedia::from_bytes(png(6, 6), "lost.png").to(owner(post)))
            .await?;
        stored = media.original_path();
        Err(laravel::Error::msg("the host rolls back"))
    })
    .await;
    assert!(rolled_back.is_err());
    assert!(stored.ends_with("/lost.png"), "{stored}");
    Ok(stored)
}

#[laravel::test(app = common::create)]
async fn a_rolled_back_add_leaves_a_file_the_sweep_removes_once_old(app: Application) -> laravel::Result<()> {
    let disk = storage::fake("public")?;
    let post = post().await?;
    let kept = media_library()
        .await?
        .add(AddMedia::from_bytes(png(8, 8), "kept.png").to(owner(&post)))
        .await?;
    let orphan = rolled_back_add(&post).await?;
    disk.assert_exists(&orphan).await;
    // A stray file in a live media's own directory (a rolled-back replace) is an orphan too.
    let stray = format!("{}abc123/old.png", kept.directory());
    disk.put(&stray, b"old".to_vec()).await?;
    // Files outside `{uuid}/` directories are never the library's to sweep.
    disk.put("avatars/not-ours.png", b"host".to_vec()).await?;
    disk.put("1234/not-a-uuid.png", b"host".to_vec()).await?;

    let library = media_library().await?;
    // Young files are left alone (an add may still be inside an open transaction).
    let young = library.sweep_orphans(OrphanSweep::new()).await?;
    assert!(young.files.is_empty(), "{young:?}");
    disk.assert_exists(&orphan).await;

    app.travel(2.days());
    let dry = library.sweep_orphans(OrphanSweep::new().dry_run()).await?;
    let mut found: Vec<String> = dry.files.iter().map(|file| file.path.clone()).collect();
    found.sort();
    let mut expected = vec![orphan.clone(), stray.clone()];
    expected.sort();
    assert_eq!(found, expected);
    assert!(dry.files.iter().all(|file| file.disk == "public"));
    disk.assert_exists(&orphan).await;
    disk.assert_exists(&stray).await;

    app.command("media:clean --orphans --dry-run")
        .await
        .assert_successful()
        .assert_error_output_contains("Would remove 2 orphaned file(s)");
    disk.assert_exists(&orphan).await;

    app.command("media:clean --orphans")
        .await
        .assert_successful()
        .assert_error_output_contains("Removed 2 orphaned file(s)");
    disk.assert_missing(&orphan).await;
    disk.assert_missing(&stray).await;
    disk.assert_exists(&kept.original_path()).await;
    disk.assert_exists("avatars/not-ours.png").await;
    disk.assert_exists("1234/not-a-uuid.png").await;
    let directory = orphan.split('/').next().expect("the uuid directory");
    assert!(!disk.directory_exists(directory).await?, "the emptied directory goes");
    Ok(())
}

#[laravel::test(app = common::create)]
async fn the_sweep_keeps_shared_and_variant_files(app: Application) -> laravel::Result<()> {
    let disk = storage::fake("public")?;
    let post = post().await?;
    let media = media_library()
        .await?
        .add(
            AddMedia::from_bytes(png(20, 20), "g.png")
                .to(owner(&post))
                .to_bucket("gallery"),
        )
        .await?;
    // A row elsewhere points at a file in a directory whose own media is gone (a shared original).
    let shared = "0a0b0c0d-0000-4000-8000-000000000001/shared.png";
    disk.put(shared, b"shared".to_vec()).await?;
    Media::query()
        .filter(Media::id.eq(media.id))
        .update()
        .path(Some(shared.to_owned()))
        .await?;

    app.travel(2.days());
    let swept = media_library()
        .await?
        .sweep_orphans(OrphanSweep::new().older_than(60))
        .await?;
    let paths: Vec<&str> = swept.files.iter().map(|file| file.path.as_str()).collect();
    assert!(!paths.contains(&shared), "{paths:?}");
    // The media's variants are the variant pass's business, never the orphan sweep's.
    assert!(!paths.iter().any(|path| path.contains("/variants/")), "{paths:?}");
    // Its old canonical original is no longer referenced: that one goes.
    assert_eq!(paths, [format!("{}g.png", media.directory()).as_str()]);
    disk.assert_exists(shared).await;
    for (name, _) in media.generated_variant_records() {
        disk.assert_exists(&media.variant_path(&name).expect("a variant")).await;
    }
    Ok(())
}

#[laravel::test(app = common::create)]
async fn an_unknown_disk_is_refused(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let refused = media_library()
        .await?
        .sweep_orphans(OrphanSweep::new().on_disks(["nowhere"]))
        .await;
    assert!(
        matches!(refused, Err(MediaError::DiskDoesNotExist { ref disk }) if disk == "nowhere"),
        "{refused:?}"
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn the_fake_records_a_sweep_and_deletes_nothing(app: Application) -> laravel::Result<()> {
    use std::sync::Arc;

    use media_library_for_rust_laravel::{MediaLibraryApi, MediaLibraryFake, Recorded};

    let disk = storage::fake("public")?;
    let post = post().await?;
    let orphan = rolled_back_add(&post).await?;
    let fake = Arc::new(MediaLibraryFake::default());
    app.swap_as(fake.clone() as Arc<dyn MediaLibraryApi>);
    app.travel(2.days());

    let swept = media_library()
        .await?
        .sweep_orphans(OrphanSweep::new().dry_run())
        .await?;
    assert!(swept.files.is_empty() && swept.dry_run);
    app.command("media:clean --orphans --older-than=0")
        .await
        .assert_successful();
    fake.assert_recorded(|call| matches!(call, Recorded::OrphansSwept { dry_run: true }));
    fake.assert_recorded(|call| matches!(call, Recorded::OrphansSwept { dry_run: false }));
    disk.assert_exists(&orphan).await;
    let refused = media_library()
        .await?
        .sweep_orphans(OrphanSweep::new().on_disks(["nowhere"]))
        .await;
    assert!(
        matches!(refused, Err(MediaError::DiskDoesNotExist { .. })),
        "{refused:?}"
    );
    Ok(())
}

#[laravel::test(app = common::create)]
async fn the_command_sweeps_only_the_disks_named(app: Application) -> laravel::Result<()> {
    let disk = storage::fake("public")?;
    let post = post().await?;
    let orphan = rolled_back_add(&post).await?;
    app.travel(2.days());
    app.command("media:clean --orphans --disk=local")
        .await
        .assert_successful()
        .assert_error_output_contains("Removed 0 orphaned file(s)");
    disk.assert_exists(&orphan).await;
    app.command("media:clean --orphans --disk=public,local --dry-run")
        .await
        .assert_successful()
        .assert_output_contains(&format!("public:{orphan}"))
        .assert_error_output_contains("Would remove 1 orphaned file(s)");
    disk.assert_exists(&orphan).await;
    Ok(())
}

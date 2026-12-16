//! Direct uploads: issue a ticket, the client puts the file, the app adopts it.

mod common;

use common::{owner, pdf, png, post};
use laravel::storage;
use laravel::testing::prelude::*;
use media_library_for_rust_laravel::data::{AddMedia, Adoption, DirectUploadMethod, IssueDirectUpload};
use media_library_for_rust_laravel::{MediaError, media_library};

fn create() -> Application {
    common::configure()
        .with_envs([
            ("MEDIA_DIRECT_UPLOADS_ENABLED", "true"),
            ("MEDIA_DIRECT_UPLOADS_MAX_PENDING_PER_OWNER", "2"),
            ("MEDIA_DIRECT_UPLOADS_ADOPTABLE_PREFIXES", "incoming/"),
        ])
        .create()
}

#[laravel::test(app = common::create)]
async fn direct_uploads_are_off_by_default(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let refused = media_library()
        .await?
        .issue_upload(IssueDirectUpload::new("a.pdf", 10))
        .await;
    assert!(matches!(refused, Err(MediaError::DirectUploadsDisabled)), "{refused:?}");
    Ok(())
}

#[laravel::test(app = create)]
async fn an_uploaded_file_is_adopted_once(_app: Application) -> laravel::Result<()> {
    let disk = storage::fake("public")?;
    let post = post().await?;
    let library = media_library().await?;

    let ticket = library
        .issue_upload(
            IssueDirectUpload::new("report.pdf", 64)
                .to(owner(&post))
                .to_bucket("docs"),
        )
        .await?;
    assert_eq!(ticket.method, DirectUploadMethod::Put);
    assert_ne!(ticket.token, "");
    assert!(!format!("{ticket:?}").contains(&ticket.token));
    let wire = serde_json::to_value(&ticket)?;
    assert!(wire.get("token").is_none(), "{wire}");
    testing_for_rust_laravel::json::assert_no_class_names(&wire);

    let early = library.adopt_upload(&ticket.token, Adoption::default()).await;
    assert!(early.is_err(), "{early:?}");

    disk.put(&ticket.key, pdf()).await?;
    let media = library.adopt_upload(&ticket.token, Adoption::default()).await?;
    assert_eq!(media.uuid.to_string(), ticket.media_uuid);
    assert_eq!(media.bucket_name, "docs");
    assert_eq!(media.mime_type.as_deref(), Some("application/pdf"));
    disk.assert_exists(&media.original_path()).await;
    testing_for_rust_laravel::json::assert_no_class_names(&serde_json::to_value(&media)?);

    let again = library.adopt_upload(&ticket.token, Adoption::default()).await?;
    assert_eq!(again.id, media.id);
    let wrong = library.adopt_upload("nope.nope", Adoption::default()).await;
    assert!(matches!(wrong, Err(MediaError::DirectUploadNotFound)), "{wrong:?}");
    Ok(())
}

#[laravel::test(app = create)]
async fn an_upload_for_another_target_is_refused(_app: Application) -> laravel::Result<()> {
    let disk = storage::fake("public")?;
    let post = post().await?;
    let library = media_library().await?;
    let ticket = library
        .issue_upload(
            IssueDirectUpload::new("report.pdf", 64)
                .to(owner(&post))
                .to_bucket("docs"),
        )
        .await?;
    disk.put(&ticket.key, pdf()).await?;

    let adoption = Adoption {
        expected_bucket: Some("gallery".to_owned()),
        ..Adoption::default()
    };
    let refused = library.adopt_upload(&ticket.token, adoption).await;
    assert!(
        matches!(refused, Err(MediaError::DirectUploadTargetMismatch { .. })),
        "{refused:?}"
    );
    Ok(())
}

#[laravel::test(app = create)]
async fn a_bigger_upload_than_declared_is_refused(_app: Application) -> laravel::Result<()> {
    let disk = storage::fake("public")?;
    let library = media_library().await?;
    let ticket = library.issue_upload(IssueDirectUpload::new("a.png", 16)).await?;
    disk.put(&ticket.key, png(30, 30)).await?;

    let refused = library.adopt_upload(&ticket.token, Adoption::default()).await;
    assert!(
        matches!(refused, Err(MediaError::FileUnacceptableForBucket { .. })),
        "{refused:?}"
    );
    disk.assert_missing(&ticket.key).await;
    Ok(())
}

#[laravel::test(app = create)]
async fn pending_uploads_are_capped_per_owner(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let post = post().await?;
    let library = media_library().await?;
    for _ in 0..2 {
        library
            .issue_upload(IssueDirectUpload::new("a.pdf", 10).to(owner(&post)))
            .await?;
    }
    let refused = library
        .issue_upload(IssueDirectUpload::new("a.pdf", 10).to(owner(&post)))
        .await;
    assert!(
        matches!(refused, Err(MediaError::TooManyPendingDirectUploads { limit: 2 })),
        "{refused:?}"
    );
    Ok(())
}

#[laravel::test(app = create)]
async fn an_aborted_upload_is_gone(_app: Application) -> laravel::Result<()> {
    let disk = storage::fake("public")?;
    let library = media_library().await?;
    let ticket = library.issue_upload(IssueDirectUpload::new("a.pdf", 10)).await?;
    disk.put(&ticket.key, pdf()).await?;

    library.abort_upload(&ticket.token).await?;

    disk.assert_missing(&ticket.key).await;
    let refused = library.adopt_upload(&ticket.token, Adoption::default()).await;
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(library.prune_uploads().await?, 0);
    Ok(())
}

#[laravel::test(app = create)]
async fn a_file_under_an_adoptable_prefix_is_adopted(_app: Application) -> laravel::Result<()> {
    let disk = storage::fake("public")?;
    let library = media_library().await?;
    disk.put("incoming/scan.pdf", pdf()).await?;
    disk.put("private/keys.pdf", pdf()).await?;

    let media = library
        .adopt_from_disk(AddMedia::from_disk("public", "incoming/scan.pdf"))
        .await?;
    assert_eq!(media.file_name, "scan.pdf");
    disk.assert_missing("incoming/scan.pdf").await;

    let refused = library
        .adopt_from_disk(AddMedia::from_disk("public", "private/keys.pdf"))
        .await;
    assert!(matches!(refused, Err(MediaError::NotAdoptable { .. })), "{refused:?}");
    Ok(())
}

#[laravel::test(app = create)]
async fn a_ticket_checks_its_actor_owner_and_checksum(_app: Application) -> laravel::Result<()> {
    let disk = storage::fake("public")?;
    let (post, other) = (post().await?, post().await?);
    let library = media_library().await?;
    let actor = media_library_for_rust_laravel::ModelRef::new("users", 7);
    let ticket = library
        .issue_upload(
            IssueDirectUpload::new("report.pdf", 64)
                .to(owner(&post))
                .to_bucket("docs")
                .by(actor.clone())
                .checksum("00")
                .using_name("Report")
                .with_custom_properties(serde_json::json!({ "source": "app" })),
        )
        .await?;
    disk.put(&ticket.key, pdf()).await?;

    let stranger = Adoption {
        actor: Some(media_library_for_rust_laravel::ModelRef::new("users", 8)),
        ..Adoption::default()
    };
    let refused = library.adopt_upload(&ticket.token, stranger).await;
    assert!(
        matches!(refused, Err(MediaError::DirectUploadActorMismatch)),
        "{refused:?}"
    );
    let elsewhere = Adoption {
        actor: Some(actor.clone()),
        expected_owner: Some(owner(&other)),
        ..Adoption::default()
    };
    let refused = library.adopt_upload(&ticket.token, elsewhere).await;
    assert!(
        matches!(refused, Err(MediaError::DirectUploadTargetMismatch { .. })),
        "{refused:?}"
    );
    let mine = Adoption {
        actor: Some(actor),
        expected_owner: Some(owner(&post)),
        expected_bucket: Some("docs".into()),
    };
    let refused = library.adopt_upload(&ticket.token, mine.clone()).await;
    assert!(
        matches!(refused, Err(MediaError::FileUnacceptableForBucket { .. })),
        "{refused:?}"
    );
    let rejected = library.adopt_upload(&ticket.token, mine).await;
    assert!(rejected.is_err(), "{rejected:?}");
    Ok(())
}

#[laravel::test(app = create)]
async fn a_draft_ticket_adopts_into_a_draft_with_its_options(_app: Application) -> laravel::Result<()> {
    let disk = storage::fake("public")?;
    let library = media_library().await?;
    let bytes = pdf();
    let sum = media_library_for_rust_laravel::support::checksum::digest(
        media_library_for_rust_laravel::ChecksumAlgorithm::Sha256,
        &bytes,
    );
    let ticket = library
        .issue_upload(
            IssueDirectUpload::new("report.pdf", 64)
                .as_draft()
                .mime_type("application/pdf")
                .checksum(sum)
                .using_name("Quarterly")
                .with_visibility(media_library_for_rust_laravel::data::Visibility::Private)
                .with_custom_properties(serde_json::json!({ "source": "app" })),
        )
        .await?;
    disk.put(&ticket.key, bytes).await?;

    let media = library.adopt_upload(&ticket.token, Adoption::default()).await?;

    assert!(media.is_draft() && media.is_private());
    assert_eq!(media.name, "Quarterly");
    assert_eq!(media.custom_property("source"), Some(serde_json::json!("app")));
    Ok(())
}

#[laravel::test(app = create)]
async fn expired_tickets_and_stale_objects_are_pruned(_app: Application) -> laravel::Result<()> {
    let disk = storage::fake("public")?;
    let library = media_library().await?;
    let ticket = library.issue_upload(IssueDirectUpload::new("a.pdf", 64)).await?;
    disk.put(&ticket.key, pdf()).await?;
    media_library_for_rust_laravel::MediaUpload::query()
        .update()
        .expires_at(laravel::time::Timestamp::UNIX_EPOCH)
        .await?;

    let expired = library.adopt_upload(&ticket.token, Adoption::default()).await;
    assert!(matches!(expired, Err(MediaError::DirectUploadExpired)), "{expired:?}");
    assert!(library.prune_uploads().await? >= 1);
    disk.assert_missing(&ticket.key).await;
    let too_big = library.issue_upload(IssueDirectUpload::new("a.pdf", u64::MAX)).await;
    assert!(
        matches!(too_big, Err(MediaError::FileUnacceptableForBucket { .. })),
        "{too_big:?}"
    );
    let not_a_disk = library.adopt_from_disk(AddMedia::from_string("x")).await;
    assert!(
        matches!(not_a_disk, Err(MediaError::NotAdoptable { .. })),
        "{not_a_disk:?}"
    );
    let climbing = library
        .adopt_from_disk(AddMedia::from_disk("public", "incoming/../secret.pdf"))
        .await;
    assert!(matches!(climbing, Err(MediaError::NotAdoptable { .. })), "{climbing:?}");
    Ok(())
}

// Q28: tickets are keyed lower case, as PHP's `HasUlids` stores them, so a ticket either twin
// issued is found by its token in the other.
#[laravel::test(app = create)]
async fn upload_tickets_are_keyed_by_lower_case_ulids(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let library = media_library().await?;
    let ticket = library.issue_upload(IssueDirectUpload::new("a.pdf", 64)).await?;
    let (id, _) = ticket.token.split_once('.').expect("a {ulid}.{secret} token");

    let rows = laravel::db::default_connection()?
        .query(laravel::db::AssertSqlSafe("select id from media_uploads"))
        .select()
        .await?;
    let stored: String = rows[0].try_get("id")?;
    assert_eq!(stored, id);
    assert_eq!(stored, stored.to_ascii_lowercase());
    assert!(ticket.key.ends_with(&stored), "{}", ticket.key);
    let upload = media_library_for_rust_laravel::MediaUpload::query()
        .first()
        .await?
        .expect("the ticket");
    assert_eq!(upload.id.to_string(), stored);
    Ok(())
}

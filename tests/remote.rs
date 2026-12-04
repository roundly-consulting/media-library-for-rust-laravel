//! Remote URLs: fetching through the guard, redirects, caps and the validation rule.

mod common;

use common::png;
use laravel::storage;
use laravel::testing::prelude::*;
use laravel::validation::{Validate, ValidationError};
use media_library_for_rust_laravel::data::AddMedia;
use media_library_for_rust_laravel::remote::fetch::FetchOptions;
use media_library_for_rust_laravel::{MediaError, RemoteFetchReason, SafeRemoteUrl, media_library};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// A one-file HTTP server on 127.0.0.1: `/photo.png`, `/hop` (302 to the photo), `/loop` (302 to
/// itself), `/inward` (302 to a private address), anything else 404.
async fn serve() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
    let port = listener.local_addr().expect("has an address").port();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buffer = vec![0_u8; 4096];
                let read = socket.read(&mut buffer).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buffer[..read]).to_string();
                let path = request.split_whitespace().nth(1).unwrap_or("/").to_owned();
                let (head, body): (String, Vec<u8>) = match path.as_str() {
                    "/photo.png" => ("200 OK\r\nContent-Type: image/png".to_owned(), png(5, 4)),
                    "/hop" => (
                        format!("302 Found\r\nLocation: http://127.0.0.1:{port}/photo.png"),
                        Vec::new(),
                    ),
                    "/loop" => ("302 Found\r\nLocation: /loop".to_owned(), Vec::new()),
                    "/inward" => ("302 Found\r\nLocation: http://10.0.0.1/".to_owned(), Vec::new()),
                    "/busy" => ("503 Service Unavailable\r\nRetry-After: 30".to_owned(), Vec::new()),
                    "/later" => (
                        "429 Too Many Requests\r\nRetry-After: Wed, 21 Oct 2015 07:28:00 GMT".to_owned(),
                        Vec::new(),
                    ),
                    "/gone" => ("410 Gone".to_owned(), Vec::new()),
                    "/echo" => (
                        "200 OK\r\nContent-Type: text/plain\r\nX-Multi: a\r\nX-Multi: b".to_owned(),
                        request.clone().into_bytes(),
                    ),
                    "/slow" => {
                        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                        ("200 OK".to_owned(), b"late".to_vec())
                    }
                    _ => ("404 Not Found".to_owned(), b"missing".to_vec()),
                };
                let response = format!(
                    "HTTP/1.1 {head}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.write_all(&body).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    port
}

fn allowing_loopback() -> Application {
    common::configure()
        .with_envs([("MEDIA_REMOTE_ALLOWED_PRIVATE_HOSTS", "127.0.0.1")])
        .create()
}

fn reason(result: Result<impl std::fmt::Debug, MediaError>) -> RemoteFetchReason {
    match result {
        Err(MediaError::Remote(failed)) => failed.reason(),
        other => panic!("expected a remote failure, got {other:?}"),
    }
}

#[laravel::test(app = common::create)]
async fn a_private_address_is_never_fetched(_app: Application) -> laravel::Result<()> {
    let port = serve().await;
    let library = media_library().await?;

    let refused = library
        .fetch_url(&format!("http://127.0.0.1:{port}/photo.png"), FetchOptions::new())
        .await;

    assert_eq!(reason(refused), RemoteFetchReason::Blocked);
    Ok(())
}

#[laravel::test(app = allowing_loopback)]
async fn a_remote_file_is_added_after_redirects(_app: Application) -> laravel::Result<()> {
    storage::fake("public")?;
    let port = serve().await;
    let library = media_library().await?;

    let media = library
        .add(AddMedia::from_url(format!("http://127.0.0.1:{port}/hop")))
        .await?;
    assert_eq!(media.mime_type.as_deref(), Some("image/png"));
    assert_eq!((media.width, media.height), (Some(5), Some(4)));

    let response = library
        .fetch_url(&format!("http://127.0.0.1:{port}/photo.png"), FetchOptions::new())
        .await?;
    assert_eq!(response.status, 200);
    assert_eq!(response.content_type.as_deref(), Some("image/png"));
    Ok(())
}

#[laravel::test(app = allowing_loopback)]
async fn failures_carry_their_reason(_app: Application) -> laravel::Result<()> {
    let port = serve().await;
    let library = media_library().await?;
    let url = |path: &str| format!("http://127.0.0.1:{port}{path}");

    let missing = library.fetch_url(&url("/missing"), FetchOptions::new()).await;
    match &missing {
        Err(MediaError::Remote(failed)) => assert_eq!(failed.status(), Some(404)),
        other => panic!("{other:?}"),
    }
    assert_eq!(reason(missing), RemoteFetchReason::Status);
    assert_eq!(
        reason(library.fetch_url(&url("/loop"), FetchOptions::new()).await),
        RemoteFetchReason::TooManyRedirects
    );
    assert_eq!(
        reason(library.fetch_url(&url("/inward"), FetchOptions::new()).await),
        RemoteFetchReason::Blocked
    );
    assert_eq!(
        reason(
            library
                .fetch_url(&url("/photo.png"), FetchOptions::new().max_bytes(10))
                .await
        ),
        RemoteFetchReason::TooLarge
    );
    Ok(())
}

#[derive(laravel::validation::Validate)]
struct Source {
    #[validate(required, SafeRemoteUrl)]
    url: String,
}

async fn messages(url: &str) -> Vec<String> {
    match (Source { url: url.to_owned() }).validate().await {
        Ok(()) => Vec::new(),
        Err(ValidationError::Invalid(errors)) => errors.errors().values().flatten().cloned().collect(),
        Err(ValidationError::Failed(error)) => panic!("{error}"),
    }
}

#[laravel::test(app = common::create)]
async fn the_rule_refuses_every_bad_url_with_one_message(_app: Application) -> laravel::Result<()> {
    let line = "The url field must be a public http or https URL that can be reached.";
    assert_eq!(messages("http://10.0.0.1/").await, [line]);
    assert_eq!(messages("ftp://example.com/").await, [line]);
    assert_eq!(messages("http://user:secret@example.com/").await, [line]);
    assert_eq!(messages("http://93.184.216.34/").await, [] as [std::string::String; 0]);
    Ok(())
}

fn with_headers() -> Application {
    common::configure()
        .with_envs([
            ("MEDIA_REMOTE_ALLOWED_PRIVATE_HOSTS", "127.0.0.1"),
            ("MEDIA_REMOTE_HEADERS", r#"{"X-Token": "secret"}"#),
            ("MEDIA_REMOTE_TIMEOUT", "1"),
        ])
        .create()
}

#[laravel::test(app = with_headers)]
async fn options_headers_and_failures_over_the_wire(_app: Application) -> laravel::Result<()> {
    let port = serve().await;
    let library = media_library().await?;
    let url = |path: &str| format!("http://127.0.0.1:{port}{path}");

    let echoed = library
        .fetch_url(&url("/echo"), FetchOptions::new().accept("text/plain\n"))
        .await?;
    let request = String::from_utf8_lossy(&echoed.body).to_ascii_lowercase();
    assert!(
        request.contains("x-token: secret") && request.contains("accept: text/plain"),
        "{request}"
    );
    assert!(
        echoed
            .headers
            .iter()
            .any(|(name, values)| name == "x-multi" && values.len() == 2)
    );

    let busy = library.fetch_url(&url("/busy"), FetchOptions::new()).await;
    match busy {
        Err(MediaError::Remote(failed)) => {
            assert!(failed.retryable());
            assert_eq!(failed.retry_after(), Some(30));
        }
        other => panic!("{other:?}"),
    }
    match library.fetch_url(&url("/later"), FetchOptions::new()).await {
        Err(MediaError::Remote(failed)) => assert_eq!(failed.retry_after(), Some(0)),
        other => panic!("{other:?}"),
    }
    match library.fetch_url(&url("/gone"), FetchOptions::new()).await {
        Err(MediaError::Remote(failed)) => assert!(!failed.retryable() && failed.status() == Some(410)),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        reason(
            library
                .fetch_url(&url("/hop"), FetchOptions::new().max_redirects(0))
                .await
        ),
        RemoteFetchReason::TooManyRedirects
    );
    assert_eq!(
        reason(
            library
                .fetch_url(
                    &url("/slow"),
                    FetchOptions::new().timeout(std::time::Duration::from_secs(1))
                )
                .await
        ),
        RemoteFetchReason::Timeout
    );
    let closed = TcpListener::bind("127.0.0.1:0").await?.local_addr()?.port();
    assert_eq!(
        reason(
            library
                .fetch_url(&format!("http://127.0.0.1:{closed}/"), FetchOptions::new())
                .await
        ),
        RemoteFetchReason::Connection
    );
    let added = library.add(AddMedia::from_url(url("/gone"))).await;
    assert!(added.is_err());
    Ok(())
}

fn unguarded() -> Application {
    common::configure()
        .with_envs([("MEDIA_REMOTE_BLOCK_PRIVATE_NETWORKS", "false")])
        .create()
}

#[laravel::test(app = unguarded)]
async fn the_guard_can_be_switched_off(_app: Application) -> laravel::Result<()> {
    let port = serve().await;
    let library = media_library().await?;

    let fetched = library
        .fetch_url(&format!("http://127.0.0.1:{port}/photo.png"), FetchOptions::new())
        .await?;
    assert_eq!(fetched.status, 200);
    assert_eq!(
        reason(library.fetch_url("ftp://127.0.0.1/", FetchOptions::new()).await),
        RemoteFetchReason::Scheme
    );
    Ok(())
}

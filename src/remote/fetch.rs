//! Fetching a remote URL safely: every hop vetted, the connection pinned to the vetted addresses,
//! redirects followed by hand, a byte cap and one time budget. The PHP twin's `RemoteFileFetcher`.

use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use laravel::http::client::{self, reqwest};

use crate::config::MediaConfig;
use crate::error::{MediaError, RemoteFetchFailed};
use crate::remote::guard::{self, GuardSettings};
use crate::remote::redirect;

/// Options for one [`fetch_url`](crate::MediaLibraryApi::fetch_url); unset values come from the config.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FetchOptions {
    /// The byte cap (`MEDIA_REMOTE_FETCH_MAX_BYTES`).
    pub max_bytes: Option<u64>,
    /// The time budget (`MEDIA_REMOTE_TIMEOUT`).
    pub timeout: Option<Duration>,
    /// Redirects followed (`MEDIA_REMOTE_MAX_REDIRECTS`).
    pub max_redirects: Option<u64>,
    /// The `Accept` header.
    pub accept: Option<String>,
}

impl FetchOptions {
    /// Options with every value from the config.
    pub fn new() -> Self {
        Self::default()
    }

    /// Caps the body at `max_bytes` (at least 1).
    #[must_use]
    pub fn max_bytes(mut self, max_bytes: u64) -> Self {
        self.max_bytes = Some(max_bytes.max(1));
        self
    }

    /// Sets the time budget (at least a second).
    #[must_use]
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout.max(Duration::from_secs(1)));
        self
    }

    /// Follows at most `max_redirects` redirects.
    #[must_use]
    pub fn max_redirects(mut self, max_redirects: u64) -> Self {
        self.max_redirects = Some(max_redirects);
        self
    }

    /// Sends `Accept: <accept>`. Control characters are dropped.
    #[must_use]
    pub fn accept(mut self, accept: &str) -> Self {
        let accept: String = accept.chars().filter(|character| !character.is_control()).collect();
        if !accept.trim().is_empty() {
            self.accept = Some(accept);
        }
        self
    }
}

/// A fetched remote file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteResponse {
    /// The body.
    pub body: Vec<u8>,
    /// The HTTP status.
    pub status: u16,
    /// The `Content-Type` header.
    pub content_type: Option<String>,
    /// The final URL, after redirects.
    pub url: String,
    /// The response headers, name → values.
    pub headers: Vec<(String, Vec<String>)>,
}

/// Fetches `url` into memory.
///
/// # Errors
///
/// A [`RemoteFetchFailed`] for a refused URL, a failed transfer, an error status or a body over
/// the cap.
pub async fn fetch(
    config: &MediaConfig,
    url: &str,
    options: &FetchOptions,
) -> Result<RemoteResponse, RemoteFetchFailed> {
    let max_bytes = options
        .max_bytes
        .unwrap_or_else(|| u64::try_from(config.remote_fetch_max_bytes.get()).unwrap_or(u64::MAX));
    let max_redirects = options
        .max_redirects
        .unwrap_or_else(|| u64::try_from(config.remote_max_redirects.get()).unwrap_or(0));
    let timeout = options.timeout.unwrap_or_else(|| config_timeout(config));
    let fetched = follow(
        config,
        url,
        Some(max_bytes),
        max_redirects,
        timeout,
        options.accept.as_deref(),
        true,
    )
    .await?;
    if !(200..300).contains(&fetched.status) {
        return Err(failed_status(&fetched.url, fetched.status, &fetched.headers));
    }
    Ok(RemoteResponse {
        content_type: header(&fetched.headers, "content-type").filter(|value| !value.is_empty()),
        body: fetched.body,
        status: fetched.status,
        url: fetched.url,
        headers: fetched.headers,
    })
}

/// Downloads `url` for `add_from_url`: an unresolvable host counts as refused, and a body over
/// `max_bytes` fails.
///
/// # Errors
///
/// A refused or failed fetch, or a non-2xx answer (`FileDoesNotExist`).
pub(crate) async fn download(config: &MediaConfig, url: &str, max_bytes: Option<u64>) -> Result<Vec<u8>, MediaError> {
    let max_redirects = u64::try_from(config.remote_max_redirects.get()).unwrap_or(0);
    let fetched = follow(
        config,
        url,
        max_bytes,
        max_redirects,
        config_timeout(config),
        None,
        false,
    )
    .await?;
    if !(200..300).contains(&fetched.status) {
        return Err(MediaError::FileDoesNotExist {
            path: url.to_owned(),
            disk: None,
        });
    }
    Ok(fetched.body)
}

fn config_timeout(config: &MediaConfig) -> Duration {
    Duration::from_secs(u64::try_from(config.remote_timeout.get()).unwrap_or(30))
}

struct Fetched {
    status: u16,
    headers: Vec<(String, Vec<String>)>,
    body: Vec<u8>,
    url: String,
}

struct Hop {
    url: String,
    origin: String,
    pins: Vec<SocketAddr>,
    host: String,
}

#[allow(clippy::too_many_lines)] // one loop, as in the PHP twin
async fn follow(
    config: &MediaConfig,
    url: &str,
    max_bytes: Option<u64>,
    max_redirects: u64,
    timeout: Duration,
    accept: Option<&str>,
    strict: bool,
) -> Result<Fetched, RemoteFetchFailed> {
    let settings = GuardSettings::from_config(config);
    let headers = config.remote_headers.headers().clone();
    let forward = config.remote_forward_headers_on_redirect;
    // A budget too large for the clock is no budget: `Instant + Duration` would panic.
    let deadline = Instant::now().checked_add(timeout);
    let mut origin: Option<String> = None;
    let mut url = url.to_owned();
    let mut redirects = 0;
    loop {
        let hop = if config.remote_block_private_networks {
            vet_hop(&url, &settings, strict).await?
        } else {
            unguarded_hop(&url)?
        };
        let first_origin = origin.get_or_insert_with(|| hop.origin.clone()).clone();
        let remaining = deadline.map_or(timeout, |deadline| deadline.saturating_duration_since(Instant::now()));
        if remaining < Duration::from_millis(1) {
            return Err(RemoteFetchFailed::timed_out(&hop.url, timeout.as_secs_f64()));
        }
        let mut request = client::get(&hop.url).timeout(remaining);
        if !headers.is_empty() && (forward || hop.origin == first_origin) {
            for (name, value) in &headers {
                request = request.header(name, value);
            }
        }
        if let Some(accept) = accept {
            request = request.header("Accept", accept);
        }
        let pins = hop.pins.clone();
        let host = hop.host.clone();
        request = request.configure_transport(move |transport: reqwest::ClientBuilder| {
            let transport = transport.redirect(reqwest::redirect::Policy::none()).no_proxy();
            if pins.is_empty() {
                transport
            } else {
                transport.resolve_to_addrs(&host, &pins)
            }
        });
        let response = request
            .stream()
            .await
            .map_err(|error| transport_failure(&hop.url, &error, timeout))?;
        let status = response.status().as_u16();
        let response_headers = collect_headers(response.headers());
        let location = if redirect::STATUSES.contains(&status) {
            header(&response_headers, "location").map_or_default(|value| value.trim().to_owned())
        } else {
            String::new()
        };
        if location.is_empty() {
            let body = if (200..300).contains(&status) {
                read_capped(response, &hop.url, max_bytes, timeout, deadline).await?
            } else {
                Vec::new()
            };
            return Ok(Fetched {
                status,
                headers: response_headers,
                body,
                url: hop.url,
            });
        }
        if redirects >= max_redirects {
            return Err(RemoteFetchFailed::too_many_redirects(&hop.url, max_redirects));
        }
        redirects += 1;
        url = redirect::resolve(&hop.url, &location)?;
    }
}

async fn vet_hop(url: &str, settings: &GuardSettings, strict: bool) -> Result<Hop, RemoteFetchFailed> {
    let vetted = match guard::vet(url, settings).await {
        Ok(vetted) => vetted,
        Err(failed) if !strict && failed.retryable() => {
            // add_from_url has always refused a host it can't resolve.
            return Err(RemoteFetchFailed::unresolvable_rejected(url));
        }
        Err(failed) => return Err(failed),
    };
    let scheme = vetted.url.split(':').next().unwrap_or("http").to_owned();
    let bracketed = if vetted.host.contains(':') {
        format!("[{}]", vetted.host)
    } else {
        vetted.host.clone()
    };
    let is_literal = vetted.host.parse::<IpAddr>().is_ok();
    let pins = if is_literal {
        Vec::new()
    } else {
        vetted
            .addresses
            .iter()
            .filter_map(|address| address.parse::<IpAddr>().ok())
            .map(|ip| SocketAddr::new(ip, vetted.port))
            .collect()
    };
    Ok(Hop {
        origin: format!("{scheme}://{bracketed}:{}", vetted.port),
        url: vetted.url,
        pins,
        host: vetted.host,
    })
}

fn unguarded_hop(url: &str) -> Result<Hop, RemoteFetchFailed> {
    let parsed = url::Url::parse(url).map_err(|_| RemoteFetchFailed::invalid_url(url))?;
    let scheme = parsed.scheme().to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(RemoteFetchFailed::unsupported_scheme(url));
    }
    let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
    let port = parsed.port_or_known_default().unwrap_or(80);
    Ok(Hop {
        origin: format!("{scheme}://{host}:{port}"),
        url: url.to_owned(),
        pins: Vec::new(),
        host,
    })
}

/// Reads the body under the byte cap and the one time budget: a streamed request's own timeout
/// bounds each wait for more of the body, never the whole of it (PHP: curl's `timeout`).
async fn read_capped(
    response: client::StreamedResponse,
    url: &str,
    max_bytes: Option<u64>,
    timeout: Duration,
    deadline: Option<Instant>,
) -> Result<Vec<u8>, RemoteFetchFailed> {
    let read = async {
        let mut body: Vec<u8> = Vec::new();
        let mut chunks = response.chunks();
        while let Some(chunk) = chunks.next().await {
            let chunk = chunk.map_err(|error| transport_failure(url, &error, timeout))?;
            body.extend_from_slice(&chunk);
            if let Some(max) = max_bytes
                && u64::try_from(body.len()).unwrap_or(u64::MAX) > max
            {
                return Err(RemoteFetchFailed::too_large(url, max));
            }
        }
        Ok(body)
    };
    match deadline {
        Some(deadline) => tokio::time::timeout_at(tokio::time::Instant::from_std(deadline), read)
            .await
            .unwrap_or_else(|_| Err(RemoteFetchFailed::timed_out(url, timeout.as_secs_f64()))),
        None => read.await,
    }
}

fn transport_failure(url: &str, error: &client::Error, timeout: Duration) -> RemoteFetchFailed {
    match error {
        client::Error::Connection(connection) if connection.is_timeout() => {
            RemoteFetchFailed::timed_out(url, timeout.as_secs_f64())
        }
        client::Error::Connection(connection) => {
            let reason = connection.to_string().to_ascii_lowercase();
            if reason.contains("certificate") || reason.contains("tls") || reason.contains("handshake") {
                RemoteFetchFailed::tls_failed(url)
            } else if reason.contains("dns") || reason.contains("resolve") || reason.contains("lookup") {
                RemoteFetchFailed::unresolvable(url)
            } else {
                RemoteFetchFailed::connection_failed(url)
            }
        }
        _ => RemoteFetchFailed::connection_failed(url),
    }
}

fn failed_status(url: &str, status: u16, headers: &[(String, Vec<String>)]) -> RemoteFetchFailed {
    if status == 408 || status == 429 || status >= 500 {
        let retry_after = header(headers, "retry-after").and_then(|value| retry_after(&value));
        return RemoteFetchFailed::failed_status(url, status, retry_after);
    }
    RemoteFetchFailed::rejected_status(url, status)
}

fn retry_after(value: &str) -> Option<u64> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    if value.bytes().all(|byte| byte.is_ascii_digit()) {
        return value.parse().ok();
    }
    let at = laravel::time::fmt::rfc2822::parse(value).ok()?;
    let seconds = at.timestamp().as_second() - laravel::now().timestamp().as_second();
    Some(u64::try_from(seconds.max(0)).unwrap_or(0))
}

fn collect_headers(map: &laravel::http::HeaderMap) -> Vec<(String, Vec<String>)> {
    let mut headers: Vec<(String, Vec<String>)> = Vec::new();
    for (name, value) in map {
        let value = String::from_utf8_lossy(value.as_bytes()).into_owned();
        match headers.iter_mut().find(|(existing, _)| existing == name.as_str()) {
            Some((_, values)) => values.push(value),
            None => headers.push((name.as_str().to_owned(), vec![value])),
        }
    }
    headers
}

fn header(headers: &[(String, Vec<String>)], name: &str) -> Option<String> {
    headers
        .iter()
        .find(|(existing, _)| existing.eq_ignore_ascii_case(name))
        .and_then(|(_, values)| values.first().cloned())
}

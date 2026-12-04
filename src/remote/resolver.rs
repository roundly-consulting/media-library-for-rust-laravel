//! Host name lookups for the guard, and the DNS fake tests pin answers with.

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};

use package_toolkit_for_rust_laravel::async_trait;

/// Resolves host names to addresses. The system resolver by default; tests swap in a [`DnsFake`].
#[async_trait]
pub trait HostResolver: Send + Sync {
    /// Every address `host` resolves to, IPv4 and IPv6, without duplicates. Empty when it
    /// doesn't resolve.
    async fn resolve(&self, host: &str) -> Vec<String>;
}

/// The system resolver.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemResolver;

#[async_trait]
impl HostResolver for SystemResolver {
    async fn resolve(&self, host: &str) -> Vec<String> {
        let mut addresses: Vec<String> = Vec::new();
        if let Ok(found) = tokio::net::lookup_host((host, 0)).await {
            for address in found {
                let text = address.ip().to_string();
                if !addresses.contains(&text) {
                    addresses.push(text);
                }
            }
        }
        addresses
    }
}

/// The resolver registered in the container, or the system one.
pub(crate) async fn resolve(host: &str) -> Vec<String> {
    match laravel::resolve::<dyn HostResolver>().await {
        Ok(resolver) => resolver.resolve(host).await,
        Err(_) => SystemResolver.resolve(host).await,
    }
}

/// Pinned DNS answers for tests: a name it doesn't list doesn't resolve, and every lookup is
/// recorded.
///
/// ```ignore
/// let dns = DnsFake::new().resolve("cdn.example", ["93.184.216.34"]);
/// app.swap_as(Arc::new(dns.clone()) as Arc<dyn HostResolver>);
/// ```
#[derive(Debug, Clone, Default)]
pub struct DnsFake {
    answers: Arc<Mutex<BTreeMap<String, Vec<String>>>>,
    lookups: Arc<Mutex<Vec<String>>>,
}

impl DnsFake {
    /// A fake that resolves nothing.
    pub fn new() -> Self {
        Self::default()
    }

    /// Pins `host` to `addresses`.
    ///
    /// # Panics
    ///
    /// When an address isn't an IP address, or none is given (use [`unresolvable`](Self::unresolvable)).
    #[must_use]
    pub fn resolve<I, S>(self, host: &str, addresses: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut pinned: Vec<String> = Vec::new();
        for address in addresses {
            let address = address.as_ref();
            let Ok(ip) = address.parse::<IpAddr>() else {
                panic!("Cannot pin [{host}] to [{address}]: not an IP address.");
            };
            let text = ip.to_string();
            if !pinned.contains(&text) {
                pinned.push(text);
            }
        }
        assert!(
            !pinned.is_empty(),
            "Pin at least one address for [{host}], or call unresolvable()."
        );
        if let Ok(mut answers) = self.answers.lock() {
            answers.insert(name(host), pinned);
        }
        self
    }

    /// Makes `host` fail to resolve.
    #[must_use]
    pub fn unresolvable(self, host: &str) -> Self {
        if let Ok(mut answers) = self.answers.lock() {
            answers.insert(name(host), Vec::new());
        }
        self
    }

    /// Every name looked up so far, in order.
    pub fn lookups(&self) -> Vec<String> {
        self.lookups.lock().map_or_default(|lookups| lookups.clone())
    }

    /// Asserts that `host` was looked up (exactly `times` times, when given).
    ///
    /// # Panics
    ///
    /// When it wasn't.
    #[track_caller]
    pub fn assert_looked_up(&self, host: &str, times: Option<usize>) {
        let host = name(host);
        let count = self.lookups().iter().filter(|lookup| **lookup == host).count();
        match times {
            None => assert!(count > 0, "Expected [{host}] to be looked up, but it was not."),
            Some(times) => assert_eq!(
                count, times,
                "Expected [{host}] to be looked up {times} time(s), but it was looked up {count} time(s)."
            ),
        }
    }

    /// Asserts that no lookup was made.
    ///
    /// # Panics
    ///
    /// When one was.
    #[track_caller]
    pub fn assert_nothing_looked_up(&self) {
        let lookups = self.lookups();
        assert!(
            lookups.is_empty(),
            "Expected no DNS lookups, but {} were made: {}.",
            lookups.len(),
            lookups.join(", ")
        );
    }
}

#[async_trait]
impl HostResolver for DnsFake {
    async fn resolve(&self, host: &str) -> Vec<String> {
        if let Ok(mut lookups) = self.lookups.lock() {
            lookups.push(host.to_owned());
        }
        self.answers
            .lock()
            .ok()
            .and_then(|answers| answers.get(host).cloned())
            .unwrap_or_default()
    }
}

fn name(host: &str) -> String {
    let host = host.to_ascii_lowercase();
    host.strip_suffix('.').map(str::to_owned).unwrap_or(host)
}

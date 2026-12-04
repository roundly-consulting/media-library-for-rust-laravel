//! Resolving a redirect's `Location` against the URL that sent it: the PHP twin's
//! `RedirectLocation`, pinned by the shared contract.

use crate::error::RemoteFetchFailed;
use crate::remote::guard::scheme_end;

/// The statuses a fetch follows.
pub const STATUSES: [u16; 5] = [301, 302, 303, 307, 308];

/// The absolute URL `location` points at, from `base` (an already vetted URL).
///
/// # Errors
///
/// `invalid_url` when a relative location carries a control character or a backslash.
pub fn resolve(base: &str, location: &str) -> Result<String, RemoteFetchFailed> {
    if scheme_end(location).is_some() {
        return Ok(location.to_owned());
    }
    if location
        .chars()
        .any(|character| character.is_ascii_control() || character == '\\')
    {
        return Err(RemoteFetchFailed::invalid_url(location));
    }
    let (scheme, rest) = base.split_once("://").unwrap_or(("http", base));
    let scheme = scheme.to_ascii_lowercase();
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let after = &rest[authority_end..];
    let after = &after[..after.find('#').unwrap_or(after.len())];
    let (path, query) = match after.find('?') {
        Some(question) => (&after[..question], &after[question..]),
        None => (after, ""),
    };
    let path = if path.is_empty() { "/" } else { path };

    if location.starts_with("//") {
        return Ok(format!("{scheme}:{location}"));
    }
    if location.is_empty() || location.starts_with('#') {
        // The same document: base path and query kept, as RFC 3986 §5.2.2 says.
        return Ok(format!("{scheme}://{authority}{path}{query}{location}"));
    }
    if location.starts_with('?') {
        return Ok(format!("{scheme}://{authority}{path}{location}"));
    }
    let location = if location.starts_with('/') {
        location.to_owned()
    } else {
        let directory = path.rfind('/').map_or("", |slash| &path[..=slash]);
        format!("{directory}{location}")
    };
    Ok(format!("{scheme}://{authority}{}", remove_dot_segments(&location)))
}

fn remove_dot_segments(reference: &str) -> String {
    let cut = reference.find(['?', '#']).unwrap_or(reference.len());
    let (reference, query) = reference.split_at(cut);
    let mut output: Vec<&str> = Vec::new();
    let mut last = "";
    for segment in reference.split('/') {
        // `%2e` is a dot here too, as WHATWG parsers read it (`/%2e%2e/x` is `/x`).
        last = match segment.to_ascii_lowercase().as_str() {
            ".." | ".%2e" | "%2e." | "%2e%2e" => "..",
            "." | "%2e" => ".",
            _ => segment,
        };
        if last == ".." {
            if output.len() > 1 {
                output.pop();
            }
        } else if last != "." {
            output.push(segment);
        }
    }
    let mut path = output.join("/");
    if last == ".." || last == "." {
        path.push('/');
    }
    format!("{}{query}", if path.is_empty() { "/" } else { &path })
}

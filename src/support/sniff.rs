//! Content sniffing: the type a file's bytes say it is, never its name.

/// The mime type of `bytes`: magic numbers first, then text rules (HTML, SVG, XML, PHP, shell,
/// JSON, plain text), else `application/octet-stream`. Empty input is `application/x-empty`.
pub fn mime_type(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return "application/x-empty".to_owned();
    }
    if let Some(kind) = infer::get(bytes) {
        return normalise(kind.mime_type()).to_owned();
    }
    let head = &bytes[..bytes.len().min(4096)];
    if !is_text(head) {
        return "application/octet-stream".to_owned();
    }
    let text = String::from_utf8_lossy(head)
        .trim_start_matches('\u{feff}')
        .trim_start()
        .to_ascii_lowercase();
    if text.starts_with("<?php") || text.contains("<?php") {
        return "text/x-php".to_owned();
    }
    if text.starts_with("#!") {
        return "text/x-shellscript".to_owned();
    }
    if text.starts_with("<svg") || (text.starts_with("<?xml") && text.contains("<svg")) || text.contains("<svg ") {
        return "image/svg+xml".to_owned();
    }
    if [
        "<!doctype html",
        "<html",
        "<head",
        "<body",
        "<script",
        "<iframe",
        "<title",
        "<!--",
    ]
    .iter()
    .any(|tag| text.starts_with(tag))
    {
        return "text/html".to_owned();
    }
    if text.starts_with("<?xml") {
        return "text/xml".to_owned();
    }
    // libmagic, behind PHP's finfo, names a JSON object or array `application/json`.
    if (text.starts_with('{') || text.starts_with('[')) && serde_json::from_slice::<serde_json::Value>(bytes).is_ok() {
        return "application/json".to_owned();
    }
    "text/plain".to_owned()
}

fn normalise(mime: &str) -> &str {
    match mime {
        "image/x-icon" => "image/vnd.microsoft.icon",
        "audio/x-wav" => "audio/x-wav",
        "audio/x-flac" => "audio/flac",
        other => other,
    }
}

fn is_text(bytes: &[u8]) -> bool {
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text,
        // A multi-byte character cut at the sniff boundary is still text.
        Err(error) if error.error_len().is_none() => match std::str::from_utf8(&bytes[..error.valid_up_to()]) {
            Ok(text) => text,
            Err(_) => return false,
        },
        Err(_) => return false,
    };
    !text
        .chars()
        .any(|character| character.is_control() && !matches!(character, '\n' | '\r' | '\t' | '\u{c}'))
}

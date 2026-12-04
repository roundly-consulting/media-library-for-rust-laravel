//! Safe file names: the PHP twin's `FileNames`, rule for rule, pinned by `file-names.json`.

/// Extensions a server may run.
const SERVER_EXECUTABLE: &[&str] = &[
    "php", "php3", "php4", "php5", "php7", "php8", "phtml", "pht", "phar", "phps", "pgif", "shtml", "shtm", "stm",
    "cgi", "fcgi", "pl", "py", "rb", "sh", "bash", "asp", "aspx", "ascx", "ashx", "asmx", "jsp", "jspx", "cfm", "cfc",
];

/// Extensions a browser renders actively (script, markup).
const BROWSER_ACTIVE: &[&str] = &[
    "html", "htm", "xhtml", "xht", "mht", "mhtml", "svg", "svgz", "xml", "xsl", "xslt", "js", "mjs", "cjs", "swf",
    "hta",
];

const MAX_LENGTH: usize = 200;
const MAX_DISPLAY_LENGTH: usize = 255;

/// The extensions of a mime type, primary first, as Symfony's `MimeTypes` lists them (the table
/// the PHP twin uses). Types outside the table fall back to `mime_guess`.
const MIME_EXTENSIONS: &[(&str, &[&str])] = &[
    ("image/jpeg", &["jpg", "jpeg", "jpe", "jfif"]),
    ("image/png", &["png"]),
    ("image/gif", &["gif"]),
    ("image/webp", &["webp"]),
    ("image/avif", &["avif", "avifs"]),
    ("image/heic", &["heic", "heif", "hif"]),
    ("image/heif", &["heif", "heic", "hif"]),
    ("image/bmp", &["bmp", "dib"]),
    ("image/tiff", &["tif", "tiff"]),
    ("image/svg+xml", &["svg", "svgz"]),
    ("image/x-icon", &["ico"]),
    ("image/vnd.microsoft.icon", &["ico"]),
    ("application/pdf", &["pdf"]),
    (
        "text/plain",
        &["txt", "text", "conf", "def", "list", "log", "in", "ini", "asc"],
    ),
    ("text/csv", &["csv"]),
    ("text/html", &["html", "htm", "shtml"]),
    ("text/xml", &["xml", "xbl", "xsd", "rng"]),
    ("application/xml", &["xml", "xsl", "xsd", "rng", "xbl"]),
    ("application/json", &["json", "map"]),
    ("application/zip", &["zip", "zipx"]),
    ("application/gzip", &["gz"]),
    ("audio/mpeg", &["mp3", "mpga", "mp2", "mp2a", "m2a", "m3a"]),
    ("audio/mp4", &["m4a", "mp4a", "f4a"]),
    ("audio/ogg", &["ogg", "oga", "spx", "opus"]),
    ("audio/wav", &["wav"]),
    ("audio/x-wav", &["wav"]),
    ("audio/webm", &["weba"]),
    ("audio/flac", &["flac"]),
    ("video/mp4", &["mp4", "mp4v", "mpg4", "m4v", "f4v", "lrv", "lrf"]),
    ("video/webm", &["webm"]),
    ("video/quicktime", &["mov", "qt", "moov", "qtvr"]),
    ("video/x-msvideo", &["avi", "avf", "divx"]),
    ("video/ogg", &["ogv", "ogg"]),
    (
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        &["docx"],
    ),
    (
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        &["xlsx"],
    ),
    (
        "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        &["pptx"],
    ),
    ("application/msword", &["doc", "dot"]),
    (
        "application/vnd.ms-excel",
        &["xls", "xlm", "xla", "xlc", "xlt", "xlw", "xll", "xld"],
    ),
    (
        "application/octet-stream",
        &[
            "bin", "dms", "lrf", "mar", "so", "dist", "distz", "pkg", "bpk", "dump", "elc", "deploy", "exe", "dll",
            "deb", "dmg", "iso", "img", "msi", "msp", "msm", "buffer",
        ],
    ),
    ("application/x-php", &["php", "php3", "php4", "php5", "phps"]),
    ("application/javascript", &["js", "cjs", "jsm", "mjs"]),
    ("text/javascript", &["js", "mjs", "cjs", "jsm"]),
    ("text/css", &["css"]),
    ("application/x-sh", &["sh"]),
    ("application/x-tar", &["tar", "gtar", "gem"]),
    ("application/x-7z-compressed", &["7z", "7z.001"]),
    ("application/vnd.rar", &["rar"]),
    ("font/woff", &["woff"]),
    ("font/woff2", &["woff2"]),
    ("application/rtf", &["rtf"]),
    ("text/rtf", &["rtf"]),
    ("text/markdown", &["md", "markdown", "mkd"]),
    ("application/x-empty", &[]),
    ("inode/x-empty", &[]),
    ("text/x-php", &[]),
    ("text/x-shellscript", &[]),
];

/// The extensions of `mime_type`, primary first.
pub fn extensions_for(mime_type: &str) -> Vec<String> {
    let mime_type = mime_type.to_ascii_lowercase();
    if let Some((_, extensions)) = MIME_EXTENSIONS.iter().find(|(known, _)| *known == mime_type) {
        return extensions.iter().map(|&extension| extension.to_owned()).collect();
    }
    mime_guess::get_mime_extensions_str(&mime_type)
        .map_or_default(|extensions| extensions.iter().map(|&extension| extension.to_owned()).collect())
}

/// The display name: at most 255 characters.
pub fn display_name(name: &str) -> String {
    name.chars().take(MAX_DISPLAY_LENGTH).collect()
}

/// A name safe to store: the last path segment, without control characters, with `#`, spaces
/// and other URL- or shell-special characters turned into `-`, no leading dots, at most 200 bytes.
pub fn sanitize(name: &str) -> String {
    let name = name.replace('\\', "/");
    let name = name.rsplit('/').next().unwrap_or_default();
    let name: String = name
        .chars()
        .filter(|character| !character.is_ascii_control())
        .map(|character| match character {
            '#' | ' ' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '%' => '-',
            other => other,
        })
        .collect();
    let name = name.trim_start_matches('.');
    truncate(if name.is_empty() { "file" } else { name })
}

/// `name` with an extension that tells the truth about `mime_type`: server-executable
/// extensions always go, browser-active ones unless the content really is that type, and inner
/// dangerous extensions (`x.php.jpg`) are defused.
pub fn conform(name: &str, mime_type: Option<&str>) -> String {
    let (base, extension) = split(name);
    let lower = extension.to_ascii_lowercase();
    let base = neutralise_inner_extensions(base);
    let valid = mime_type.map_or_default(extensions_for);
    let truthful = valid.contains(&lower);
    if !lower.is_empty()
        && !SERVER_EXECUTABLE.contains(&lower.as_str())
        && (truthful || !BROWSER_ACTIVE.contains(&lower.as_str()))
    {
        return join(&base, extension);
    }
    join(&base, &safe_extension_for(mime_type, &valid, lower.is_empty()))
}

/// The lower-case extension of `name`, if any.
pub fn extension_of(name: &str) -> Option<String> {
    let extension = split(name).1.to_ascii_lowercase();
    (!extension.is_empty()).then_some(extension)
}

fn safe_extension_for(mime_type: Option<&str>, valid: &[String], keep_empty: bool) -> String {
    let candidate = valid.first();
    if let Some(candidate) = candidate
        && !SERVER_EXECUTABLE.contains(&candidate.as_str())
    {
        return candidate.clone();
    }
    if keep_empty && candidate.is_none() {
        return String::new();
    }
    if mime_type.unwrap_or_default().starts_with("text/") {
        "txt".to_owned()
    } else {
        "bin".to_owned()
    }
}

fn neutralise_inner_extensions(base: &str) -> String {
    let dangerous = base.split('.').skip(1).any(|segment| {
        let segment = segment.to_ascii_lowercase();
        SERVER_EXECUTABLE.contains(&segment.as_str()) || BROWSER_ACTIVE.contains(&segment.as_str())
    });
    if dangerous {
        base.replace('.', "-")
    } else {
        base.to_owned()
    }
}

fn split(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        None | Some(0) => (name, ""),
        Some(dot) => (&name[..dot], &name[dot + 1..]),
    }
}

fn join(base: &str, extension: &str) -> String {
    if extension.is_empty() {
        base.to_owned()
    } else {
        format!("{base}.{extension}")
    }
}

fn truncate(name: &str) -> String {
    if name.len() <= MAX_LENGTH {
        return name.to_owned();
    }
    let (base, extension) = split(name);
    let extension = cut(extension, 20);
    let room = MAX_LENGTH - if extension.is_empty() { 0 } else { extension.len() + 1 };
    join(cut_utf8(base, room.max(1)), extension)
}

/// The first `length` bytes, as PHP's `substr` cuts them (here only on ASCII-safe extensions).
fn cut(text: &str, length: usize) -> &str {
    cut_utf8(text, length)
}

/// `mb_strcut`: at most `length` bytes, never splitting a character.
fn cut_utf8(text: &str, length: usize) -> &str {
    if text.len() <= length {
        return text;
    }
    let mut end = length;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

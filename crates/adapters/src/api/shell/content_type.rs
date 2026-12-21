//! The media type a file of the shell is served with, from a fixed table of extensions.

use std::ffi::OsStr;
use std::path::Path;

/// The media type of a file whose extension the table does not know.
const UNKNOWN: &str = "application/octet-stream";

/// The `Content-Type` of the file at `key`, from its extension; an extension outside the table is
/// served as bytes, so a browser never guesses.
pub(super) fn media_of(key: &str) -> &'static str {
    let extension = Path::new(key).extension().and_then(OsStr::to_str);
    match extension.unwrap_or_default() {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        "json" | "map" => "application/json",
        "woff2" => "font/woff2",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "txt" => "text/plain; charset=utf-8",
        _ => UNKNOWN,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_known_extension_names_its_media_type() {
        assert_eq!(media_of("index.html"), "text/html; charset=utf-8");
        assert_eq!(media_of("assets/app.mjs"), "text/javascript; charset=utf-8");
        assert_eq!(media_of("assets/font.woff2"), "font/woff2");
    }

    #[test]
    fn an_unknown_or_missing_extension_is_served_as_bytes() {
        assert_eq!(media_of("assets/data.xyz"), UNKNOWN);
        assert_eq!(media_of("LICENSE"), UNKNOWN);
    }
}

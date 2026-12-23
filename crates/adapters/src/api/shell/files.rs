//! The files of the shell, which the binary that serves them carries.

use std::collections::BTreeMap;

use axum::body::Bytes;

use super::content_type::media_of;
use super::reserved;

/// The page every client route serves.
pub(super) const INDEX: &str = "index.html";

/// The directory of the build's hashed files, the only directory the shell serves.
pub(super) const ASSETS: &str = "assets";

/// One file built into a binary: the path it is served at, without the leading `/`, and its bytes.
#[derive(Debug, Clone, Copy)]
pub struct EmbeddedFile {
    path: &'static str,
    bytes: &'static [u8],
}

impl EmbeddedFile {
    /// The file served at `path`, which holds `bytes`.
    #[must_use]
    pub const fn new(path: &'static str, bytes: &'static [u8]) -> Self {
        Self { path, bytes }
    }
}

/// One file of the shell: its bytes and the media type it is served with.
#[derive(Debug, Clone)]
pub(super) struct Asset {
    bytes: Bytes,
    media: &'static str,
}

impl Asset {
    /// The bytes, shared rather than copied.
    pub(super) fn bytes(&self) -> Bytes {
        self.bytes.clone()
    }

    /// The `Content-Type` the file is served with.
    pub(super) const fn media(&self) -> &'static str {
        self.media
    }
}

/// The dashboard shell: the static files of the web app, by the path they are served at (without
/// the leading `/`).
///
/// Only the top-level files with a plain name and the files under `assets/` are kept, never a
/// dotfile, so no other path can be served.
#[derive(Debug, Clone)]
pub struct Shell {
    files: BTreeMap<&'static str, Asset>,
}

impl Shell {
    /// The shell of `files`, or none when they hold no `index.html`.
    #[must_use]
    pub fn embedded(files: &[EmbeddedFile]) -> Option<Self> {
        let kept = files.iter().filter(|file| kept(file.path));
        let files: BTreeMap<_, _> = kept.map(|file| (file.path, asset_of(file))).collect();
        files.contains_key(INDEX).then_some(Self { files })
    }

    /// The file served at `key`.
    pub(super) fn asset(&self, key: &str) -> Option<&Asset> {
        self.files.get(key)
    }

    /// The top-level files, each served at its own route.
    pub(super) fn top_level(&self) -> Vec<&'static str> {
        let names = self.files.keys().filter(|key| !key.contains('/'));
        names.copied().collect()
    }
}

fn asset_of(file: &EmbeddedFile) -> Asset {
    Asset {
        bytes: Bytes::from_static(file.bytes),
        media: media_of(file.path),
    }
}

/// Whether the file at `path` is served: a file under `assets/` that is in no dot directory and is
/// no dotfile, or a top-level file that may have a route of its own.
fn kept(path: &str) -> bool {
    let Some((directory, rest)) = path.split_once('/') else {
        return servable(path) || unserved();
    };
    directory == ASSETS && !rest.split('/').any(|part| part.starts_with('.'))
}

/// Whether a top-level file may have a route of its own: a plain name that is no reserved path.
fn servable(name: &str) -> bool {
    let mut letters = name.chars();
    let leads = letters
        .next()
        .is_some_and(|first| first.is_ascii_alphanumeric());
    let plain = letters.all(|each| each.is_ascii_alphanumeric() || matches!(each, '.' | '_' | '-'));
    leads && plain && !reserved().any(|path| path == name)
}

/// A top-level file whose name cannot have a route: it is skipped, so it can never clash with
/// another route. Always `false`.
fn unserved() -> bool {
    tracing::warn!(
        kind = "reserved_name",
        "a file of the dashboard is not served"
    );
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell_of(paths: &[&'static str]) -> Option<Shell> {
        let files: Vec<_> = paths
            .iter()
            .map(|path| EmbeddedFile::new(path, b"x"))
            .collect();
        Shell::embedded(&files)
    }

    fn keys(shell: &Shell) -> Vec<&str> {
        shell.files.keys().copied().collect()
    }

    #[test]
    fn every_top_level_file_and_every_asset_is_mapped() {
        let paths = ["index.html", "assets/fonts/inter.woff2", "assets/app.js"];
        let shell = shell_of(&paths).unwrap();
        assert_eq!(
            keys(&shell),
            ["assets/app.js", "assets/fonts/inter.woff2", "index.html"]
        );
        let index = shell.asset("index.html").unwrap();
        assert_eq!(index.media(), "text/html; charset=utf-8");
        assert_eq!(index.bytes(), "x");
    }

    #[test]
    fn dotfiles_and_other_directories_are_not_kept() {
        let paths = [
            "index.html",
            ".env",
            "assets/.map",
            "assets/.cache/x.js",
            "docs/readme.txt",
        ];
        assert_eq!(keys(&shell_of(&paths).unwrap()), ["index.html"]);
    }

    #[test]
    fn a_top_level_name_that_is_reserved_or_not_plain_gets_no_route() {
        let paths = ["index.html", "assets.d", "v1", ":x", "hosts", "*", "{x}"];
        let shell = shell_of(&paths).unwrap();
        assert_eq!(shell.top_level(), ["assets.d", "index.html"]);
    }

    #[test]
    fn files_without_an_index_are_no_shell() {
        assert!(shell_of(&["assets/app.js"]).is_none());
        assert!(shell_of(&[]).is_none());
    }
}

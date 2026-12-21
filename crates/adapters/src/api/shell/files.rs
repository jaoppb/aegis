//! Reading the files of the shell into memory once, at start.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use axum::body::Bytes;

use super::content_type::media_of;
use super::reserved;

/// The page every client route serves.
pub(super) const INDEX: &str = "index.html";

/// The directory of the build's hashed files, the only directory the shell serves.
pub(super) const ASSETS: &str = "assets";

/// The most bytes the files of a shell may hold together: 32 MiB.
const LIMIT: u64 = 33_554_432;

/// Why a directory cannot be served as the shell. None of them carries a path or the text of an
/// OS error, so a log line built from one never repeats what the directory held.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ShellError {
    /// The path is relative.
    #[error("the path is relative")]
    Relative,
    /// Nothing is at the path.
    #[error("nothing is at the path")]
    Missing,
    /// The path is not a directory.
    #[error("the path is not a directory")]
    NotADirectory,
    /// The directory has no `index.html`.
    #[error("the directory has no index.html")]
    NoIndex,
    /// The files are larger than 32 MiB together.
    #[error("the files are larger than 32 MiB together")]
    TooLarge,
    /// The directory or one of its files cannot be read.
    #[error("the directory cannot be read")]
    Unreadable,
}

impl ShellError {
    /// The closed kind a log line names the error by.
    #[must_use]
    pub const fn kind(self) -> &'static str {
        match self {
            Self::Relative => "relative",
            Self::Missing => "missing",
            Self::NotADirectory => "not_a_directory",
            Self::NoIndex => "no_index",
            Self::TooLarge => "too_large",
            Self::Unreadable => "unreadable",
        }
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
/// the leading `/`), read once from a directory and kept in memory.
///
/// Only the top-level files and the files under `assets/` are kept, never a dotfile, and a
/// symbolic link only when it resolves inside the directory, so no path outside the map can be
/// served.
#[derive(Debug, Clone)]
pub struct Shell {
    files: BTreeMap<String, Asset>,
}

impl Shell {
    /// Read the shell from the directory `root`, which must be an absolute path to a directory
    /// that holds `index.html`.
    ///
    /// # Errors
    ///
    /// Returns the [`ShellError`] that says why the directory cannot be served.
    pub async fn load(root: &Path) -> Result<Self, ShellError> {
        Self::load_within(root.to_path_buf(), LIMIT).await
    }

    /// Read the shell from `root`, refusing more than `limit` bytes.
    async fn load_within(root: PathBuf, limit: u64) -> Result<Self, ShellError> {
        let read = tokio::task::spawn_blocking(move || read_tree(&root, limit)).await;
        read.map_err(|_| ShellError::Unreadable)?
    }

    /// The file served at `key`.
    pub(super) fn asset(&self, key: &str) -> Option<&Asset> {
        self.files.get(key)
    }

    /// The top-level files, each served at its own route.
    pub(super) fn top_level(&self) -> Vec<String> {
        let names = self.files.keys().filter(|key| !key.contains('/'));
        names.cloned().collect()
    }
}

/// The canonical directory of `root`, so a root that is itself a link (a Nix store or profile
/// path) is read where it points.
fn base_of(root: &Path) -> Result<PathBuf, ShellError> {
    if root.is_relative() {
        return Err(ShellError::Relative);
    }
    let base = fs::canonicalize(root).map_err(|error| match error.kind() {
        ErrorKind::NotFound => ShellError::Missing,
        _ => ShellError::Unreadable,
    })?;
    base.is_dir()
        .then_some(base)
        .ok_or(ShellError::NotADirectory)
}

fn read_tree(root: &Path, limit: u64) -> Result<Shell, ShellError> {
    let base = base_of(root)?;
    let mut gathered = Gathered {
        base: &base,
        files: BTreeMap::new(),
        left: limit,
    };
    top(&mut gathered)?;
    gathered.into_shell()
}

/// What an entry of a directory resolves to inside the directory of the shell.
enum Found {
    /// A file, or a link to one.
    File(PathBuf),
    /// A directory that is no link, so a link cannot make the walk loop.
    Directory(PathBuf),
}

/// An entry of a directory that is not a dotfile, has a UTF-8 name and resolves inside the
/// directory of the shell.
struct Entry {
    name: String,
    found: Found,
}

/// The entries of `directory` the shell may keep, a link only when it resolves inside `base`.
fn listing(directory: &Path, base: &Path) -> Result<Vec<Entry>, ShellError> {
    let entries = fs::read_dir(directory).map_err(|_| ShellError::Unreadable)?;
    let kept = entries.filter_map(Result::ok);
    Ok(kept.filter_map(|entry| entry_of(&entry, base)).collect())
}

fn entry_of(entry: &fs::DirEntry, base: &Path) -> Option<Entry> {
    let name = entry.file_name().into_string().ok();
    let name = name.filter(|name| !name.starts_with('.'))?;
    let kind = entry.file_type().ok()?;
    let real = fs::canonicalize(entry.path()).ok();
    let target = real.filter(|real| real.starts_with(base))?;
    let found = found_at(target, kind)?;
    Some(Entry { name, found })
}

/// A file, a directory, or nothing for a link to a directory, which is never descended.
fn found_at(target: PathBuf, kind: fs::FileType) -> Option<Found> {
    if !target.is_dir() {
        return Some(Found::File(target));
    }
    (!kind.is_symlink()).then_some(Found::Directory(target))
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
/// another route.
fn unserved() {
    tracing::warn!(
        kind = "reserved_name",
        "a file of the dashboard is not served"
    );
}

fn top(gathered: &mut Gathered<'_>) -> Result<(), ShellError> {
    listing(gathered.base, gathered.base)?
        .into_iter()
        .try_for_each(|entry| top_entry(gathered, entry))
}

/// A top-level entry: `assets/` is read whole, another directory not at all, and a file only
/// when its name may have a route.
fn top_entry(gathered: &mut Gathered<'_>, entry: Entry) -> Result<(), ShellError> {
    match entry.found {
        Found::Directory(path) if entry.name == ASSETS => tree(gathered, &path, ASSETS),
        Found::Directory(_) => Ok(()),
        Found::File(path) if servable(&entry.name) => gathered.add(entry.name, &path),
        Found::File(_) => {
            unserved();
            Ok(())
        }
    }
}

fn tree(gathered: &mut Gathered<'_>, directory: &Path, prefix: &str) -> Result<(), ShellError> {
    listing(directory, gathered.base)?
        .into_iter()
        .try_for_each(|entry| tree_entry(gathered, entry, prefix))
}

fn tree_entry(gathered: &mut Gathered<'_>, entry: Entry, prefix: &str) -> Result<(), ShellError> {
    let key = format!("{prefix}/{}", entry.name);
    match entry.found {
        Found::Directory(path) => tree(gathered, &path, &key),
        Found::File(path) => gathered.add(key, &path),
    }
}

/// The files read so far and how many more bytes may be read.
struct Gathered<'base> {
    base: &'base Path,
    files: BTreeMap<String, Asset>,
    left: u64,
}

impl Gathered<'_> {
    /// Keep the file at `path` under `key`, while the files stay within the limit.
    fn add(&mut self, key: String, path: &Path) -> Result<(), ShellError> {
        let size = fs::metadata(path)
            .map_err(|_| ShellError::Unreadable)?
            .len();
        self.left = self.left.checked_sub(size).ok_or(ShellError::TooLarge)?;
        let bytes = fs::read(path).map_err(|_| ShellError::Unreadable)?;
        let media = media_of(&key);
        let asset = Asset {
            bytes: Bytes::from(bytes),
            media,
        };
        self.files.insert(key, asset);
        Ok(())
    }

    /// The shell, once it has its `index.html`.
    fn into_shell(self) -> Result<Shell, ShellError> {
        let files = self.files;
        let indexed = files.contains_key(INDEX);
        indexed
            .then_some(Shell { files })
            .ok_or(ShellError::NoIndex)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::temp_root::TempRoot;
    use std::os::unix::fs::symlink;

    /// A fresh directory for one test; nextest runs every test in its own process.
    fn scratch(name: &str) -> TempRoot {
        let directory = TempRoot::new(&format!("shell-{name}"));
        fs::create_dir_all(&directory).unwrap();
        directory
    }

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn block_on<Output>(future: impl std::future::Future<Output = Output>) -> Output {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(future)
    }

    fn load(root: &Path) -> Result<Shell, ShellError> {
        block_on(Shell::load(root))
    }

    fn keys(shell: &Shell) -> Vec<&str> {
        shell.files.keys().map(String::as_str).collect()
    }

    fn build(name: &str) -> TempRoot {
        let root = scratch(name);
        write(&root.join("index.html"), "<!doctype html>");
        write(&root.join("placeholder.css"), "body{}");
        write(&root.join("assets/app.js"), "1");
        write(&root.join("assets/fonts/inter.woff2"), "2");
        root
    }

    #[test]
    fn every_top_level_file_and_every_asset_is_mapped() {
        let shell = load(&build("mapped")).unwrap();
        assert_eq!(
            keys(&shell),
            [
                "assets/app.js",
                "assets/fonts/inter.woff2",
                "index.html",
                "placeholder.css"
            ]
        );
        let index = shell.asset("index.html").unwrap();
        assert_eq!(index.media(), "text/html; charset=utf-8");
        assert_eq!(index.bytes(), "<!doctype html>");
    }

    #[test]
    fn a_root_that_is_a_link_is_read_where_it_points() {
        let root = build("linked-root");
        let beside = scratch("linked-root-link");
        let link = beside.join("web");
        symlink(&root, &link).unwrap();
        let shell = load(&link).unwrap();
        assert!(shell.asset("assets/app.js").is_some());
    }

    #[test]
    fn a_link_is_followed_inside_the_root_and_skipped_outside_it() {
        let root = build("inner-links");
        let beyond = scratch("inner-links-outside");
        let outside = beyond.join("secret.txt");
        write(&outside, "secret");
        symlink(root.join("placeholder.css"), root.join("copy.css")).unwrap();
        symlink(&outside, root.join("assets/secret.txt")).unwrap();
        let shell = load(&root).unwrap();
        assert!(shell.asset("copy.css").is_some());
        assert!(shell.asset("assets/secret.txt").is_none());
    }

    #[test]
    fn a_linked_directory_is_not_descended() {
        let root = build("loop");
        symlink(root.join("assets"), root.join("assets/again")).unwrap();
        let shell = load(&root).unwrap();
        assert!(!keys(&shell).iter().any(|key| key.contains("again")));
    }

    #[test]
    fn dotfiles_and_other_directories_are_never_read() {
        let root = build("hidden");
        write(&root.join(".env"), "TOKEN=x");
        write(&root.join("assets/.cache/x.js"), "x");
        write(&root.join("assets/.map"), "x");
        write(&root.join("docs/readme.txt"), "x");
        let shell = load(&root).unwrap();
        assert_eq!(shell.files.len(), 4);
    }

    #[test]
    fn a_top_level_name_that_is_reserved_or_not_plain_gets_no_route() {
        let root = build("reserved");
        write(&root.join("v1"), "x");
        write(&root.join(":x"), "x");
        write(&root.join("hosts"), "x");
        write(&root.join("assets.d"), "x");
        write(&root.join("*"), "x");
        write(&root.join("{x}"), "x");
        let shell = load(&root).unwrap();
        assert_eq!(
            shell.top_level(),
            ["assets.d", "index.html", "placeholder.css"]
        );
    }

    #[test]
    fn a_relative_path_is_refused() {
        let refused = load(Path::new("web/dist"));
        assert_eq!(refused.unwrap_err(), ShellError::Relative);
    }

    #[test]
    fn a_missing_directory_is_refused() {
        let parent = scratch("missing");
        let root = parent.join("nothing");
        assert_eq!(load(&root).unwrap_err(), ShellError::Missing);
    }

    #[test]
    fn a_file_is_not_a_directory() {
        let root = build("file");
        let refused = load(&root.join("index.html"));
        assert_eq!(refused.unwrap_err(), ShellError::NotADirectory);
    }

    #[test]
    fn a_directory_without_an_index_is_refused() {
        let root = scratch("no-index");
        write(&root.join("assets/app.js"), "1");
        assert_eq!(load(&root).unwrap_err(), ShellError::NoIndex);
    }

    #[test]
    fn files_over_the_limit_are_refused() {
        let root = build("large");
        let refused = block_on(Shell::load_within(root.to_path_buf(), 4));
        assert_eq!(refused.unwrap_err(), ShellError::TooLarge);
    }

    #[test]
    fn every_error_names_a_closed_kind() {
        assert_eq!(ShellError::NotADirectory.kind(), "not_a_directory");
        assert_eq!(ShellError::TooLarge.kind(), "too_large");
    }
}

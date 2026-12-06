//! The `std::fs` repository reader, on a scratch directory.

use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use aegis_adapters::FsRepo;
use aegis_application::{EntryKind, RepoSource};
use aegis_domain::RepoPath;

/// An empty directory unique to `name`.
fn scratch(name: &str) -> std::io::Result<PathBuf> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    if dir.exists() {
        std::fs::remove_dir_all(&dir)?;
    }
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

#[test]
fn entries_are_directories_or_other() {
    let dir = scratch("fs-entries").unwrap();
    std::fs::create_dir(dir.join("sub")).unwrap();
    std::fs::write(dir.join("file.txt"), "x").unwrap();
    let mut entries = FsRepo::new(&dir)
        .list_dir(&RepoPath::new(".").unwrap())
        .unwrap();
    entries.sort_by(|left, right| left.name().cmp(right.name()));
    let kinds: Vec<(&str, EntryKind)> = entries
        .iter()
        .map(|entry| (entry.name().as_str(), entry.kind()))
        .collect();
    assert_eq!(
        kinds,
        [
            ("file.txt", EntryKind::Other),
            ("sub", EntryKind::Directory)
        ]
    );
}

#[test]
fn a_symlinked_directory_is_not_a_directory() {
    let dir = scratch("fs-symlink-dir").unwrap();
    let outside = scratch("fs-symlink-dir-outside").unwrap();
    symlink(&outside, dir.join("escape")).unwrap();
    let entries = FsRepo::new(&dir)
        .list_dir(&RepoPath::new(".").unwrap())
        .unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].kind(), EntryKind::Other);
}

#[test]
fn a_symlinked_file_is_not_read() {
    let dir = scratch("fs-symlink-file").unwrap();
    let outside = scratch("fs-symlink-file-outside").unwrap();
    std::fs::write(outside.join("secret"), "age-key").unwrap();
    symlink(outside.join("secret"), dir.join("compose.yaml")).unwrap();
    let error = FsRepo::new(&dir).read_file(&RepoPath::new("compose.yaml").unwrap());
    assert!(error.is_err());
}

#[test]
fn a_regular_file_is_read() {
    let dir = scratch("fs-read").unwrap();
    std::fs::write(dir.join("compose.yaml"), "services: {}").unwrap();
    let text = FsRepo::new(&dir).read_file(&RepoPath::new("compose.yaml").unwrap());
    assert_eq!(text.unwrap(), "services: {}");
}

#[test]
fn invalid_utf8_is_a_read_error() {
    let dir = scratch("fs-utf8").unwrap();
    std::fs::write(dir.join("compose.yaml"), [0xff, 0xfe]).unwrap();
    assert!(
        FsRepo::new(&dir)
            .read_file(&RepoPath::new("compose.yaml").unwrap())
            .is_err()
    );
}

#[test]
fn an_oversized_file_is_refused() {
    let dir = scratch("fs-large").unwrap();
    std::fs::write(dir.join("compose.yaml"), vec![b'a'; 1024 * 1024 + 1]).unwrap();
    assert!(
        FsRepo::new(&dir)
            .read_file(&RepoPath::new("compose.yaml").unwrap())
            .is_err()
    );
}

#[test]
fn listing_a_file_is_an_error() {
    let dir = scratch("fs-list-file").unwrap();
    std::fs::write(dir.join("compose.yaml"), "").unwrap();
    assert!(
        FsRepo::new(&dir)
            .list_dir(&RepoPath::new("compose.yaml").unwrap())
            .is_err()
    );
}

#[test]
fn a_file_of_exactly_the_cap_is_read() {
    let dir = scratch("fs-cap").unwrap();
    std::fs::write(dir.join("compose.yaml"), vec![b'a'; 1024 * 1024]).unwrap();
    let text = FsRepo::new(&dir).read_file(&RepoPath::new("compose.yaml").unwrap());
    assert_eq!(text.unwrap().len(), 1024 * 1024);
}

#[test]
fn a_symlinked_directory_is_not_listed() {
    let dir = scratch("fs-symlink-list").unwrap();
    let outside = scratch("fs-symlink-list-outside").unwrap();
    symlink(&outside, dir.join("hosts")).unwrap();
    assert!(
        FsRepo::new(&dir)
            .list_dir(&RepoPath::new("hosts").unwrap())
            .is_err()
    );
}

#[test]
fn a_file_below_a_symlinked_parent_is_not_read() {
    let dir = scratch("fs-parent-read").unwrap();
    let outside = scratch("fs-parent-read-outside").unwrap();
    std::fs::write(outside.join("x.yaml"), "age-key").unwrap();
    symlink(&outside, dir.join("secrets")).unwrap();
    let result = FsRepo::new(&dir).read_file(&RepoPath::new("secrets/x.yaml").unwrap());
    assert!(result.is_err());
}

#[test]
fn a_directory_below_a_symlinked_parent_is_not_listed() {
    let dir = scratch("fs-parent-list").unwrap();
    let outside = scratch("fs-parent-list-outside").unwrap();
    std::fs::create_dir(outside.join("b")).unwrap();
    symlink(&outside, dir.join("a")).unwrap();
    assert!(
        FsRepo::new(&dir)
            .list_dir(&RepoPath::new("a/b").unwrap())
            .is_err()
    );
}

#[test]
fn a_path_below_a_symlinked_parent_is_an_error_for_contains() {
    let dir = scratch("fs-parent-contains").unwrap();
    let outside = scratch("fs-parent-contains-outside").unwrap();
    std::fs::write(outside.join("x.yaml"), "").unwrap();
    symlink(&outside, dir.join("data")).unwrap();
    assert!(
        FsRepo::new(&dir)
            .contains(&RepoPath::new("data/x.yaml").unwrap())
            .is_err()
    );
    assert!(
        FsRepo::new(&dir)
            .contains(&RepoPath::new("./data/x.yaml").unwrap())
            .is_err()
    );
}

#[test]
fn a_final_symlink_is_an_error_for_contains() {
    let dir = scratch("fs-final-contains").unwrap();
    let outside = scratch("fs-final-contains-outside").unwrap();
    std::fs::write(outside.join("secret"), "").unwrap();
    symlink(outside.join("secret"), dir.join("link")).unwrap();
    assert!(
        FsRepo::new(&dir)
            .contains(&RepoPath::new("link").unwrap())
            .is_err()
    );
}

#[test]
fn a_missing_path_is_not_contained() {
    let dir = scratch("fs-missing").unwrap();
    let repo = FsRepo::new(&dir);
    assert!(!repo.contains(&RepoPath::new("nothing").unwrap()).unwrap());
    assert!(
        !repo
            .contains(&RepoPath::new("nothing/deeper/x").unwrap())
            .unwrap()
    );
}

#[test]
fn a_nested_regular_path_is_contained_and_read() {
    let dir = scratch("fs-nested").unwrap();
    std::fs::create_dir_all(dir.join("a/b")).unwrap();
    std::fs::write(dir.join("a/b/c.yaml"), "ok").unwrap();
    let repo = FsRepo::new(&dir);
    assert!(
        repo.contains(&RepoPath::new("a/b/c.yaml").unwrap())
            .unwrap()
    );
    assert!(repo.contains(&RepoPath::new("./a/b").unwrap()).unwrap());
    assert_eq!(
        repo.read_file(&RepoPath::new("a/b/c.yaml").unwrap())
            .unwrap(),
        "ok"
    );
}

#[test]
fn a_symlinked_root_is_allowed() {
    let dir = scratch("fs-root-link").unwrap();
    let real = scratch("fs-root-link-real").unwrap();
    std::fs::write(real.join("compose.yaml"), "ok").unwrap();
    let link = dir.join("root");
    symlink(&real, &link).unwrap();
    let text = FsRepo::new(&link).read_file(&RepoPath::new("compose.yaml").unwrap());
    assert_eq!(text.unwrap(), "ok");
}

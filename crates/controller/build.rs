//! Lists the files of the dashboard for the binary to embed (the `dashboard` feature).
//!
//! They come from `AEGIS_DASHBOARD_DIST` when it is set, else from the `dashboard/` directory of
//! this crate (the published package carries it), else from a `vite build` of `web/` into
//! `OUT_DIR`, which needs node and pnpm. With none of them the build fails.

use std::env;
use std::fmt::Write as _;
use std::fs;
use std::io::{self, Error, Write as _};
use std::path::{Path, PathBuf};
use std::process::Command;

/// The variable that names a directory of built files.
const DIST_VAR: &str = "AEGIS_DASHBOARD_DIST";

/// The parts of `web/` a build of the dashboard reads.
const SOURCES: [&str; 6] = [
    "src",
    "index.html",
    "vite.config.ts",
    "tsconfig.json",
    "package.json",
    "pnpm-lock.yaml",
];

/// What the failures say to do instead.
const REMEDY: &str = "set AEGIS_DASHBOARD_DIST to a built web/dist, install node and pnpm, or build with --no-default-features";

fn main() -> io::Result<()> {
    emit(&format!("cargo::rerun-if-env-changed={DIST_VAR}"))?;
    if env::var_os("CARGO_FEATURE_DASHBOARD").is_none() {
        return Ok(());
    }
    if let Err(error) = embed() {
        emit(&format!("cargo::error={error}"))?;
    }
    Ok(())
}

/// Tell cargo `line`.
fn emit(line: &str) -> io::Result<()> {
    writeln!(io::stdout(), "{line}")
}

/// A path cargo gives every build script.
fn cargo_path(name: &str) -> io::Result<PathBuf> {
    let value = env::var_os(name).ok_or_else(|| Error::other(format!("{name} is not set")))?;
    Ok(PathBuf::from(value))
}

/// Write `OUT_DIR/dashboard.rs`, the table of the dashboard's files.
fn embed() -> io::Result<()> {
    let out = cargo_path("OUT_DIR")?;
    let dist = dist_in(&cargo_path("CARGO_MANIFEST_DIR")?, &out)?;
    let mut table = String::from("&[\n");
    list(&dist, "", &mut table)?;
    table.push_str("]\n");
    fs::write(out.join("dashboard.rs"), table)
}

/// The directory of the built files, built first when there is none.
fn dist_in(crate_dir: &Path, out: &Path) -> io::Result<PathBuf> {
    if let Some(named) = env::var_os(DIST_VAR) {
        return prebuilt(&crate_dir.join(named));
    }
    let packaged = crate_dir.join("dashboard");
    if packaged.exists() {
        return prebuilt(&packaged);
    }
    built(&crate_dir.join("../../web"), &out.join("dashboard"))
}

/// `dist`, once it holds an `index.html`, rerunning the script when it changes.
fn prebuilt(dist: &Path) -> io::Result<PathBuf> {
    if !dist.join("index.html").is_file() {
        let missing = format!("{} has no index.html: {REMEDY}", dist.display());
        return Err(Error::other(missing));
    }
    emit(&format!("cargo::rerun-if-changed={}", dist.display()))?;
    dist.canonicalize()
}

/// Build the dashboard of `web` into `dist` with pnpm and vite.
fn built(web: &Path, dist: &Path) -> io::Result<PathBuf> {
    if !web.join("package.json").is_file() {
        let missing = format!("no built dashboard and no web/ to build it from: {REMEDY}");
        return Err(Error::other(missing));
    }
    SOURCES.iter().try_for_each(|part| {
        emit(&format!(
            "cargo::rerun-if-changed={}",
            web.join(part).display()
        ))
    })?;
    pnpm(web, &["install", "--frozen-lockfile"])?;
    let target = dist.display().to_string();
    let build = [
        "exec",
        "vite",
        "build",
        "--emptyOutDir",
        "--outDir",
        &target,
    ];
    pnpm(web, &build)?;
    Ok(dist.to_path_buf())
}

/// Run pnpm in `web`, without a prompt.
fn pnpm(web: &Path, arguments: &[&str]) -> io::Result<()> {
    let mut command = Command::new("pnpm");
    command.current_dir(web).args(arguments).env("CI", "true");
    let status = command
        .status()
        .map_err(|error| Error::other(format!("cannot run pnpm ({error}): {REMEDY}")))?;
    if status.success() {
        return Ok(());
    }
    let failed = format!("pnpm could not build the dashboard ({status}): {REMEDY}");
    Err(Error::other(failed))
}

/// Add every file below `directory` to `table`, under `prefix`, in a stable order and never a
/// dotfile.
fn list(directory: &Path, prefix: &str, table: &mut String) -> io::Result<()> {
    let mut entries = fs::read_dir(directory)?.collect::<io::Result<Vec<_>>>()?;
    entries.sort_by_key(fs::DirEntry::file_name);
    entries
        .iter()
        .try_for_each(|entry| entry_into(&entry.path(), prefix, table))
}

/// Add the file or directory at `path` to `table`.
fn entry_into(path: &Path, prefix: &str, table: &mut String) -> io::Result<()> {
    let name = path.file_name().and_then(|name| name.to_str());
    let Some(name) = name.filter(|name| !name.starts_with('.')) else {
        return Ok(());
    };
    let key = format!("{prefix}{name}");
    if path.is_dir() {
        return list(path, &format!("{key}/"), table);
    }
    let source = path.display().to_string();
    writeln!(
        table,
        "    EmbeddedFile::new({key:?}, include_bytes!({source:?})),"
    )
    .map_err(Error::other)
}

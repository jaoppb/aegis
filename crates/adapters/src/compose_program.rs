//! Where the standalone `docker-compose` program is: on the `PATH`, else among the Docker CLI
//! plugins, which is the only place some distributions install it.

use std::ffi::OsStr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// The program's name.
const COMPOSE_PROGRAM: &str = "docker-compose";

/// Where the Docker CLI looks for plugins, after the user's own directory.
const PLUGIN_DIRECTORIES: [&str; 4] = [
    "/usr/local/lib/docker/cli-plugins",
    "/usr/local/libexec/docker/cli-plugins",
    "/usr/lib/docker/cli-plugins",
    "/usr/libexec/docker/cli-plugins",
];

/// `docker-compose` is in none of the places it is looked for.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{COMPOSE_PROGRAM} was not found in {searched}")]
pub struct ComposeMissing {
    searched: String,
}

/// The environment that decides where to look.
struct Places<'env> {
    path: Option<&'env OsStr>,
    config: Option<&'env OsStr>,
    home: Option<&'env OsStr>,
}

impl Places<'_> {
    /// The `PATH` entries, then the user's plugin directory, then the system ones.
    fn directories(&self) -> Vec<PathBuf> {
        let mut directories: Vec<PathBuf> = self
            .path
            .map(|path| std::env::split_paths(path).collect())
            .unwrap_or_default();
        let user = self.config.map(PathBuf::from);
        let fallback = || self.home.map(|home| Path::new(home).join(".docker"));
        let user = user.or_else(fallback);
        directories.extend(user.map(|user| user.join("cli-plugins")));
        directories.extend(PLUGIN_DIRECTORIES.map(PathBuf::from));
        directories
    }
}

fn is_executable(path: &Path) -> bool {
    let metadata = std::fs::metadata(path);
    metadata.is_ok_and(|found| found.is_file() && found.permissions().mode() & 0o111 != 0)
}

/// The first `docker-compose` of `directories`.
fn find_in(directories: &[PathBuf]) -> Result<PathBuf, ComposeMissing> {
    let candidates = directories
        .iter()
        .filter(|directory| !directory.as_os_str().is_empty())
        .map(|directory| directory.join(COMPOSE_PROGRAM));
    let found = candidates.into_iter().find(|path| is_executable(path));
    found.ok_or_else(|| ComposeMissing {
        searched: listed(directories),
    })
}

fn listed(directories: &[PathBuf]) -> String {
    let shown: Vec<String> = directories
        .iter()
        .map(|directory| directory.display().to_string())
        .collect();
    shown.join(", ")
}

/// The `docker-compose` program of this environment.
///
/// # Errors
///
/// Returns [`ComposeMissing`], naming the places searched, when it is in none of them.
pub fn find_compose_program() -> Result<String, ComposeMissing> {
    let [path, config, home] = ["PATH", "DOCKER_CONFIG", "HOME"].map(std::env::var_os);
    let places = Places {
        path: path.as_deref(),
        config: config.as_deref(),
        home: home.as_deref(),
    };
    let found = find_in(&places.directories())?;
    Ok(found.to_string_lossy().into_owned())
}

/// The `docker-compose` program, or its bare name when it was not found, so that running it says
/// it is missing.
#[must_use]
pub(crate) fn compose_program_or_name() -> String {
    find_compose_program().unwrap_or_else(|_| COMPOSE_PROGRAM.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::temp_root::TempRoot;

    fn program_in(directory: &Path) {
        std::fs::create_dir_all(directory).unwrap();
        let program = directory.join(COMPOSE_PROGRAM);
        std::fs::write(&program, "#!/bin/sh\n").unwrap();
        let executable = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(program, executable).unwrap();
    }

    fn places<'env>(path: &'env Path, config: &'env Path) -> Places<'env> {
        Places {
            path: Some(path.as_os_str()),
            config: Some(config.as_os_str()),
            home: None,
        }
    }

    #[test]
    fn compose_is_found_on_the_path_first() {
        let root = TempRoot::new("compose-path");
        let (path, config) = (root.join("bin"), root.join("config"));
        program_in(&path);
        program_in(&config.join("cli-plugins"));
        let found = find_in(&places(&path, &config).directories());
        assert_eq!(found, Ok(path.join(COMPOSE_PROGRAM)));
    }

    #[test]
    fn compose_is_found_in_a_plugin_directory_when_the_path_has_none() {
        let root = TempRoot::new("compose-plugin");
        let (path, config) = (root.join("bin"), root.join("config"));
        program_in(&config.join("cli-plugins"));
        let found = find_in(&places(&path, &config).directories());
        assert_eq!(found, Ok(config.join("cli-plugins").join(COMPOSE_PROGRAM)));
    }

    #[test]
    fn a_compose_that_is_nowhere_is_a_stated_error_naming_the_places() {
        let root = TempRoot::new("compose-none");
        let directories = [root.join("bin")];
        let error = find_in(&directories).unwrap_err().to_string();
        assert!(error.contains("docker-compose"), "{error}");
        assert!(error.contains("compose-none"), "{error}");
    }
}

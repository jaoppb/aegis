//! The file adapter of the [`Fingerprinting`] port: the configuration hash of each service the
//! last deploy of a project left, in the agent's state directory.
//!
//! The file is `<project>.hashes` with one `service=hash` line per service. It is not the marker
//! file, so `aegis markers` never lists it, and it holds no secret: a hash of a configuration is
//! all it keeps.

use std::path::{Path, PathBuf};

use aegis_application::{ConfigHash, Fingerprint, Fingerprinting, Fingerprints};
use aegis_domain::{ProjectName, ServiceName};

/// Keeps the fingerprints of the projects in a state directory.
#[derive(Debug, Clone)]
pub struct FingerprintFiles {
    state: PathBuf,
}

impl FingerprintFiles {
    /// Fingerprints kept in `state`.
    #[must_use]
    pub fn new<State: Into<PathBuf>>(state: State) -> Self {
        Self {
            state: state.into(),
        }
    }

    fn path(&self, project: &ProjectName) -> PathBuf {
        self.state.join(format!("{project}.hashes"))
    }
}

impl Fingerprinting for FingerprintFiles {
    async fn recorded(&self, project: &ProjectName) -> Fingerprints {
        let text = tokio::fs::read_to_string(self.path(project)).await;
        Fingerprints::new(
            text.iter()
                .flat_map(|text| text.lines())
                .filter_map(line)
                .collect(),
        )
    }

    async fn record(&self, project: &ProjectName, fingerprints: &Fingerprints) {
        let text: String = fingerprints.as_slice().iter().map(entry).collect();
        write(&self.state, self.path(project), text)
            .await
            .unwrap_or_default();
    }
}

fn entry(fingerprint: &Fingerprint) -> String {
    format!(
        "{}={}\n",
        fingerprint.service(),
        fingerprint.hash().as_str()
    )
}

fn line(text: &str) -> Option<Fingerprint> {
    let (service, hash) = text.split_once('=')?;
    Some(Fingerprint::new(
        ServiceName::new(service).ok()?,
        ConfigHash::new(hash).ok()?,
    ))
}

/// Write `text` to `path`, or delete the file when there is nothing to keep.
async fn write(state: &Path, path: PathBuf, text: String) -> Option<()> {
    if text.is_empty() {
        return tokio::fs::remove_file(path).await.ok();
    }
    tokio::fs::create_dir_all(state).await.ok()?;
    tokio::fs::write(path, text).await.ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fingerprints() -> Fingerprints {
        let hash = |text: &str| ConfigHash::new(text).unwrap();
        Fingerprints::new(vec![
            Fingerprint::new(ServiceName::new("web").unwrap(), hash("aaa")),
            Fingerprint::new(ServiceName::new("db").unwrap(), hash("bbb")),
        ])
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    async fn reads_back() {
        let state = std::env::temp_dir().join(format!("aegis-hashes-{}", std::process::id()));
        let files = FingerprintFiles::new(&state);
        let project = ProjectName::parse("aegis-web").unwrap();
        files.record(&project, &fingerprints()).await;
        assert_eq!(files.recorded(&project).await, fingerprints());
        files.record(&project, &Fingerprints::default()).await;
        assert_eq!(files.recorded(&project).await, Fingerprints::default());
        tokio::fs::remove_dir_all(state).await.ok();
    }

    async fn reads_nothing() {
        let files = FingerprintFiles::new("/nonexistent-aegis-state");
        let project = ProjectName::parse("aegis-web").unwrap();
        assert_eq!(files.recorded(&project).await, Fingerprints::default());
    }

    #[test]
    fn what_a_deploy_left_is_read_back() {
        runtime().block_on(reads_back());
    }

    #[test]
    fn a_project_without_a_file_has_no_fingerprints() {
        runtime().block_on(reads_nothing());
    }
}

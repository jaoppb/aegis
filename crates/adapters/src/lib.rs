//! Aegis adapters layer: the `std::fs` repository reader and the YAML and TOML parsers that
//! implement the application ports.

pub mod allowlist;
pub mod api;
mod applying_compose;
pub mod cli;
pub mod compare;
pub mod compose;
mod compose_program;
mod decrypting;
mod discarding_teardown;
mod docker_backup;
mod docker_census;
mod docker_compose;
mod docker_containers;
mod docker_hosting;
mod docker_projects;
mod docker_rejoin;
mod docker_state;
/// The adapters' Docker Engine API client. Public only because the workspace lints forbid
/// crate-visible items in a private module: nothing in it can be built or called from outside.
#[doc(hidden)]
pub mod engine;
#[cfg(test)]
#[path = "../tests/fake_engine/mod.rs"]
pub mod fake_engine;
mod filesystem;
mod fingerprints;
mod fs_vault;
mod git;
mod git_publish;
mod github;
mod handing_off_compose;
mod handoff;
mod host_values;
pub(crate) mod http;
pub mod install;
mod link_watch;
pub mod logging;
pub mod markers;
pub mod operator;
mod own_names;
mod parser;
pub mod policy;
pub mod registry;
mod rejoining_compose;
mod rolling_back_compose;
mod secret_variable;
mod sidecar_compose;
pub mod sidecar_guard;
pub mod sops;
mod sops_decrypt;
mod sqlite_history;
mod startup;
pub mod tailscale;
#[cfg(test)]
#[path = "../tests/temp_root/mod.rs"]
pub mod temp_root;
pub mod tls;
mod tmpfs_store;
mod tokio_runtime;
mod whois;

pub use applying_compose::ApplyingCompose;
pub use compose_program::{ComposeMissing, compose_program_or_name, find_compose_program};
pub use decrypting::{DecryptingCompose, SecretPorts};
pub use discarding_teardown::DiscardingTeardown;
pub use docker_backup::DockerBackup;
pub use docker_census::DockerCensus;
pub use docker_compose::{COMPOSE_FILE, DockerCompose};
pub use docker_containers::{DockerContainers, pinned};
pub use docker_hosting::DockerHosting;
pub use docker_projects::{DockerProjects, DockerPurger};
pub use docker_rejoin::DockerRejoin;
pub use docker_state::DockerStateProbe;
pub use engine::{DockerEndpointError, docker_socket_from_environment};
pub use filesystem::FsRepo;
pub use fingerprints::FingerprintFiles;
pub use fs_vault::{FsVault, SPOOL_PREFIX, SystemCalendar};
pub use git::{GitCheckout, GitFollower, Remote, RemoteError};
pub use git_publish::GitPublisher;
pub use github::{GithubForge, GithubRepo, NotGithub};
pub use handing_off_compose::{HandingOffCompose, refuse_rolled_back};
pub use handoff::{HandoffError, handoff_from_arguments};
pub use host_values::{HostValueError, HostValues};
pub use http::BaseUrl;
pub use link_watch::{SysfsLink, until_lost};
pub use markers::{Cause, Kind, Marker, Markers};
pub use own_names::{Remembered, TailscaleStatus};
pub use parser::SerdeStackParser;
pub use registry::OciRegistry;
pub use rejoining_compose::RejoiningCompose;
pub use rolling_back_compose::{Guarded, RollingBackCompose};
pub use secret_variable::SecretVariable;
pub use sidecar_compose::{SidecarCompose, SidecarPorts};
pub use sops::SopsCheck;
pub use sops_decrypt::SopsDecrypt;
pub use sqlite_history::SqliteChronicle;
pub use startup::exit_code_of;
pub use tmpfs_store::TmpfsStore;
pub use tokio_runtime::{TokioClock, TokioProcess, TokioRunner};
pub use whois::TailscaleWhois;

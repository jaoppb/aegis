//! Aegis adapters layer: the `std::fs` repository reader and the YAML and TOML parsers that
//! implement the application ports.

pub mod allowlist;
pub mod api;
pub mod bootstrap;
pub mod cli;
pub mod compose;
mod decrypting;
mod docker_compose;
mod docker_projects;
mod docker_rejoin;
mod docker_state;
mod filesystem;
mod git;
mod host_values;
pub(crate) mod http;
mod link_watch;
pub mod operator;
mod parser;
pub mod policy;
mod rejoining_compose;
mod sidecar_compose;
pub mod sidecar_guard;
pub mod sops;
mod sops_decrypt;
pub mod tailscale;
mod tmpfs_store;
mod tokio_runtime;
mod whois;

pub use decrypting::{DecryptingCompose, SecretPorts};
pub use docker_compose::DockerCompose;
pub use docker_projects::{DockerProjects, DockerPurger};
pub use docker_rejoin::DockerRejoin;
pub use docker_state::DockerStateProbe;
pub use filesystem::FsRepo;
pub use git::{GitCheckout, GitFollower, Remote, RemoteError};
pub use host_values::{HostValueError, HostValues};
pub use http::BaseUrl;
pub use link_watch::{SysfsLink, until_lost};
pub use parser::SerdeStackParser;
pub use rejoining_compose::RejoiningCompose;
pub use sidecar_compose::{SidecarCompose, SidecarPorts};
pub use sops::SopsCheck;
pub use sops_decrypt::SopsDecrypt;
pub use tmpfs_store::TmpfsStore;
pub use tokio_runtime::{TokioClock, TokioProcess, TokioRunner};
pub use whois::TailscaleWhois;

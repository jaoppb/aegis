//! Aegis domain layer: the desired state a repository declares.
//!
//! The domain is pure. It holds validated value types, the compose summary the validation rules
//! reason about and the stack policy, and knows nothing about files, wire formats or processes.

pub mod backup;
pub mod compose;
pub mod deployment;
pub mod grant;
pub mod image;
pub mod peer;
pub mod pins;
pub mod policy;
pub mod removal;
pub mod state;
pub mod updates;
pub mod value;
pub mod violation;

pub use backup::{
    Archive, Archives, ArgWord, Argv, BackupPolicy, BackupStatus, Consistency, Interval, Keep,
    Moment, PreCommand, Punctuality, Recipient, Recipients, Schedule, Snapshot, Stopping,
    VolumeNames,
};
pub use compose::{
    Access, AdditionalContexts, Build, ComposeSummary, EnvFile, EnvFiles, Environment,
    FileReference, Mount, MountedSecrets, Mounts, Networking, Presence, Privileges, ReferenceKind,
    ReferencedFiles, SecretFile, SecretFiles, Service, ServiceSource, Services, Setting,
    VariableSecrets, Volumes,
};
pub use deployment::{
    CommitSha, Deployment, Detail, HostNames, Origin, ProjectName, Report, ReservedStacks,
    StackReport, StackReports,
};
pub use grant::{
    Capabilities, Capability, Ceiling, Device, Devices, Elevation, Grant, ServiceGrant,
    ServiceGrants,
};
pub use image::{
    Digest, Image, ImageAddress, RegistryHost, Repository, TagName, TagNames, Unchecked, retarget,
};
pub use peer::{AegisRole, Login, Logins, PeerIdentity};
pub use pins::{ImagePins, Sidecar, pinned_image};
pub use policy::{
    CertExport, CertOwner, Cidrs, ExitNode, FirewallMode, PathHandling, Route, Routes,
    ServiceNames, StackPolicy, StackState, TailnetNode, TailnetNodes, TailnetTags, TunnelMode,
};
pub use removal::{
    HostPaths, Leftover, Leftovers, NodeLabels, ProjectNames, Remains, Tombstone, TombstoneError,
    exposed_nodes, mounted_paths,
};
pub use state::{
    DesiredState, Host, Hosts, Stack, StackDefinition, StackIdentity, StackKind, Stacks,
};
pub use updates::{
    CommitMode, Selection, ServiceRule, ServiceRules, TagPattern, UpdateLevel, UpdatePolicy,
    UpdateRule, VersionRange,
};
pub use value::{
    Cidr, ComposeSource, ContainerPath, DeclaredPath, HostName, HostPath, ImageRef, KeyPath, Line,
    NodeLabel, Place, Port, RepoPath, RoutePath, Secret, SecretName, ServiceName, SlotName,
    StackName, TailnetName, TailnetTag, ValueError, VariableName, VariableValue, VolumeName,
};
pub use violation::{FileRole, Location, Problem, Rejection, Rejections, Violation, Violations};

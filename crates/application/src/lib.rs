//! Aegis application layer: the ports the adapters implement, the repository loader and the
//! validation rules built on them. It does no IO.

pub mod access;
pub mod approval;
pub mod backup;
pub mod backup_duty;
pub mod bump;
pub mod certs;
pub mod clock;
mod commit_files;
pub mod deploy;
pub mod drift;
pub mod edit;
pub mod enroll;
pub mod events;
pub mod execute;
pub mod fleet;
pub mod forge;
pub mod handoff;
pub mod history;
pub mod install;
pub mod link;
pub mod loader;
pub mod mint_limit;
pub mod nodes;
pub mod outcome;
pub mod own_names;
pub mod owner;
pub mod parse;
pub mod pin_edit;
pub mod pin_updates;
pub mod placement;
pub mod poll;
pub mod privilege;
pub mod process;
pub mod progress;
pub mod purge;
pub mod reconcile;
pub mod record;
pub mod recovery;
pub mod rejoin;
pub mod removal;
pub mod render;
pub mod rendering;
pub mod reserved;
pub mod restore;
pub mod secrets;
pub mod service_state;
pub mod sidecar;
pub mod source;
pub mod syncer;
pub mod tagging;
pub mod tailnet;
pub mod updates;
pub mod userspace;
pub mod validate;

pub use access::{AccessError, Admit, Authorizer, Caller, PeerAddress, WhoIs, WhoIsError};
pub use approval::{
    Approval, Approvals, Ledger, Placement, Reach, RouteLedger, Standing, Waiting, Waitings,
};
pub use backup::{
    ArchiveJob, BackupDocker, Backups, Calendar, Failure, RETRY_AFTER, Subject, Tended, Vault,
    VolumeSource,
};
pub use backup_duty::{Duty, Failures, Round, StackBackup, StackBackups};
pub use bump::{BumpOutcome, BumpPorts, Bumper, Bumps, PinBump, PinBumps, StackBump};
pub use clock::{Clock, Elapsed};
pub use commit_files::CommitFiles;
pub use deploy::{
    BuiltServices, Checkout, ComposeError, ComposeRunner, DeployRequest, Environment, ExtraFiles,
    Extras, GitError, Target, Upstream,
};
pub use drift::{
    Census, ConfigHash, Container, Declarations, Declared, Difference, Divergence, Divergences,
    Fingerprint, Fingerprinting, Fingerprints, Inventory, Probe, RecordingCompose, compare,
};
pub use edit::{EditError, ImageEdit};
pub use enroll::{
    Enroller, EnrollmentRequest, Grant, SidecarEnroller, SidecarIdentity, StateLocation,
    StateProbe, TailnetNames,
};
pub use events::{
    ApprovalEvent, Count, Event, Events, FailureKind, InstallEvent, LookEvent, PurgeKind, Quiet,
    ReconcileEvent, RecordKind, RenderEvent, SkipKind, SweepSkip, SyncEvent, TailnetEvent,
    UpdateEvent,
};
pub use execute::{Execute, Executor};
pub use fleet::{Fleet, Goal, Invalid, Notice, Observation, Order, Unsyncable};
pub use forge::{
    BranchName, Change, CommitMessage, Description, Forge, ForgeError, Merging, Proposal,
    Publisher, PullNode, PullNumber, PullRequest, PullUrl, Replacement, Replacements, Title,
};
pub use handoff::{
    Containers, HEALTHY_STREAK, Health, Hosting, ImageReference, Images, PROBE_ATTEMPTS,
    PROBE_INTERVAL, ServiceImage, Upgrade, Upgraded, await_healthy,
};
pub use history::{
    Chronicle, Ending, Entries, Entry, Happening, HistoryError, Leaf, Page, Place, Sieve, Timing,
    Took,
};
pub use install::{
    ACCOUNT_NAME, AccountPolicy, AgeRecipient, AgentAccount, AgentEndpoint, AgentEndpoints,
    AgentUrl, CONTAINER_HOME, CREATE_COMMAND, ControllerChoice, ControllerSetup, ControllerUrl,
    CreateUser, Existing, FileText, Fix, Fixes, Handover, HostAccount, HostFiles, HostIdentity,
    HostKey, HostSide, HostVariables, ImageTag, Install, InstallError, InstallPlan, InstallReport,
    Joined, Outcomes, RenderedFile, RepoUrl, RootlessDaemon, STATE_ROOT, SecretEncryptor, Sources,
    StackOutcome, StackRunner, Written,
};
pub use link::{LinkWatch, Presence, TailnetLink};
pub use loader::load_desired_state;
pub use mint_limit::{Allowance, Exceeded, MintLimiter, MintLimits, Minting, Scope};
pub use nodes::{AegisNodes, NodeKeys, NodeSeat};
pub use outcome::Outcome;
pub use own_names::{OwnName, OwnNameSource, OwnNames, OwnNamesError};
pub use owner::{GroupId, OwnerId};
pub use parse::{ParseError, StackParser};
pub use pin_edit::{PinEdit, PinEditError};
pub use pin_updates::{PinFinding, PinFindings, PinHome, StackSite};
pub use placement::{Misplaced, check_enrollment, knows_stack, node_count, purges_node};
pub use poll::{Observe, Poller};
pub use privilege::enforce_ceiling;
pub use process::{Exit, Printed, Process, ProcessOutput, ProcessRequest, Program, Surroundings};
pub use progress::{Progress, Silent, Step};
pub use purge::{OrphanSweep, Purge, Removal, Remover, Retain};
pub use reconcile::{Reconcile, ReconcileError, ReconcilePorts, Reconciler, Repository};
pub use record::{Changes, InstallRecord, InstallRecords, RecordError, no_credentials};
pub use recovery::{Applied, Interruptions, Recovery};
pub use rejoin::Rejoin;
pub use removal::{NodeDeleter, Projects, Purger, Refusal, SafePath, Teardown};
pub use render::RUNTIME_DIRECTORY;
pub use rendering::{
    RecordState, Render, RenderError, RenderHost, RenderReport, Rendered, RenderedStacks,
};
pub use restore::{
    Content, Listing, Patience, RestoreDocker, RestoreError, RestorePorts, RestoreTarget,
    RestoreTicket, RestoreVerdict, Restorer,
};
pub use secrets::{DecryptError, Leftovers, SecretDecryptor, SecretStore, Slot, StoreError};
pub use service_state::{
    ExitCode, ServiceChecked, ServiceState, ServiceStates, ServiceStatus, ServiceStatuses,
};
pub use sidecar::{
    Caddyfile, Exposure, FORWARD_IPV4, FORWARD_IPV6, KEY_VARIABLE, KeyUse, OverrideYaml,
    PINNED_IMAGES, RenderedSidecar, SIDECAR_CAPABILITY, STATE_DIRECTORY, STATE_FILE, STATE_VOLUME,
    SidecarImages, SidecarSpec, TAILSCALE_IMAGE, TUN_DEVICE, TaggedNode, is_sidecar_service,
    is_sidecar_volume, key_variable_of, sidecar_privileges, state_volume_of, tailscale_service_of,
};
pub use source::{DirEntry, EntryKind, EntryName, Reason, RepoSource, SourceError};
pub use syncer::{
    AgentCalls, Answer, Assignment, CallFailure, Claims, Confirmed, Reconciliation, Setback,
    Synced, SyncedHosts, Syncer, Tasks,
};
pub use tagging::{
    CarriedTags, DeviceTagging, TagChange, TagDrift, TagDrifts, TagFault, TaggedDevice,
    TaggedDevices, Tagging,
};
pub use tailnet::{
    AuthKey, DeviceId, DeviceRef, EnrollError, Enrolled, Enrollment, KeyMinter, NodeRemover,
    StateVolume, TagError, TailnetCause, TailnetError,
};
pub use updates::{Finding, Findings, Registry, RegistryError, Site, UpdateScan, Verdict};
pub use validate::{EncryptionCheck, validate_desired_state};

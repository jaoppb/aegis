//! The install record on disk: `install.toml` in the stacks directory, a TOML file that rejects
//! unknown fields and never holds the OAuth credentials.

use std::path::{Path, PathBuf};

use aegis_application::{
    AgentEndpoint, AgentEndpoints, BootstrapPlan, ControllerChoice, ControllerSetup, ControllerUrl,
    ImageTag, InstallRecord, InstallRecords, Reason, RecordError, RepoUrl, Sources, no_credentials,
};
use aegis_domain::{HostName, HostPath, Login, Logins, TailnetTags, ValueError};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;

/// The file of the record, directly in the stacks directory (not in `aegis/`, which is committed).
pub const RECORD_FILE: &str = "install.toml";

/// The only version of the schema this binary reads and writes.
const VERSION: u32 = 1;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordFile {
    version: u32,
    install: InstallTable,
    source: SourceTable,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    controller: Option<ControllerTable>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct InstallTable {
    host: String,
    image_tag: String,
    /// Absent in a record an earlier `aegis install` wrote: the default state directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    state: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SourceTable {
    repo: String,
    controller: String,
    checkout: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ssh_key_dir: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ControllerTable {
    #[serde(default)]
    agents: Vec<String>,
    #[serde(default)]
    enroll_tags: Vec<String>,
    #[serde(default)]
    operators: Vec<String>,
}

fn install_of(plan: &BootstrapPlan) -> InstallTable {
    InstallTable {
        host: plan.host().to_string(),
        image_tag: plan.image().to_string(),
        state: Some(plan.sources().state().as_str().to_owned()),
    }
}

fn source_of(plan: &BootstrapPlan) -> SourceTable {
    let sources = plan.sources();
    SourceTable {
        repo: sources.repo().as_str().to_owned(),
        controller: sources.controller().as_str().to_owned(),
        checkout: sources.checkout().as_str().to_owned(),
        ssh_key_dir: sources.ssh_key_dir().map(|path| path.as_str().to_owned()),
    }
}

fn controller_table(setup: &ControllerSetup) -> ControllerTable {
    let tags = setup.enroll_tags();
    ControllerTable {
        agents: setup.agents().iter().map(AgentEndpoint::entry).collect(),
        enroll_tags: tags.split(',').map(str::to_owned).collect(),
        operators: setup.operators().iter().map(Login::to_string).collect(),
    }
}

fn file_of(record: &InstallRecord) -> RecordFile {
    let plan = record.plan();
    let controller = match plan.controller() {
        ControllerChoice::Skip => None,
        ControllerChoice::Install(setup) => Some(controller_table(setup)),
    };
    RecordFile {
        version: VERSION,
        install: install_of(plan),
        source: source_of(plan),
        controller,
    }
}

fn sources_of(table: &SourceTable, install: &InstallTable) -> Result<Sources, ValueError> {
    let repo = RepoUrl::new(&table.repo)?;
    let controller = ControllerUrl::new(&table.controller)?;
    let sources = Sources::new(repo, controller, HostPath::new(&table.checkout)?);
    let sources = match &install.state {
        Some(state) => sources.with_state(HostPath::new(state)?),
        None => sources,
    };
    match &table.ssh_key_dir {
        Some(directory) => Ok(sources.with_ssh_key_dir(HostPath::new(directory)?)),
        None => Ok(sources),
    }
}

fn setup_of(table: &ControllerTable) -> Result<ControllerSetup, ValueError> {
    let tags = TailnetTags::parse_list(&table.enroll_tags.join(","))?;
    let agents = AgentEndpoints::parse_list(&table.agents.join(","))?;
    let operators = Logins::parse_list(&table.operators.join(","))?;
    let setup = ControllerSetup::new(no_credentials(), tags);
    Ok(setup.with_agents(agents).with_operators(operators))
}

fn plan_of(file: &RecordFile) -> Result<BootstrapPlan, ValueError> {
    let install = &file.install;
    let host = HostName::new(&install.host)?;
    let plan = BootstrapPlan::new(
        host,
        sources_of(&file.source, install)?,
        ImageTag::new(&install.image_tag)?,
    );
    let controller = file.controller.as_ref().map(setup_of).transpose()?;
    let choice = controller.map_or(ControllerChoice::Skip, ControllerChoice::Install);
    Ok(plan.with_controller(choice))
}

fn invalid(cause: &impl std::fmt::Display) -> RecordError {
    RecordError::Invalid(Reason::new(cause))
}

/// The record that `text` holds.
fn parse(text: &str) -> Result<InstallRecord, RecordError> {
    let file: RecordFile = toml::from_str(text).map_err(|failure| invalid(&failure))?;
    if file.version != VERSION {
        let reason = format!(
            "version {} is not supported (this aegis reads version {VERSION})",
            file.version
        );
        return Err(invalid(&reason));
    }
    let plan = plan_of(&file).map_err(|failure| invalid(&failure))?;
    Ok(InstallRecord::from_plan(&plan))
}

fn storage(failure: &std::io::Error) -> RecordError {
    RecordError::Storage(Reason::new(&failure.kind()))
}

/// The record file of a stacks directory.
#[derive(Debug, Clone)]
pub struct FileRecords {
    path: PathBuf,
}

impl FileRecords {
    /// The record kept in `stacks`.
    #[must_use]
    pub fn in_stacks(stacks: &Path) -> Self {
        Self {
            path: stacks.join(RECORD_FILE),
        }
    }
}

async fn replace(path: &Path, text: &str) -> Result<(), RecordError> {
    let failed = |failure: std::io::Error| storage(&failure);
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await.map_err(failed)?;
    }
    let temporary = path.with_extension("partial");
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o644)
        .open(&temporary)
        .await
        .map_err(failed)?;
    file.write_all(text.as_bytes()).await.map_err(failed)?;
    file.flush().await.map_err(failed)?;
    tokio::fs::rename(&temporary, path).await.map_err(failed)
}

impl InstallRecords for FileRecords {
    async fn load(&self) -> Result<Option<InstallRecord>, RecordError> {
        match tokio::fs::read_to_string(&self.path).await {
            Ok(text) => parse(&text).map(Some),
            Err(failure) if failure.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(failure) => Err(storage(&failure)),
        }
    }

    async fn save(&self, record: &InstallRecord) -> Result<(), RecordError> {
        let text = toml::to_string_pretty(&file_of(record)).map_err(|failure| invalid(&failure))?;
        replace(&self.path, &text).await
    }
}

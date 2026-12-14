//! The install record on disk: its schema, its round trip and what it refuses.

use std::path::{Path, PathBuf};

use aegis_adapters::bootstrap::{FileRecords, RECORD_FILE};
use aegis_application::{
    AgentEndpoints, BootstrapPlan, ControllerChoice, ControllerSetup, ControllerUrl, ImageTag,
    InstallRecord, InstallRecords, RecordError, RepoUrl, Sources, no_credentials,
};
use aegis_domain::{HostName, HostPath, Logins, TailnetTags};

fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    if dir.exists() {
        std::fs::remove_dir_all(&dir).unwrap();
    }
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn plan(controller: ControllerChoice) -> BootstrapPlan {
    let sources = Sources::new(
        RepoUrl::new("git@github.com:me/infra.git").unwrap(),
        ControllerUrl::new("http://jao-server-aegis-controller:7480").unwrap(),
        HostPath::new("/var/lib/aegis/repo").unwrap(),
    )
    .with_ssh_key_dir(HostPath::new("/var/lib/aegis/ssh").unwrap());
    let host = HostName::new("jao-server").unwrap();
    BootstrapPlan::new(host, sources, ImageTag::new("0.3.0").unwrap()).with_controller(controller)
}

fn controller() -> ControllerChoice {
    let credentials =
        aegis_domain::Secret::new("AEGIS_TS_CLIENT_SECRET=tskey-client-oauth-secret\n");
    let tags = TailnetTags::parse_list("tag:app,tag:db").unwrap();
    let agents = AgentEndpoints::parse_list("other=http://other-aegis-agent:7480").unwrap();
    let operators = Logins::parse_list("ada@example.com").unwrap();
    let setup = ControllerSetup::new(credentials, tags)
        .with_agents(agents)
        .with_operators(operators);
    ControllerChoice::Install(setup)
}

#[tokio::test]
async fn a_record_is_read_back_as_it_was_written() {
    let stacks = scratch("record-round-trip");
    let records = FileRecords::in_stacks(&stacks);
    let record = InstallRecord::of(&plan(controller()));
    records.save(&record).await.unwrap();
    assert_eq!(records.load().await.unwrap(), Some(record));
}

#[tokio::test]
async fn the_record_lives_next_to_the_aegis_directory_and_holds_no_credentials() {
    let stacks = scratch("record-secret-free");
    let records = FileRecords::in_stacks(&stacks);
    records
        .save(&InstallRecord::of(&plan(controller())))
        .await
        .unwrap();
    let text = std::fs::read_to_string(stacks.join(RECORD_FILE)).unwrap();
    assert!(text.contains("version = 1"));
    assert!(text.contains("[install]") && text.contains("[controller]"));
    assert!(!text.contains("tskey") && !text.contains("AEGIS_TS_CLIENT"));
    assert_eq!(no_credentials().expose(), "");
}

#[tokio::test]
async fn no_record_is_none() {
    let stacks = scratch("record-missing");
    let loaded = FileRecords::in_stacks(&stacks).load().await.unwrap();
    assert_eq!(loaded, None);
}

#[tokio::test]
async fn an_agent_only_record_has_no_controller() {
    let stacks = scratch("record-agent-only");
    let records = FileRecords::in_stacks(&stacks);
    let record = InstallRecord::of(&plan(ControllerChoice::Skip));
    records.save(&record).await.unwrap();
    let loaded = records.load().await.unwrap().unwrap();
    assert_eq!(loaded.plan().controller(), &ControllerChoice::Skip);
}

async fn refused(name: &str, text: &str) -> RecordError {
    let stacks = scratch(name);
    std::fs::write(stacks.join(RECORD_FILE), text).unwrap();
    FileRecords::in_stacks(&stacks).load().await.unwrap_err()
}

const VALID: &str = "version = 1\n[install]\nhost = \"h\"\nrepo = \"git@host:r.git\"\n\
                     controller = \"http://c:7480\"\ncheckout = \"/c\"\nimage_tag = \"0.3.0\"\n";

#[tokio::test]
async fn an_unknown_field_is_refused() {
    let error = refused("record-unknown", &format!("{VALID}surprise = 1\n")).await;
    assert!(matches!(error, RecordError::Invalid(_)), "{error}");
}

#[tokio::test]
async fn an_unknown_version_is_refused() {
    let text = VALID.replace("version = 1", "version = 2");
    let error = refused("record-version", &text).await;
    assert!(error.to_string().contains("version 2"), "{error}");
}

#[tokio::test]
async fn an_invalid_value_is_refused() {
    let text = VALID.replace("\"h\"", "\"Not A Host\"");
    let error = refused("record-invalid", &text).await;
    assert!(matches!(error, RecordError::Invalid(_)), "{error}");
}

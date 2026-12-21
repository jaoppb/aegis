//! The install record on disk: its schema, its round trip and what it refuses.

use std::path::{Path, PathBuf};

use aegis_adapters::install::{FileRecords, RECORD_FILE};
use aegis_application::{
    AgentEndpoints, ControllerChoice, ControllerSetup, ControllerUrl, ImageTag, InstallPlan,
    InstallRecord, InstallRecords, RecordError, RepoUrl, Sources,
};
use aegis_domain::{HostName, HostPath, Logins, TailnetTags};

#[cfg(test)]
fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    block_on(tokio::fs::remove_dir_all(&dir)).ok();
    block_on(tokio::fs::create_dir_all(&dir)).unwrap();
    dir
}

#[cfg(test)]
fn plan(controller: ControllerChoice) -> InstallPlan {
    let sources = Sources::new(
        RepoUrl::new("git@github.com:me/infra.git").unwrap(),
        ControllerUrl::new("https://jao-server-aegis-controller.tailnet.ts.net:7480").unwrap(),
        HostPath::new("/var/lib/aegis/repo").unwrap(),
    )
    .with_ssh_key_dir(HostPath::new("/var/lib/aegis/ssh").unwrap());
    let host = HostName::new("jao-server").unwrap();
    InstallPlan::new(host, sources, ImageTag::new("0.3.0").unwrap()).with_controller(controller)
}

#[cfg(test)]
fn controller() -> ControllerChoice {
    let credentials =
        aegis_domain::Secret::new("AEGIS_TS_CLIENT_SECRET=tskey-client-oauth-secret\n");
    let tags = TailnetTags::parse_list("tag:app,tag:db").unwrap();
    let agents =
        AgentEndpoints::parse_list("other=https://other-aegis-agent.tailnet.ts.net:7480").unwrap();
    let operators = Logins::parse_list("ada@example.com").unwrap();
    let setup = ControllerSetup::new(credentials, tags)
        .with_agents(agents)
        .with_operators(operators);
    ControllerChoice::Install(setup)
}

#[cfg(test)]
fn block_on<Output>(future: impl std::future::Future<Output = Output>) -> Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    runtime.block_on(future)
}

#[cfg(test)]
fn saved(records: &FileRecords, record: &InstallRecord) {
    block_on(records.save(record)).unwrap();
}

#[cfg(test)]
fn loaded(records: &FileRecords) -> Result<Option<InstallRecord>, RecordError> {
    block_on(records.load())
}

#[cfg(test)]
fn refused(name: &str, text: &str) -> RecordError {
    let stacks = scratch(name);
    block_on(tokio::fs::write(stacks.join(RECORD_FILE), text)).unwrap();
    loaded(&FileRecords::in_stacks(&stacks)).unwrap_err()
}

#[cfg(test)]
const VALID: &str = "version = 1\n[install]\nhost = \"h\"\nimage_tag = \"0.3.0\"\n[source]\nrepo = \"git@host:r.git\"\n\
                     controller = \"https://c:7480\"\ncheckout = \"/c\"\n";

#[cfg(test)]
mod cases {
    use super::*;

    #[test]
    fn a_record_is_read_back_as_it_was_written() {
        let records = FileRecords::in_stacks(&scratch("record-round-trip"));
        let record = InstallRecord::from_plan(&plan(controller()));
        saved(&records, &record);
        assert_eq!(loaded(&records).unwrap(), Some(record));
    }

    #[test]
    fn the_record_lives_next_to_the_aegis_directory_and_holds_no_credentials() {
        let stacks = scratch("record-secret-free");
        saved(
            &FileRecords::in_stacks(&stacks),
            &InstallRecord::from_plan(&plan(controller())),
        );
        let text = block_on(tokio::fs::read_to_string(stacks.join(RECORD_FILE))).unwrap();
        assert!(text.contains("version = 1"));
        assert!(
            text.contains("[install]")
                && text.contains("[source]")
                && text.contains("[controller]")
        );
        assert!(!text.contains("tskey") && !text.contains("AEGIS_TS_CLIENT"));
    }

    #[test]
    fn the_state_directory_of_the_agent_is_kept_in_the_record() {
        let stacks = scratch("record-state");
        let sources = plan(ControllerChoice::Skip).sources().clone();
        let sources = sources.with_state(HostPath::new("/srv/aegis-state").unwrap());
        let moved = plan(ControllerChoice::Skip);
        let moved = InstallPlan::new(moved.host().clone(), sources, moved.image().clone());
        let records = FileRecords::in_stacks(&stacks);
        saved(&records, &InstallRecord::from_plan(&moved));
        let text = block_on(tokio::fs::read_to_string(stacks.join(RECORD_FILE))).unwrap();
        assert!(text.contains("state = \"/srv/aegis-state\""), "{text}");
        let read = loaded(&records).unwrap().unwrap();
        assert_eq!(read.plan().sources().state().as_str(), "/srv/aegis-state");
    }

    #[test]
    fn a_record_from_before_the_state_directory_reads_as_the_default() {
        let stacks = scratch("record-before-state");
        block_on(tokio::fs::write(stacks.join(RECORD_FILE), VALID)).unwrap();
        let read = loaded(&FileRecords::in_stacks(&stacks)).unwrap().unwrap();
        assert_eq!(
            read.plan().sources().state().as_str(),
            "/var/lib/aegis/state"
        );
    }

    #[test]
    fn no_record_is_none() {
        let records = FileRecords::in_stacks(&scratch("record-missing"));
        assert_eq!(loaded(&records).unwrap(), None);
    }

    #[test]
    fn an_agent_only_record_has_no_controller() {
        let records = FileRecords::in_stacks(&scratch("record-agent-only"));
        let record = InstallRecord::from_plan(&plan(ControllerChoice::Skip));
        saved(&records, &record);
        let read = loaded(&records).unwrap().unwrap();
        assert_eq!(read.plan().controller(), &ControllerChoice::Skip);
    }

    #[test]
    fn an_unknown_field_is_refused() {
        let error = refused("record-unknown", &format!("{VALID}surprise = 1\n"));
        assert!(matches!(error, RecordError::Invalid(_)), "{error}");
    }

    #[test]
    fn an_unknown_version_is_refused() {
        let error = refused(
            "record-version",
            &VALID.replace("version = 1", "version = 2"),
        );
        assert!(error.to_string().contains("version 2"), "{error}");
    }

    #[test]
    fn an_invalid_value_is_refused() {
        let error = refused("record-invalid", &VALID.replace("\"h\"", "\"Not A Host\""));
        assert!(matches!(error, RecordError::Invalid(_)), "{error}");
    }
}

//! The render use case against in-memory fakes of its ports.

use std::future::{Future, ready};
use std::sync::Mutex;

use aegis_application::{
    AgeRecipient, AgentAccount, BootstrapError, BootstrapPlan, ControllerChoice, ControllerSetup,
    ControllerUrl, CreateUser, Existing, Fixes, GroupId, HostAccount, HostFiles, HostKey, ImageTag,
    InstallRecord, InstallRecords, OwnerId, Reason, RecordError, RecordState, Render, RenderError,
    RenderHost, RenderedFile, RepoUrl, Sources, Written, no_credentials,
};
use aegis_domain::{HostName, HostPath, ImagePins, RepoPath, TailnetTags};

const RECIPIENT: &str = "age1ql3z7hjy54pw3hyww5ayyfg7zqgvc7w3j2elw8zmrj2kg5sfn9aqmcac8p";

#[derive(Default)]
struct Host {
    missing: Vec<&'static str>,
    no_account: bool,
    written: Mutex<Vec<(String, Existing)>>,
    unchanged: bool,
}

impl HostFiles for &Host {
    fn ensure_age_key(&self) -> impl Future<Output = Result<HostKey, BootstrapError>> + Send {
        ready(Err(BootstrapError::AgeKey(Reason::new(
            &"render never creates one",
        ))))
    }

    fn ensure_checkout(
        &self,
        _repo: &RepoUrl,
    ) -> impl Future<Output = Result<(), BootstrapError>> + Send {
        ready(Err(BootstrapError::Checkout(Reason::new(
            &"render never clones",
        ))))
    }

    fn fleet_images(&self) -> impl Future<Output = Result<ImagePins, BootstrapError>> + Send {
        ready(Ok(ImagePins::none()))
    }

    fn write(
        &self,
        file: &RenderedFile,
        existing: Existing,
    ) -> impl Future<Output = Result<Written, BootstrapError>> + Send {
        let path = file.path().to_string();
        self.written.lock().unwrap().push((path, existing));
        let outcome = if self.unchanged {
            Written::Unchanged
        } else {
            Written::Changed
        };
        ready(Ok(outcome))
    }
}

impl HostAccount for &Host {
    fn account(
        &self,
        create: CreateUser,
    ) -> impl Future<Output = Result<AgentAccount, BootstrapError>> + Send {
        assert_eq!(create, CreateUser::Refuse, "render never creates the user");
        let account = AgentAccount::new(OwnerId::new(964), GroupId::new(964), GroupId::new(963));
        ready(if self.no_account {
            Err(BootstrapError::NoAccount)
        } else {
            Ok(account)
        })
    }

    fn fixes(
        &self,
        _account: &AgentAccount,
    ) -> impl Future<Output = Result<Fixes, BootstrapError>> + Send {
        ready(Ok(Fixes::none()))
    }

    fn apply(
        &self,
        _fixes: &Fixes,
        _account: &AgentAccount,
    ) -> impl Future<Output = Result<(), BootstrapError>> + Send {
        ready(Ok(()))
    }

    fn hand_over(
        &self,
        _account: &AgentAccount,
    ) -> impl Future<Output = Result<(), BootstrapError>> + Send {
        ready(Ok(()))
    }
}

impl RenderHost for &Host {
    fn age_key(&self) -> impl Future<Output = Result<HostKey, BootstrapError>> + Send {
        let path = HostPath::new("/var/lib/aegis/home/.config/sops/age/keys.txt").unwrap();
        ready(Ok(HostKey::new(
            AgeRecipient::new(RECIPIENT).unwrap(),
            path,
        )))
    }

    fn has_file(
        &self,
        path: &RepoPath,
    ) -> impl Future<Output = Result<bool, BootstrapError>> + Send {
        ready(Ok(!self.missing.contains(&path.as_str())))
    }
}

#[derive(Default)]
struct Records {
    saved: Mutex<Vec<InstallRecord>>,
}

impl InstallRecords for &Records {
    fn load(&self) -> impl Future<Output = Result<Option<InstallRecord>, RecordError>> + Send {
        ready(Ok(None))
    }

    fn save(&self, record: &InstallRecord) -> impl Future<Output = Result<(), RecordError>> + Send {
        self.saved.lock().unwrap().push(record.clone());
        ready(Ok(()))
    }
}

fn plan(controller: ControllerChoice) -> BootstrapPlan {
    let sources = Sources::new(
        RepoUrl::new("git@github.com:me/infra.git").unwrap(),
        ControllerUrl::new("http://jao-server-aegis-controller:7480").unwrap(),
        HostPath::new("/var/lib/aegis/repo").unwrap(),
    );
    let host = HostName::new("jao-server").unwrap();
    BootstrapPlan::new(host, sources, ImageTag::new("0.3.0").unwrap()).with_controller(controller)
}

fn with_controller() -> ControllerChoice {
    let tags = TailnetTags::parse_list("tag:app").unwrap();
    ControllerChoice::Install(ControllerSetup::new(no_credentials(), tags))
}

#[tokio::test]
async fn render_writes_only_the_compose_files_and_creates_the_record() {
    let (host, records) = (Host::default(), Records::default());
    let render = Render::new(&host, &records);
    let report = render.run(&plan(with_controller()), None).await.unwrap();
    let written = host.written.lock().unwrap().clone();
    let paths: Vec<&str> = written.iter().map(|file| file.0.as_str()).collect();
    assert_eq!(
        paths,
        ["aegis/controller/compose.yaml", "aegis/agent/compose.yaml"]
    );
    assert!(written.iter().all(|file| file.1 == Existing::Replace));
    assert_eq!(report.record(), &RecordState::Created);
    assert_eq!(records.saved.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_render_that_changes_nothing_says_so_and_keeps_the_record() {
    let host = Host {
        unchanged: true,
        ..Host::default()
    };
    let records = Records::default();
    let plan = plan(ControllerChoice::Skip);
    let previous = InstallRecord::of(&plan);
    let render = Render::new(&host, &records);
    let report = render.run(&plan, Some(&previous)).await.unwrap();
    assert!(report.is_noop());
    assert_eq!(report.to_string(), "nothing to do\n");
    assert!(records.saved.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_changed_setting_rewrites_the_record_and_is_named() {
    let (host, records) = (Host::default(), Records::default());
    let previous = InstallRecord::of(&plan(ControllerChoice::Skip));
    let render = Render::new(&host, &records);
    let report = render.run(&plan(with_controller()), Some(&previous)).await;
    let RecordState::Updated(changes) = report.unwrap().record().clone() else {
        panic!("the record is updated");
    };
    assert_eq!(changes.to_string(), "with_controller");
    assert_eq!(records.saved.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_missing_controller_env_sends_the_person_to_install() {
    let host = Host {
        missing: vec!["aegis/controller/controller.env"],
        ..Host::default()
    };
    let records = Records::default();
    let error = Render::new(&host, &records)
        .run(&plan(with_controller()), None)
        .await
        .unwrap_err();
    assert!(matches!(error, RenderError::NotInstalled(_)), "{error}");
    assert!(error.to_string().contains("aegis install"));
    assert!(records.saved.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_missing_aegis_user_sends_the_person_to_install() {
    let host = Host {
        no_account: true,
        ..Host::default()
    };
    let records = Records::default();
    let error = Render::new(&host, &records)
        .run(&plan(ControllerChoice::Skip), None)
        .await
        .unwrap_err();
    assert!(matches!(error, RenderError::NotInstalled(_)), "{error}");
    assert!(host.written.lock().unwrap().is_empty());
}

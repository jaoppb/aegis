//! The render use case against in-memory fakes of its ports.

use std::future::{Future, ready};
use std::sync::Mutex;

use aegis_application::{
    AgeRecipient, AgentAccount, ControllerChoice, ControllerSetup, ControllerUrl, CreateUser,
    Event, Events, Existing, Fixes, GroupId, HostAccount, HostFiles, HostKey, ImageTag,
    InstallError, InstallPlan, InstallRecord, InstallRecords, OwnerId, Reason, RecordError,
    RecordKind, RecordState, Render, RenderError, RenderEvent, RenderHost, RenderReport,
    RenderedFile, RepoUrl, Sources, Written, no_credentials,
};
use aegis_domain::{HostName, HostPath, ImagePins, RepoPath, TailnetTags};

#[cfg(test)]
const RECIPIENT: &str = "age1ql3z7hjy54pw3hyww5ayyfg7zqgvc7w3j2elw8zmrj2kg5sfn9aqmcac8p";

#[cfg(test)]
#[derive(Default)]
struct Host {
    missing: Vec<&'static str>,
    no_account: Option<InstallError>,
    written: Mutex<Vec<(String, Existing)>>,
    texts: Mutex<Vec<String>>,
    outcome: Option<Written>,
    saved: Mutex<Vec<InstallRecord>>,
}

#[cfg(test)]
impl HostFiles for &Host {
    fn ensure_age_key(&self) -> impl Future<Output = Result<HostKey, InstallError>> + Send {
        ready(Err(InstallError::AgeKey(Reason::new(
            &"render never creates one",
        ))))
    }

    #[cfg(test)]
    fn ensure_checkout(
        &self,
        _repo: &RepoUrl,
    ) -> impl Future<Output = Result<(), InstallError>> + Send {
        ready(Err(InstallError::Checkout(Reason::new(
            &"render never clones",
        ))))
    }

    #[cfg(test)]
    fn fleet_images(&self) -> impl Future<Output = Result<ImagePins, InstallError>> + Send {
        ready(Ok(ImagePins::none()))
    }

    #[cfg(test)]
    fn write(
        &self,
        file: &RenderedFile,
        existing: Existing,
    ) -> impl Future<Output = Result<Written, InstallError>> + Send {
        let path = file.path().to_string();
        self.written.lock().unwrap().push((path, existing));
        self.texts
            .lock()
            .unwrap()
            .push(file.text().as_str().to_owned());
        ready(Ok(self.outcome.unwrap_or(Written::Changed)))
    }
}

#[cfg(test)]
impl HostAccount for &Host {
    fn account(
        &self,
        create: CreateUser,
    ) -> impl Future<Output = Result<AgentAccount, InstallError>> + Send {
        assert_eq!(create, CreateUser::Refuse, "render never creates the user");
        let account = AgentAccount::new(OwnerId::new(964), GroupId::new(964), GroupId::new(963));
        ready(self.no_account.clone().map_or(Ok(account), Err))
    }

    #[cfg(test)]
    fn fixes(
        &self,
        _account: &AgentAccount,
    ) -> impl Future<Output = Result<Fixes, InstallError>> + Send {
        ready(Ok(Fixes::none()))
    }

    #[cfg(test)]
    fn apply(
        &self,
        _fixes: &Fixes,
        _account: &AgentAccount,
    ) -> impl Future<Output = Result<(), InstallError>> + Send {
        ready(Ok(()))
    }

    #[cfg(test)]
    fn hand_over(
        &self,
        _account: &AgentAccount,
    ) -> impl Future<Output = Result<(), InstallError>> + Send {
        ready(Ok(()))
    }
}

#[cfg(test)]
impl RenderHost for &Host {
    fn age_key(&self) -> impl Future<Output = Result<HostKey, InstallError>> + Send {
        let path = HostPath::new("/var/lib/aegis/home/.config/sops/age/keys.txt").unwrap();
        ready(Ok(HostKey::new(
            AgeRecipient::new(RECIPIENT).unwrap(),
            path,
        )))
    }

    #[cfg(test)]
    fn has_file(&self, path: &RepoPath) -> impl Future<Output = Result<bool, InstallError>> + Send {
        ready(Ok(!self.missing.contains(&path.as_str())))
    }
}

#[cfg(test)]
impl InstallRecords for &Host {
    fn load(&self) -> impl Future<Output = Result<Option<InstallRecord>, RecordError>> + Send {
        ready(Ok(None))
    }

    #[cfg(test)]
    fn save(&self, record: &InstallRecord) -> impl Future<Output = Result<(), RecordError>> + Send {
        self.saved.lock().unwrap().push(record.clone());
        ready(Ok(()))
    }
}

#[cfg(test)]
fn plan(controller: ControllerChoice) -> InstallPlan {
    let sources = Sources::new(
        RepoUrl::new("git@github.com:me/infra.git").unwrap(),
        ControllerUrl::new("https://jao-server-aegis-controller.tailnet.ts.net:7480").unwrap(),
        HostPath::new("/var/lib/aegis/repo").unwrap(),
    );
    let host = HostName::new("jao-server").unwrap();
    InstallPlan::new(host, sources, ImageTag::new("0.3.0").unwrap()).with_controller(controller)
}

#[cfg(test)]
fn with_controller() -> ControllerChoice {
    let tags = TailnetTags::parse_list("tag:app").unwrap();
    ControllerChoice::Install(ControllerSetup::new(no_credentials(), tags))
}

#[cfg(test)]
fn block_on<Output>(future: impl std::future::Future<Output = Output>) -> Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    runtime.block_on(future)
}

#[cfg(test)]
fn rendered(
    host: &Host,
    plan: &InstallPlan,
    previous: Option<&InstallRecord>,
) -> Result<RenderReport, RenderError> {
    block_on(Render::new(host, host).run(plan, previous))
}

#[cfg(test)]
#[derive(Default)]
struct Heard(Mutex<Vec<Event>>);

#[cfg(test)]
impl Events for Heard {
    fn record(&self, event: &Event) {
        self.0.lock().unwrap().push(event.clone());
    }
}

#[cfg(test)]
mod cases {
    use super::*;

    #[test]
    fn a_render_reports_each_stack_it_wrote_and_what_became_of_the_record() {
        let host = Host::default();
        let heard = Heard::default();
        let render = Render::new(&host, &host).with_events(&heard);
        block_on(render.run(&plan(ControllerChoice::Skip), None)).unwrap();
        let events = heard.0.lock().unwrap().clone();
        let last = Event::Render(RenderEvent::RecordKept {
            state: RecordKind::Created,
        });
        assert_eq!(events.len(), 2);
        assert!(matches!(
            events.first(),
            Some(Event::Render(RenderEvent::Rendered { .. }))
        ));
        assert_eq!(events.last(), Some(&last));
    }

    #[test]
    fn render_writes_only_the_compose_files_and_creates_the_record() {
        let host = Host::default();
        let report = rendered(&host, &plan(with_controller()), None).unwrap();
        let written = host.written.lock().unwrap().clone();
        let paths: Vec<&str> = written.iter().map(|file| file.0.as_str()).collect();
        assert_eq!(
            paths,
            ["aegis/controller/compose.yaml", "aegis/agent/compose.yaml"]
        );
        assert!(written.iter().all(|file| file.1 == Existing::Replace));
        assert_eq!(report.record(), &RecordState::Created);
        assert_eq!(host.saved.lock().unwrap().len(), 1);
    }

    #[test]
    fn each_sidecar_makes_the_aegis_user_its_operator_and_knows_that_user() {
        let host = Host::default();
        rendered(&host, &plan(with_controller()), None).unwrap();
        let texts = host.texts.lock().unwrap().clone();
        let operator = "TS_EXTRA_ARGS: \"--operator=aegis\"";
        assert_eq!(texts.len(), 2);
        assert!(texts.iter().all(|text| text.contains(operator)));
        let both = |text: &String| text.matches("source: passwd").count() == 2;
        assert!(texts.iter().all(both));
    }

    #[test]
    fn the_controller_lists_its_local_agent_by_its_full_name_in_the_tailnet_of_its_own_url() {
        let host = Host::default();
        rendered(&host, &plan(with_controller()), None).unwrap();
        let texts = host.texts.lock().unwrap().clone();
        let agent = "jao-server=https://jao-server-aegis-agent.tailnet.ts.net:7480";
        assert!(texts.iter().any(|text| text.contains(agent)), "{texts:?}");
    }

    #[test]
    fn a_controller_url_without_a_tailnet_name_cannot_name_the_agents() {
        let host = Host::default();
        let sources = Sources::new(
            RepoUrl::new("git@github.com:me/infra.git").unwrap(),
            ControllerUrl::new("https://c:7480").unwrap(),
            HostPath::new("/var/lib/aegis/repo").unwrap(),
        );
        let name = HostName::new("jao-server").unwrap();
        let bare = InstallPlan::new(name, sources, ImageTag::new("0.3.0").unwrap());
        let refused = rendered(&host, &bare.with_controller(with_controller()), None);
        assert!(refused.is_err());
    }

    #[test]
    fn a_render_that_changes_nothing_says_so_and_keeps_the_record() {
        let host = Host {
            outcome: Some(Written::Unchanged),
            ..Host::default()
        };
        let plan = plan(ControllerChoice::Skip);
        let previous = InstallRecord::from_plan(&plan);
        let report = rendered(&host, &plan, Some(&previous)).unwrap();
        assert!(report.is_noop());
        assert_eq!(report.to_string(), "nothing to do\n");
        assert!(host.saved.lock().unwrap().is_empty());
    }

    #[test]
    fn a_changed_setting_rewrites_the_record_and_is_named() {
        let host = Host::default();
        let previous = InstallRecord::from_plan(&plan(ControllerChoice::Skip));
        let plan = plan(with_controller());
        let report = rendered(&host, &plan, Some(&previous)).unwrap();
        let text = report.to_string();
        assert!(
            text.contains("install record: updated (with_controller)"),
            "{text}"
        );
        assert_eq!(host.saved.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_missing_controller_env_sends_the_person_to_install() {
        let host = Host {
            missing: vec!["aegis/controller/controller.env"],
            ..Host::default()
        };
        let error = rendered(&host, &plan(with_controller()), None).unwrap_err();
        assert!(matches!(error, RenderError::NotInstalled(_)), "{error}");
        assert!(error.to_string().contains("aegis install"));
        assert!(host.saved.lock().unwrap().is_empty());
    }

    #[test]
    fn a_missing_aegis_user_sends_the_person_to_install() {
        let host = Host {
            no_account: Some(InstallError::NoAccount),
            ..Host::default()
        };
        let plan = plan(ControllerChoice::Skip);
        let error = rendered(&host, &plan, None).unwrap_err();
        assert!(matches!(error, RenderError::NotInstalled(_)), "{error}");
        assert!(host.written.lock().unwrap().is_empty());
    }
}

//! How bootstrap treats the `aegis` user: creating it, refusing or fixing a root-owned install,
//! handing the host over and rendering the services that run as it.

use std::future::{Future, ready};
use std::sync::Mutex;

use aegis_application::{
    AccountPolicy, AgeRecipient, AgentAccount, AuthKey, Bootstrap, BootstrapError, BootstrapPlan,
    ControllerChoice, ControllerSetup, ControllerUrl, CreateUser, Existing, FileText, Fix, Fixes,
    GroupId, HostAccount, HostFiles, HostKey, HostSide, ImageTag, NodeKeys, NodeSeat, OwnerId,
    RenderedFile, RepoUrl, SecretEncryptor, Sources, StackRunner, Written,
};
use aegis_domain::{HostName, HostPath, ImagePins, Secret, StackName, TailnetTag, TailnetTags};

#[cfg(test)]
const RECIPIENT: &str = "age1ql3z7hjy54pw3hyww5ayyfg7zqgvc7w3j2elw8zmrj2kg5sfn9aqmcac8p";

/// Records what the use case asks of the host, in order.
#[cfg(test)]
#[derive(Default)]
struct Host {
    calls: Mutex<Vec<&'static str>>,
    written: Mutex<Vec<RenderedFile>>,
    missing: Option<BootstrapError>,
    fixes: Fixes,
}

#[cfg(test)]
impl Host {
    fn note(&self, call: &'static str) {
        self.calls.lock().unwrap().push(call);
    }

    fn calls(&self) -> Vec<&'static str> {
        self.calls.lock().unwrap().clone()
    }

    fn text_of(&self, path: &str) -> String {
        let written = self.written.lock().unwrap().clone();
        let file = written.iter().find(|file| file.path().as_str() == path);
        file.unwrap().text().as_str().to_owned()
    }
}

#[cfg(test)]
const fn account() -> AgentAccount {
    AgentAccount::new(OwnerId::new(964), GroupId::new(964), GroupId::new(963))
}

#[cfg(test)]
impl HostAccount for &Host {
    fn account(
        &self,
        create: CreateUser,
    ) -> impl Future<Output = Result<AgentAccount, BootstrapError>> + Send {
        self.note(match create {
            CreateUser::Create => "account (create)",
            CreateUser::Refuse => "account",
        });
        let refused = self
            .missing
            .clone()
            .filter(|_| create == CreateUser::Refuse);
        ready(refused.map_or_else(|| Ok(account()), Err))
    }

    fn fixes(
        &self,
        _account: &AgentAccount,
    ) -> impl Future<Output = Result<Fixes, BootstrapError>> + Send {
        ready(Ok(self.fixes.clone()))
    }

    fn apply(
        &self,
        fixes: &Fixes,
        _account: &AgentAccount,
    ) -> impl Future<Output = Result<(), BootstrapError>> + Send {
        self.note(match fixes.iter().count() {
            0 => "apply nothing",
            _ => "apply",
        });
        ready(Ok(()))
    }

    fn hand_over(
        &self,
        _account: &AgentAccount,
    ) -> impl Future<Output = Result<(), BootstrapError>> + Send {
        self.note("hand over");
        ready(Ok(()))
    }
}

#[cfg(test)]
impl HostFiles for &Host {
    fn ensure_age_key(&self) -> impl Future<Output = Result<HostKey, BootstrapError>> + Send {
        self.note("age key");
        let path = HostPath::new("/var/lib/aegis/home/.config/sops/age/keys.txt").unwrap();
        ready(Ok(HostKey::new(
            AgeRecipient::new(RECIPIENT).unwrap(),
            path,
        )))
    }

    fn ensure_checkout(
        &self,
        _repo: &RepoUrl,
    ) -> impl Future<Output = Result<(), BootstrapError>> + Send {
        self.note("checkout");
        ready(Ok(()))
    }

    fn fleet_images(&self) -> impl Future<Output = Result<ImagePins, BootstrapError>> + Send {
        ready(Ok(ImagePins::default()))
    }

    fn write(
        &self,
        file: &RenderedFile,
        _existing: Existing,
    ) -> impl Future<Output = Result<Written, BootstrapError>> + Send {
        self.note("write");
        self.written.lock().unwrap().push(file.clone());
        ready(Ok(Written::Changed))
    }
}

#[cfg(test)]
struct Cipher;

#[cfg(test)]
impl SecretEncryptor for Cipher {
    fn encrypt(
        &self,
        _plaintext: &Secret,
        _recipient: &AgeRecipient,
    ) -> impl Future<Output = Result<FileText, BootstrapError>> + Send {
        ready(Ok(FileText::new("ENC[]")))
    }
}

#[cfg(test)]
struct Keys;

#[cfg(test)]
impl NodeKeys for Keys {
    fn key_for(
        &self,
        _seat: &NodeSeat,
    ) -> impl Future<Output = Result<Option<AuthKey>, BootstrapError>> + Send {
        ready(Ok(None))
    }
}

/// Counts the stacks brought up.
#[cfg(test)]
#[derive(Default)]
struct Runner {
    started: Mutex<Vec<String>>,
}

#[cfg(test)]
impl StackRunner for &Runner {
    fn clear_stale(
        &self,
        _stack: &StackName,
    ) -> impl Future<Output = Result<(), BootstrapError>> + Send {
        ready(Ok(()))
    }

    fn start(
        &self,
        stack: &StackName,
        _key: Option<&AuthKey>,
    ) -> impl Future<Output = Result<(), BootstrapError>> + Send {
        self.started.lock().unwrap().push(stack.to_string());
        ready(Ok(()))
    }

    fn is_running(
        &self,
        _stack: &StackName,
    ) -> impl Future<Output = Result<bool, BootstrapError>> + Send {
        ready(Ok(false))
    }
}

#[cfg(test)]
fn plan() -> BootstrapPlan {
    let sources = Sources::new(
        RepoUrl::new("git@github.com:me/infra.git").unwrap(),
        ControllerUrl::new("http://jao-server-aegis-controller:7480").unwrap(),
        HostPath::new("/var/lib/aegis/repo").unwrap(),
    );
    let plan = BootstrapPlan::new(
        HostName::new("jao-server").unwrap(),
        sources,
        ImageTag::new("0.1.0").unwrap(),
    );
    let credentials = Secret::new("AEGIS_TS_CLIENT_ID=id\nAEGIS_TS_CLIENT_SECRET=secret\n");
    let tags = TailnetTags::new(vec![TailnetTag::new("tag:app").unwrap()]);
    plan.with_controller(ControllerChoice::Install(ControllerSetup::new(
        credentials,
        tags,
    )))
}

#[cfg(test)]
fn block_on<Output>(future: impl Future<Output = Output>) -> Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    runtime.block_on(future)
}

#[cfg(test)]
fn run(host: &Host, runner: &Runner, policy: AccountPolicy) -> Outcome {
    let side = HostSide::new(host, Cipher).with_policy(policy);
    block_on(Bootstrap::new(side, Keys, runner).run(&plan()))
}

#[cfg(test)]
type Outcome = Result<aegis_application::BootstrapReport, BootstrapError>;

#[cfg(test)]
fn root_owned() -> Fixes {
    let path = HostPath::new("/var/lib/aegis").unwrap();
    Fixes::none().with(Fix::Own(path))
}

#[cfg(test)]
mod owners {
    use super::*;

    #[test]
    fn a_root_owned_install_is_refused_with_the_fix_before_anything_is_written() {
        let host = Host {
            fixes: root_owned(),
            ..Host::default()
        };
        let runner = Runner::default();
        let failure = run(&host, &runner, AccountPolicy::refusing()).unwrap_err();
        let message = failure.to_string();
        assert!(
            message.contains("chown -R aegis:aegis '/var/lib/aegis'"),
            "{message}"
        );
        assert!(message.contains("--chown"), "{message}");
        assert_eq!(host.calls(), ["account"]);
        assert!(runner.started.lock().unwrap().is_empty());
    }

    #[test]
    fn chown_hands_a_root_owned_install_over_and_goes_on() {
        let host = Host {
            fixes: root_owned(),
            ..Host::default()
        };
        let runner = Runner::default();
        let policy = AccountPolicy::refusing().handing_over();
        run(&host, &runner, policy).unwrap();
        assert_eq!(host.calls()[..2], ["account", "apply"]);
        assert_eq!(runner.started.lock().unwrap().len(), 2);
    }

    #[test]
    fn a_directory_outside_the_state_directory_is_never_changed_by_chown() {
        let outside = HostPath::new("/srv/keys").unwrap();
        let host = Host {
            fixes: root_owned().with(Fix::OwnElsewhere(outside)),
            ..Host::default()
        };
        let runner = Runner::default();
        let policy = AccountPolicy::refusing().handing_over();
        let message = run(&host, &runner, policy).unwrap_err().to_string();
        assert!(
            message.contains("chown -R aegis:aegis '/srv/keys'"),
            "{message}"
        );
        assert!(!message.contains("'/var/lib/aegis'"), "{message}");
        assert_eq!(host.calls(), ["account", "apply"]);
        assert!(runner.started.lock().unwrap().is_empty());
    }
}

#[cfg(test)]
mod users {
    use super::*;

    #[test]
    fn a_missing_user_stops_the_bootstrap_with_the_command_that_creates_it() {
        let host = Host {
            missing: Some(BootstrapError::NoAccount),
            ..Host::default()
        };
        let runner = Runner::default();
        let message = run(&host, &runner, AccountPolicy::refusing())
            .unwrap_err()
            .to_string();
        assert!(
            message.contains("useradd --system --user-group"),
            "{message}"
        );
        assert!(message.contains("--create-user"), "{message}");
        assert_eq!(host.calls(), ["account"]);
    }

    #[test]
    fn create_user_reaches_the_port() {
        let host = Host {
            missing: Some(BootstrapError::NoAccount),
            ..Host::default()
        };
        let runner = Runner::default();
        run(&host, &runner, AccountPolicy::refusing().creating()).unwrap();
        assert_eq!(host.calls()[0], "account (create)");
    }

    #[test]
    fn the_host_is_handed_over_after_the_files_and_before_a_stack_starts() {
        let host = Host::default();
        let runner = Runner::default();
        run(&host, &runner, AccountPolicy::refusing()).unwrap();
        let calls = host.calls();
        assert_eq!(calls.last(), Some(&"hand over"));
        assert!(calls.iter().position(|call| *call == "write") < calls.len().checked_sub(1));
        assert_eq!(runner.started.lock().unwrap().len(), 2);
    }
}

#[cfg(test)]
mod rendering {
    use super::*;

    #[test]
    fn the_agent_runs_as_the_user_with_the_docker_group_and_its_own_passwd() {
        let host = Host::default();
        run(&host, &Runner::default(), AccountPolicy::refusing()).unwrap();
        let agent = host.text_of("aegis/agent/compose.yaml");
        assert!(agent.contains("user: \"964:964\""), "{agent}");
        assert!(agent.contains("group_add:\n      - \"963\""), "{agent}");
        assert!(
            agent.contains("aegis:x:964:964:aegis:/var/lib/aegis/home:/sbin/nologin"),
            "{agent}"
        );
        assert!(agent.contains("target: /etc/passwd") && agent.contains("target: /etc/group"));
    }

    #[test]
    fn the_controller_runs_as_the_user_without_the_docker_group() {
        let host = Host::default();
        run(&host, &Runner::default(), AccountPolicy::refusing()).unwrap();
        let controller = host.text_of("aegis/controller/compose.yaml");
        assert!(controller.contains("user: \"964:964\""), "{controller}");
        assert!(!controller.contains("group_add"), "{controller}");
        assert!(controller.contains("target: /etc/passwd"), "{controller}");
    }

    #[test]
    fn the_agent_stack_mounts_only_its_state_directory_and_tells_the_agent_where_it_is() {
        let host = Host::default();
        run(&host, &Runner::default(), AccountPolicy::refusing()).unwrap();
        let compose = host.text_of("aegis/agent/compose.yaml");
        assert!(
            compose.contains("AEGIS_STATE: \"/var/lib/aegis/state\""),
            "{compose}"
        );
        assert!(
            compose.contains("\"/var/lib/aegis/state:/var/lib/aegis/state\""),
            "{compose}"
        );
        assert!(
            !compose.contains("\"/var/lib/aegis:/var/lib/aegis\""),
            "{compose}"
        );
    }
}

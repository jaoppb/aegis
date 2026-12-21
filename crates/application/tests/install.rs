//! The install use case against in-memory fakes of every port.

use std::future::{Future, ready};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use aegis_application::{
    AgeRecipient, AgentAccount, AgentEndpoints, AuthKey, ControllerChoice, ControllerSetup,
    ControllerUrl, CreateUser, Existing, FileText, Fixes, GroupId, HostAccount, HostFiles, HostKey,
    HostSide, ImageTag, Install, InstallError, InstallPlan, NodeKeys, NodeSeat, OwnerId, Reason,
    RenderedFile, RepoUrl, SecretEncryptor, Sources, StackRunner, Written, sidecar_privileges,
};
use aegis_domain::{
    HostName, HostPath, ImagePins, Logins, Secret, StackName, TailnetTag, TailnetTags,
};

#[cfg(test)]
const RECIPIENT: &str = "age1ql3z7hjy54pw3hyww5ayyfg7zqgvc7w3j2elw8zmrj2kg5sfn9aqmcac8p";
#[cfg(test)]
const AUTH_KEY: &str = "tskey-auth-single-use";
#[cfg(test)]
const OAUTH_SECRET: &str = "tskey-client-oauth-secret";

/// Counts the steps in flight at once, so a test can tell that steps overlapped.
#[cfg(test)]
#[derive(Default)]
struct Witness {
    active: AtomicUsize,
    peak: AtomicUsize,
}

#[cfg(test)]
impl Witness {
    async fn hold(&self) {
        let now = self.active.fetch_add(1, Ordering::SeqCst).saturating_add(1);
        self.peak.fetch_max(now, Ordering::SeqCst);
        tokio::task::yield_now().await;
        self.active.fetch_sub(1, Ordering::SeqCst);
    }

    fn peak(&self) -> usize {
        self.peak.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
async fn watched<Value>(witness: Option<Arc<Witness>>, value: Value) -> Value {
    if let Some(witness) = witness {
        witness.hold().await;
    }
    value
}

#[cfg(test)]
#[derive(Default)]
struct Files {
    witness: Option<Arc<Witness>>,
    written: Mutex<Vec<RenderedFile>>,
    existing: Mutex<Vec<Existing>>,
    outcome: Option<Written>,
    checkout_error: Option<InstallError>,
    fleet: ImagePins,
    calls: Mutex<Vec<&'static str>>,
}

#[cfg(test)]
impl Files {
    fn unchanged() -> Self {
        Self {
            outcome: Some(Written::Unchanged),
            ..Self::default()
        }
    }

    fn text_of(&self, path: &str) -> String {
        let written = self.written.lock().unwrap().clone();
        let file = written.iter().find(|file| file.path().as_str() == path);
        file.unwrap().text().as_str().to_owned()
    }

    fn paths(&self) -> Vec<String> {
        let written = self.written.lock().unwrap();
        written.iter().map(|file| file.path().to_string()).collect()
    }
}

#[cfg(test)]
impl HostFiles for &Files {
    fn ensure_age_key(&self) -> impl Future<Output = Result<HostKey, InstallError>> + Send {
        self.calls.lock().unwrap().push("age key");
        let key = HostKey::new(
            AgeRecipient::new(RECIPIENT).unwrap(),
            HostPath::new("/root/.config/sops/age/keys.txt").unwrap(),
        );
        ready(Ok(key))
    }

    fn ensure_checkout(
        &self,
        _repo: &RepoUrl,
    ) -> impl Future<Output = Result<(), InstallError>> + Send {
        self.calls.lock().unwrap().push("checkout");
        let witness = self.witness.clone();
        let result = self.checkout_error.clone().map_or(Ok(()), Err);
        watched(witness, result)
    }

    fn fleet_images(&self) -> impl Future<Output = Result<ImagePins, InstallError>> + Send {
        ready(Ok(self.fleet.clone()))
    }

    fn write(
        &self,
        file: &RenderedFile,
        existing: Existing,
    ) -> impl Future<Output = Result<Written, InstallError>> + Send {
        self.written.lock().unwrap().push(file.clone());
        self.existing.lock().unwrap().push(existing);
        ready(Ok(self.outcome.unwrap_or(Written::Changed)))
    }
}

#[cfg(test)]
const fn account() -> AgentAccount {
    AgentAccount::new(OwnerId::new(964), GroupId::new(964), GroupId::new(963))
}

#[cfg(test)]
impl HostAccount for &Files {
    fn account(
        &self,
        _create: CreateUser,
    ) -> impl Future<Output = Result<AgentAccount, InstallError>> + Send {
        ready(Ok(account()))
    }

    fn fixes(
        &self,
        _account: &AgentAccount,
    ) -> impl Future<Output = Result<Fixes, InstallError>> + Send {
        ready(Ok(Fixes::none()))
    }

    fn apply(
        &self,
        _fixes: &Fixes,
        _account: &AgentAccount,
    ) -> impl Future<Output = Result<(), InstallError>> + Send {
        ready(Ok(()))
    }

    fn hand_over(
        &self,
        _account: &AgentAccount,
    ) -> impl Future<Output = Result<(), InstallError>> + Send {
        ready(Ok(()))
    }
}

#[cfg(test)]
struct Cipher;

#[cfg(test)]
impl SecretEncryptor for Cipher {
    fn encrypt(
        &self,
        plaintext: &Secret,
        recipient: &AgeRecipient,
    ) -> impl Future<Output = Result<FileText, InstallError>> + Send {
        let text = format!("ENC[{recipient}:{}]", plaintext.expose().len());
        ready(Ok(FileText::new(text)))
    }
}

#[cfg(test)]
struct Keys(Option<&'static str>);

#[cfg(test)]
struct PerRole;

#[cfg(test)]
impl NodeKeys for PerRole {
    fn key_for(
        &self,
        seat: &NodeSeat,
    ) -> impl Future<Output = Result<Option<AuthKey>, InstallError>> + Send {
        ready(Ok(Some(AuthKey::new(format!("key-for-{:?}", seat.role())))))
    }
}

#[cfg(test)]
impl NodeKeys for Keys {
    fn key_for(
        &self,
        _seat: &NodeSeat,
    ) -> impl Future<Output = Result<Option<AuthKey>, InstallError>> + Send {
        ready(Ok(self.0.map(AuthKey::new)))
    }
}

#[cfg(test)]
#[derive(Default)]
struct Runner {
    witness: Option<Arc<Witness>>,
    started: Mutex<Vec<String>>,
    cleared: Mutex<Vec<String>>,
    keys: Mutex<Vec<(String, Option<String>)>>,
    failing: Option<&'static str>,
    running: Option<()>,
}

#[cfg(test)]
impl Runner {
    fn running() -> Self {
        Self {
            running: Some(()),
            ..Self::default()
        }
    }
}

#[cfg(test)]
impl StackRunner for &Runner {
    fn is_running(
        &self,
        _stack: &StackName,
    ) -> impl Future<Output = Result<bool, InstallError>> + Send {
        let witness = self.witness.clone();
        let running = self.running.is_some();
        watched(witness, Ok(running))
    }

    fn clear_stale(
        &self,
        stack: &StackName,
    ) -> impl Future<Output = Result<(), InstallError>> + Send {
        self.cleared.lock().unwrap().push(stack.to_string());
        ready(Ok(()))
    }

    fn start(
        &self,
        stack: &StackName,
        key: Option<&AuthKey>,
    ) -> impl Future<Output = Result<(), InstallError>> + Send {
        self.started.lock().unwrap().push(stack.to_string());
        let key = key.map(|key| key.expose().to_owned());
        self.keys.lock().unwrap().push((stack.to_string(), key));
        let broken = self.failing == Some(stack.as_str());
        ready(
            broken
                .then(|| InstallError::Run(Reason::new(&"boom")))
                .map_or(Ok(()), Err),
        )
    }
}

#[cfg(test)]
fn block_on<Output>(future: impl Future<Output = Output>) -> Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    runtime.block_on(future)
}

#[cfg(test)]
fn plan(controller: ControllerChoice) -> InstallPlan {
    let sources = Sources::new(
        RepoUrl::new("git@github.com:me/infra.git").unwrap(),
        ControllerUrl::new("https://jao-server-aegis-controller.tailnet.ts.net:7480").unwrap(),
        HostPath::new("/var/lib/aegis/repo").unwrap(),
    );
    let plan = InstallPlan::new(
        HostName::new("jao-server").unwrap(),
        sources,
        ImageTag::new("0.1.0").unwrap(),
    );
    plan.with_controller(controller)
}

#[cfg(test)]
fn install() -> ControllerChoice {
    let credentials = Secret::new(format!(
        "AEGIS_TS_CLIENT_ID=id\nAEGIS_TS_CLIENT_SECRET={OAUTH_SECRET}\n"
    ));
    let tags = TailnetTags::new(vec![TailnetTag::new("tag:app").unwrap()]);
    ControllerChoice::Install(ControllerSetup::new(credentials, tags))
}

#[cfg(test)]
struct Scenario {
    key: Option<&'static str>,
    choice: ControllerChoice,
}

#[cfg(test)]
impl Scenario {
    const fn new(key: Option<&'static str>, choice: ControllerChoice) -> Self {
        Self { key, choice }
    }
}

#[cfg(test)]
fn try_run(
    files: &Files,
    runner: &Runner,
    scenario: Scenario,
) -> Result<aegis_application::InstallReport, InstallError> {
    let host = HostSide::new(files, Cipher);
    let install = Install::new(host, Keys(scenario.key), runner);
    block_on(install.run(&plan(scenario.choice)))
}

#[cfg(test)]
fn run_plan(files: &Files, runner: &Runner, plan: &InstallPlan) -> Result<(), InstallError> {
    let host = HostSide::new(files, Cipher);
    block_on(Install::new(host, Keys(None), runner).run(plan)).map(|_| ())
}

/// The plan of [`plan`] fetched over ssh with the keys in `directory`.
#[cfg(test)]
fn ssh_plan(directory: &str, controller: ControllerChoice) -> InstallPlan {
    let base = plan(controller);
    let sources = base.sources().clone();
    let keyed = sources.with_ssh_key_dir(HostPath::new(directory).unwrap());
    InstallPlan::new(base.host().clone(), keyed, base.image().clone())
        .with_controller(base.controller().clone())
}

#[cfg(test)]
fn operators(list: &str) -> ControllerChoice {
    let ControllerChoice::Install(setup) = install() else {
        panic!("install() installs the controller");
    };
    let logins = Logins::parse_list(list).unwrap();
    ControllerChoice::Install(setup.with_operators(logins))
}

#[cfg(test)]
fn run(files: &Files, runner: &Runner, scenario: Scenario) -> aegis_application::InstallReport {
    try_run(files, runner, scenario).unwrap()
}

#[cfg(test)]
fn agent_compose() -> String {
    let (files, runner) = (Files::default(), Runner::default());
    run(&files, &runner, Scenario::new(None, ControllerChoice::Skip));
    files.text_of("aegis/agent/compose.yaml")
}

#[cfg(test)]
mod cases {
    use super::*;
    use aegis_application::TAILSCALE_IMAGE;
    use aegis_domain::ImageRef;

    fn pinned_tailscale() -> ImagePins {
        let image = ImageRef::new("registry.local/tailscale:v9.9.9").unwrap();
        ImagePins::none().with_tailscale(image)
    }

    #[test]
    fn without_a_fleet_file_every_sidecar_runs_the_built_in_image() {
        let (files, runner) = (Files::default(), Runner::default());
        run(&files, &runner, Scenario::new(Some(AUTH_KEY), install()));
        let built_in = format!("image: \"{TAILSCALE_IMAGE}\"");
        assert!(
            files
                .text_of("aegis/agent/compose.yaml")
                .contains(&built_in)
        );
        assert!(
            files
                .text_of("aegis/controller/compose.yaml")
                .contains(&built_in)
        );
    }

    #[test]
    fn a_pin_of_the_fleet_file_reaches_the_sidecar_of_the_agent_and_of_the_controller() {
        let files = Files {
            fleet: pinned_tailscale(),
            ..Files::default()
        };
        let scenario = Scenario::new(Some(AUTH_KEY), install());
        run(&files, &Runner::default(), scenario);
        let pinned = "image: \"registry.local/tailscale:v9.9.9\"";
        let agent = files.text_of("aegis/agent/compose.yaml");
        let controller = files.text_of("aegis/controller/compose.yaml");
        assert!(agent.contains(pinned) && controller.contains(pinned));
        assert!(!agent.contains(TAILSCALE_IMAGE) && !controller.contains(TAILSCALE_IMAGE));
    }

    fn assert_one_init(compose: &str) {
        assert_eq!(compose.matches("\n    init: true\n").count(), 1);
        assert_eq!(
            compose.matches("\n    restart: unless-stopped\n").count(),
            2
        );
    }

    #[test]
    fn the_agent_and_the_controller_run_an_init_that_reaps_orphans() {
        let (files, runner) = (Files::default(), Runner::default());
        run(&files, &runner, Scenario::new(None, install()));
        assert_one_init(&files.text_of("aegis/agent/compose.yaml"));
        assert_one_init(&files.text_of("aegis/controller/compose.yaml"));
    }

    #[test]
    fn the_agent_stack_takes_the_host_values_from_the_environment_of_compose() {
        let (files, runner) = (Files::default(), Runner::default());
        run(
            &files,
            &runner,
            Scenario::new(Some(AUTH_KEY), ControllerChoice::Skip),
        );
        let compose = files.text_of("aegis/agent/compose.yaml");
        let names = ["UID", "GID", "HOME", "DOCKER_SOCKET", "RUNTIME_DIR"];
        let lines = names.map(|name| format!("AEGIS_HOST_{name}: \"${{AEGIS_HOST_{name}:-}}\""));
        assert!(
            lines.iter().all(|line| compose.contains(line.as_str())),
            "{compose}"
        );
    }

    #[test]
    fn the_agent_stack_runs_the_tagged_image_with_the_reserved_name() {
        let (files, runner) = (Files::default(), Runner::default());
        run(
            &files,
            &runner,
            Scenario::new(Some(AUTH_KEY), ControllerChoice::Skip),
        );
        let compose = files.text_of("aegis/agent/compose.yaml");
        assert!(compose.contains("image: \"ghcr.io/jaoppb/aegis-agent:0.1.0\""));
        assert!(compose.contains("AEGIS_RESERVED: \"agent\""));
        assert!(compose.contains("AEGIS_HOST: \"jao-server\""));
        assert!(compose.contains("TS_HOSTNAME: \"jao-server-aegis-agent\""));
        assert_eq!(*runner.started.lock().unwrap(), ["agent"]);
    }

    #[test]
    fn the_single_use_key_goes_to_compose_and_never_into_a_file() {
        let (files, runner) = (Files::default(), Runner::default());
        run(
            &files,
            &runner,
            Scenario::new(Some(AUTH_KEY), ControllerChoice::Skip),
        );
        let compose = files.text_of("aegis/agent/compose.yaml");
        assert!(!compose.contains(AUTH_KEY));
        assert!(compose.contains("${AEGIS_TS_AUTHKEY:-}"));
        assert_eq!(
            *runner.keys.lock().unwrap(),
            [("agent".to_owned(), Some(AUTH_KEY.to_owned()))]
        );
    }

    #[test]
    fn a_rerun_with_an_enrolled_sidecar_mints_nothing_and_reports_nothing_to_do() {
        let (files, runner) = (Files::unchanged(), Runner::default());
        let report = run(&files, &runner, Scenario::new(None, ControllerChoice::Skip));
        assert_eq!(*runner.keys.lock().unwrap(), [("agent".to_owned(), None)]);
        assert!(report.is_noop());
        assert!(report.to_string().contains("nothing to do"));
        assert!(report.to_string().contains(RECIPIENT));
    }

    #[test]
    fn rendering_the_agent_stack_twice_gives_identical_files() {
        let first = agent_compose();
        let second = agent_compose();
        assert_eq!(first, second);
    }

    #[test]
    fn a_keyless_rerun_of_a_running_stack_does_not_run_compose() {
        let (files, runner) = (Files::unchanged(), Runner::running());
        let report = run(&files, &runner, Scenario::new(None, ControllerChoice::Skip));
        assert!(runner.started.lock().unwrap().is_empty());
        assert!(runner.cleared.lock().unwrap().is_empty());
        assert!(report.is_noop());
    }

    #[test]
    fn stale_containers_are_cleared_before_the_stack_is_brought_up() {
        let (files, runner) = (Files::unchanged(), Runner::default());
        run(&files, &runner, Scenario::new(None, ControllerChoice::Skip));
        assert_eq!(*runner.cleared.lock().unwrap(), ["agent"]);
    }

    #[test]
    fn a_keyless_rerun_of_a_stack_that_is_not_running_brings_it_up() {
        let (files, runner) = (Files::unchanged(), Runner::default());
        run(&files, &runner, Scenario::new(None, ControllerChoice::Skip));
        assert_eq!(*runner.started.lock().unwrap(), ["agent"]);
    }

    #[test]
    fn changed_files_bring_a_running_stack_up_again() {
        let (files, runner) = (Files::default(), Runner::running());
        run(&files, &runner, Scenario::new(None, ControllerChoice::Skip));
        assert_eq!(*runner.started.lock().unwrap(), ["agent"]);
    }

    #[test]
    fn a_minted_key_brings_a_running_stack_up_again() {
        let (files, runner) = (Files::unchanged(), Runner::running());
        let scenario = Scenario::new(Some(AUTH_KEY), ControllerChoice::Skip);
        run(&files, &runner, scenario);
        assert_eq!(*runner.started.lock().unwrap(), ["agent"]);
    }

    #[test]
    fn a_first_run_is_not_a_noop() {
        let (files, runner) = (Files::default(), Runner::default());
        let report = run(
            &files,
            &runner,
            Scenario::new(Some(AUTH_KEY), ControllerChoice::Skip),
        );
        assert!(!report.is_noop());
        assert!(report.to_string().contains("joined the tailnet"));
    }

    #[test]
    fn the_controller_starts_first_and_its_credentials_are_written_encrypted_once() {
        let (files, runner) = (Files::default(), Runner::default());
        run(&files, &runner, Scenario::new(Some(AUTH_KEY), install()));
        assert_eq!(*runner.started.lock().unwrap(), ["controller", "agent"]);
        let env = files.text_of("aegis/controller/controller.env");
        assert!(env.starts_with("ENC["));
        assert!(!env.contains(OAUTH_SECRET));
        assert_eq!(
            *files.existing.lock().unwrap(),
            [Existing::Replace, Existing::Keep, Existing::Replace]
        );
        let agent = files.text_of("aegis/agent/compose.yaml");
        assert!(agent.contains("AEGIS_RESERVED: \"agent,controller\""));
    }

    #[test]
    fn no_file_holds_the_oauth_secret_in_plaintext() {
        let (files, runner) = (Files::default(), Runner::default());
        run(&files, &runner, Scenario::new(Some(AUTH_KEY), install()));
        let leaked = files
            .paths()
            .into_iter()
            .filter(|path| files.text_of(path).contains(OAUTH_SECRET));
        assert_eq!(leaked.count(), 0);
    }

    #[test]
    fn without_the_controller_no_controller_file_is_written() {
        let (files, runner) = (Files::default(), Runner::default());
        run(&files, &runner, Scenario::new(None, ControllerChoice::Skip));
        assert_eq!(files.paths(), ["aegis/agent/compose.yaml"]);
    }

    #[test]
    fn the_controller_stack_provides_the_enrol_tags_and_encrypts_the_oauth_pair() {
        let (files, runner) = (Files::default(), Runner::default());
        run(&files, &runner, Scenario::new(Some(AUTH_KEY), install()));
        let compose = files.text_of("aegis/controller/compose.yaml");
        assert!(compose.contains("AEGIS_ENROLL_TAGS: \"tag:app\""));
        assert!(compose.contains("AEGIS_REPO_URL: \"git@github.com:me/infra.git\""));
        assert!(compose.contains("AEGIS_WORKDIR: \"/var/lib/aegis/work/repo\""));
        let agents =
            "AEGIS_AGENTS: \"jao-server=https://jao-server-aegis-agent.tailnet.ts.net:7480\"";
        assert!(compose.contains(agents), "{compose}");
        assert!(compose.contains("env_file:"));
        assert!(compose.contains("controller.env"));
        assert!(compose.contains("condition: service_healthy"));
    }

    /// The mount as its own list item, right after the last one, with the next key on a new line.
    const SSH_MOUNT: &str = "\"socket:/var/run/tailscale\"\n      - \"/var/lib/aegis/ssh:/var/lib/aegis/home/.ssh:ro\"\n";

    #[test]
    fn the_ssh_key_directory_is_mounted_read_only_into_both_containers() {
        let (files, runner) = (Files::default(), Runner::default());
        let plan = ssh_plan("/var/lib/aegis/ssh", install());
        run_plan(&files, &runner, &plan).unwrap();
        assert!(
            files
                .text_of("aegis/agent/compose.yaml")
                .contains(SSH_MOUNT)
        );
        assert!(
            files
                .text_of("aegis/controller/compose.yaml")
                .contains(SSH_MOUNT)
        );
    }

    #[test]
    fn without_an_ssh_key_directory_nothing_is_mounted_and_no_operators_are_set() {
        let (files, runner) = (Files::default(), Runner::default());
        run(&files, &runner, Scenario::new(Some(AUTH_KEY), install()));
        let composes = ["aegis/agent/compose.yaml", "aegis/controller/compose.yaml"]
            .map(|path| files.text_of(path));
        assert!(composes.iter().all(|text| !text.contains(".ssh")));
        assert!(
            composes
                .iter()
                .all(|text| !text.contains("AEGIS_OPERATORS"))
        );
    }

    #[test]
    fn an_ssh_key_directory_cannot_break_the_volume_mapping() {
        let (files, runner) = (Files::default(), Runner::default());
        let plan = ssh_plan("/var/lib/aegis/a:b", ControllerChoice::Skip);
        let error = run_plan(&files, &runner, &plan).unwrap_err();
        assert!(matches!(error, InstallError::Invalid(_)), "{error}");
        assert_eq!(files.paths(), Vec::<String>::new());
    }

    #[test]
    fn the_operators_are_set_in_the_controller_environment_only() {
        let (files, runner) = (Files::default(), Runner::default());
        let choice = operators("jaoppb@github, Ada@Example.com");
        run(&files, &runner, Scenario::new(Some(AUTH_KEY), choice));
        let controller = files.text_of("aegis/controller/compose.yaml");
        let line = "AEGIS_OPERATORS: \"jaoppb@github,ada@example.com\"";
        assert!(controller.contains(line), "{controller}");
        assert!(
            !files
                .text_of("aegis/agent/compose.yaml")
                .contains("AEGIS_OPERATORS")
        );
    }

    #[test]
    fn an_empty_operator_list_sets_nothing() {
        let (files, runner) = (Files::default(), Runner::default());
        let choice = operators(" , ");
        run(&files, &runner, Scenario::new(Some(AUTH_KEY), choice));
        let controller = files.text_of("aegis/controller/compose.yaml");
        assert!(!controller.contains("AEGIS_OPERATORS"), "{controller}");
    }

    #[test]
    fn an_operator_login_stays_inside_its_yaml_scalar_and_is_not_interpolated() {
        let (files, runner) = (Files::default(), Runner::default());
        let choice = operators("a\"b,a\\c,a$d");
        run(&files, &runner, Scenario::new(Some(AUTH_KEY), choice));
        let controller = files.text_of("aegis/controller/compose.yaml");
        let line = r#"AEGIS_OPERATORS: "a\"b,a\\c,a$$d""#;
        assert!(controller.contains(line), "{controller}");
    }

    #[test]
    fn the_other_agents_follow_the_local_one() {
        let (files, runner) = (Files::default(), Runner::default());
        let others = AgentEndpoints::parse_list(
            "h2=https://h2-agent.tailnet.ts.net:7480,h3=https://h3.tailnet.ts.net:9",
        )
        .unwrap();
        let setup = match install() {
            ControllerChoice::Install(setup) => setup,
            ControllerChoice::Skip => panic!("install() installs the controller"),
        };
        let choice = ControllerChoice::Install(setup.with_agents(others));
        run(&files, &runner, Scenario::new(Some(AUTH_KEY), choice));
        let compose = files.text_of("aegis/controller/compose.yaml");
        let expected = "AEGIS_AGENTS: \"jao-server=https://jao-server-aegis-agent.tailnet.ts.net:7480,h2=https://h2-agent.tailnet.ts.net:7480,h3=https://h3.tailnet.ts.net:9\"";
        assert!(compose.contains(expected), "{compose}");
    }

    #[test]
    fn an_agent_url_cannot_carry_credentials_or_break_the_list() {
        assert!(AgentEndpoints::parse_list("h=https://user:pw@h:1").is_err());
        assert!(AgentEndpoints::parse_list("h=https://token@h:1").is_err());
        let at_signs = ["h=https://h/path@x", "h=https://h?x@y", "h=https://h#@x"];
        let accepted = at_signs
            .iter()
            .filter(|list| AgentEndpoints::parse_list(list).is_ok());
        assert_eq!(accepted.count(), 0);
    }

    #[test]
    fn an_agent_url_must_be_https_unless_it_is_on_loopback() {
        let plain = AgentEndpoints::parse_list("h=http://h-aegis-agent:7480");
        assert_eq!(plain.unwrap_err(), aegis_domain::ValueError::AgentNotHttps);
        assert!(AgentEndpoints::parse_list("h=http://127.0.0.1:7480").is_ok());
    }

    #[test]
    fn the_tailnet_of_the_agents_is_read_from_the_controller_url() {
        let url = ControllerUrl::new("https://ctl.tail1234.ts.net:7480/").unwrap();
        assert_eq!(url.tailnet().unwrap(), "tail1234.ts.net");
        let others = [
            "https://c:7480",
            "https://ctl.example.com",
            "http://localhost:7480",
        ];
        let errors = others.map(|other| ControllerUrl::new(other).unwrap().tailnet().unwrap_err());
        assert!(
            errors
                .iter()
                .all(|error| *error == aegis_domain::ValueError::NoTailnet)
        );
    }

    #[test]
    fn an_install_with_a_controller_that_has_no_tailnet_name_is_refused() {
        let (files, runner) = (Files::default(), Runner::default());
        let sources = Sources::new(
            RepoUrl::new("git@github.com:me/infra.git").unwrap(),
            ControllerUrl::new("https://c:7480").unwrap(),
            HostPath::new("/var/lib/aegis/repo").unwrap(),
        );
        let bare = InstallPlan::new(
            HostName::new("jao-server").unwrap(),
            sources,
            ImageTag::new("0.1.0").unwrap(),
        );
        let plan = bare.with_controller(install());
        assert!(run_plan(&files, &runner, &plan).is_err());
    }

    #[test]
    fn the_agent_runs_as_the_operator_its_sidecar_names() {
        let (files, runner) = (Files::default(), Runner::default());
        run(&files, &runner, Scenario::new(Some(AUTH_KEY), install()));
        let agent = files.text_of("aegis/agent/compose.yaml");
        assert!(
            agent.contains("TS_EXTRA_ARGS: \"--operator=aegis\""),
            "{agent}"
        );
        assert!(agent.contains("source: passwd"), "{agent}");
    }

    #[test]
    fn an_agent_list_needs_a_host_and_a_url_in_every_item() {
        assert!(AgentEndpoints::parse_list("h=").is_err());
        assert!(AgentEndpoints::parse_list("=https://h").is_err());
        assert!(AgentEndpoints::parse_list("h=https://h:1,").is_ok());
        assert!(AgentEndpoints::parse_list("h=ftp://h").is_err());
        assert!(AgentEndpoints::parse_list("no-equals").is_err());
        assert!(AgentEndpoints::parse_list("bad/host=https://h").is_err());
        assert!(
            AgentEndpoints::parse_list(" , ")
                .unwrap()
                .iter()
                .next()
                .is_none()
        );
    }

    #[test]
    fn a_repository_url_cannot_be_interpolated_by_compose() {
        assert!(RepoUrl::new("git@host:me/$HOME.git").is_err());
    }

    #[test]
    fn a_recipient_must_be_an_age_public_key() {
        assert!(AgeRecipient::new(RECIPIENT).is_ok());
        assert!(AgeRecipient::new("age1").is_err());
        assert_eq!(
            AgeRecipient::new("abc").unwrap_err(),
            aegis_domain::ValueError::BadPrefix
        );
        assert!(AgeRecipient::new("AGE-SECRET-KEY-1ABC").is_err());
        assert!(AgeRecipient::new("age1abc\nevil").is_err());
    }

    #[test]
    fn an_image_tag_cannot_break_out_of_a_scalar() {
        assert!(ImageTag::new("0.1.0-rc.1").is_ok());
        assert!(ImageTag::new("").is_err());
        assert!(ImageTag::new("-x").is_err());
        assert!(ImageTag::new("a\"b").is_err());
        assert!(ImageTag::new("a b").is_err());
    }

    #[test]
    fn a_controller_url_is_https_without_quotes_or_interpolation() {
        assert!(ControllerUrl::new("https://controller:7480").is_ok());
        assert!(ControllerUrl::new("http://controller:7480").is_err());
        assert_eq!(
            ControllerUrl::new("ftp://controller").unwrap_err(),
            aegis_domain::ValueError::NotHttps
        );
        assert!(ControllerUrl::new("https://a\"b").is_err());
        assert!(ControllerUrl::new("https://a/$HOME").is_err());
    }

    #[test]
    fn a_repository_url_never_starts_like_a_git_option() {
        assert!(RepoUrl::new("git@github.com:me/infra.git").is_ok());
        assert!(RepoUrl::new("--upload-pack=evil").is_err());
        assert!(RepoUrl::new("a b").is_err());
        assert_eq!(
            format!("{:?}", RepoUrl::new("ssh://git@host/r").unwrap()),
            "RepoUrl(<redacted>)"
        );
    }

    #[test]
    fn a_clean_rerun_fetches_and_probes_both_sidecars_at_the_same_time() {
        let witness = Arc::new(Witness::default());
        let files = Files {
            witness: Some(witness.clone()),
            outcome: Some(Written::Unchanged),
            ..Files::default()
        };
        let runner = Runner {
            witness: Some(witness.clone()),
            running: Some(()),
            ..Runner::default()
        };
        let report = run(&files, &runner, Scenario::new(None, install()));
        assert!(report.is_noop());
        assert_eq!(witness.peak(), 3);
    }

    #[test]
    fn a_failed_checkout_starts_nothing() {
        let failure = InstallError::Checkout(Reason::new(&"git exited with 128"));
        let files = Files {
            checkout_error: Some(failure.clone()),
            ..Files::default()
        };
        let runner = Runner::default();
        let result = try_run(&files, &runner, Scenario::new(Some(AUTH_KEY), install()));
        assert_eq!(result.unwrap_err(), failure);
        assert!(runner.started.lock().unwrap().is_empty());
    }

    #[test]
    fn a_failing_controller_start_leaves_the_agent_unstarted() {
        let files = Files::default();
        let runner = Runner {
            failing: Some("controller"),
            ..Runner::default()
        };
        let result = try_run(&files, &runner, Scenario::new(Some(AUTH_KEY), install()));
        assert!(matches!(result, Err(InstallError::Run(_))));
        assert_eq!(*runner.started.lock().unwrap(), ["controller"]);
    }

    #[test]
    fn each_stack_gets_the_key_of_its_own_role() {
        let (files, runner) = (Files::default(), Runner::default());
        let host = HostSide::new(&files, Cipher);
        let runner_install = Install::new(host, PerRole, &runner);
        block_on(runner_install.run(&plan(install()))).unwrap();
        assert_eq!(
            *runner.keys.lock().unwrap(),
            [
                (
                    "controller".to_owned(),
                    Some("key-for-Controller".to_owned())
                ),
                ("agent".to_owned(), Some("key-for-Agent".to_owned())),
            ]
        );
    }

    #[test]
    fn a_repository_url_with_a_password_is_refused() {
        let refused = RepoUrl::new("https://user:token@host/r.git");
        assert_eq!(
            refused.unwrap_err(),
            aegis_domain::ValueError::EmbeddedPassword
        );
        assert!(RepoUrl::new("ssh://git@github.com/me/infra.git").is_ok());
        assert!(RepoUrl::new("https://github.com/me/infra.git").is_ok());
        assert!(RepoUrl::new("git@github.com:me/infra.git").is_ok());
        assert_eq!(
            RepoUrl::new("https://ghp_token@github.com/me/infra.git").unwrap_err(),
            aegis_domain::ValueError::EmbeddedPassword
        );
        assert!(RepoUrl::new("https://host?x=a:b@c").is_ok());
    }

    #[test]
    fn a_repository_url_hiding_credentials_in_another_form_is_refused() {
        let sneaky = [
            "HTTPS://token@host/r",
            "ftps://token@host/r",
            "https::https://token@host/r",
            "https::token@host/r",
            "ext::sh -c evil",
            "ssh://git:secret@host/r",
        ];
        let accepted = sneaky.iter().filter(|url| RepoUrl::new(**url).is_ok());
        assert_eq!(accepted.count(), 0);
        assert!(RepoUrl::new("https://host/r?x=a:b").is_ok());
    }

    #[test]
    fn the_rendered_sidecar_uses_kernel_networking_and_waits_to_be_healthy() {
        let (files, runner) = (Files::default(), Runner::default());
        run(
            &files,
            &runner,
            Scenario::new(Some(AUTH_KEY), ControllerChoice::Skip),
        );
        let compose = files.text_of("aegis/agent/compose.yaml");
        assert!(compose.contains("TS_USERSPACE: \"false\""));
        assert!(compose.contains("condition: service_healthy"));
        assert!(compose.contains("healthcheck:"));
    }

    #[test]
    fn the_rendered_sidecar_has_the_same_privileges_as_an_exposed_node() {
        let (files, runner) = (Files::default(), Runner::default());
        run(
            &files,
            &runner,
            Scenario::new(Some(AUTH_KEY), ControllerChoice::Skip),
        );
        let compose = files.text_of("aegis/agent/compose.yaml");
        assert!(compose.contains(&sidecar_privileges()), "{compose}");
        assert!(!compose.contains("device_cgroup_rules"), "{compose}");
        assert_eq!(
            compose.matches("/dev/net/tun:/dev/net/tun").count(),
            1,
            "{compose}"
        );
        assert_eq!(compose.matches("NET_ADMIN").count(), 1, "{compose}");
    }
}

#[cfg(test)]
#[derive(Default)]
struct Heard(Mutex<Vec<String>>);

#[cfg(test)]
impl aegis_application::Progress for Heard {
    fn begin(&self, step: &aegis_application::Step) {
        self.0.lock().unwrap().push(format!("begin {step}"));
    }

    fn end(&self, step: &aegis_application::Step) {
        self.0.lock().unwrap().push(format!("end {step}"));
    }
}

#[cfg(test)]
mod progress {
    use super::*;

    fn heard_for(runner: &Runner) -> Vec<String> {
        let heard = Heard::default();
        let files = Files::unchanged();
        let host = HostSide::new(&files, Cipher);
        let install = Install::new(host, Keys(None), runner).with_progress(&heard);
        let _ = block_on(install.run(&plan(ControllerChoice::Skip)));
        heard.0.lock().unwrap().clone()
    }

    #[test]
    fn every_step_of_a_rerun_is_announced_in_order() {
        let heard = heard_for(&Runner::default());
        assert_eq!(
            heard,
            [
                "begin age key",
                "end age key",
                "begin checkout of the repository",
                "end checkout of the repository",
                "begin files of agent",
                "end files of agent",
                "begin sidecar state of agent",
                "end sidecar state of agent",
                "begin running services of agent",
                "end running services of agent",
                "begin docker compose up of agent",
                "end docker compose up of agent",
            ]
        );
    }

    #[test]
    fn a_failing_step_begins_but_never_ends() {
        let runner = Runner {
            failing: Some("agent"),
            ..Runner::default()
        };
        let heard = heard_for(&runner);
        assert_eq!(heard.last().unwrap(), "begin docker compose up of agent");
    }
}

#[cfg(test)]
#[derive(Default)]
struct Decisions(Mutex<Vec<aegis_application::Event>>);

#[cfg(test)]
impl aegis_application::Events for Decisions {
    fn record(&self, event: &aegis_application::Event) {
        self.0.lock().unwrap().push(event.clone());
    }
}

#[cfg(test)]
mod decisions {
    use aegis_application::{Event, InstallEvent, Joined};

    use super::*;

    fn decided(files: &Files, keys: Keys, runner: &Runner) -> Vec<Event> {
        let heard = Decisions::default();
        let host = HostSide::new(files, Cipher);
        let install = Install::new(host, keys, runner).with_events(&heard);
        block_on(install.run(&plan(ControllerChoice::Skip))).unwrap();
        heard.0.lock().unwrap().clone()
    }

    fn agent() -> StackName {
        StackName::new("agent").unwrap()
    }

    #[test]
    fn a_fresh_run_reports_a_prepared_stack_and_its_start() {
        let files = Files::default();
        let heard = decided(&files, Keys(Some("key")), &Runner::default());
        let prepared = InstallEvent::Prepared {
            stack: agent(),
            files: Written::Changed,
            node: Joined::NewNode,
        };
        let started = InstallEvent::Started { stack: agent() };
        assert_eq!(heard, [Event::Install(prepared), Event::Install(started)]);
    }

    #[test]
    fn a_rerun_reports_the_start_it_skipped() {
        let files = Files::unchanged();
        let heard = decided(&files, Keys(None), &Runner::running());
        let prepared = InstallEvent::Prepared {
            stack: agent(),
            files: Written::Unchanged,
            node: Joined::ExistingNode,
        };
        let skipped = InstallEvent::StartSkipped { stack: agent() };
        assert_eq!(heard, [Event::Install(prepared), Event::Install(skipped)]);
    }
}

//! The install adapters: native age keys and encryption, real `git`, `sops` and `age-keygen` to
//! check them, a fake `docker` that records how it was run, and the rendered stacks checked by the real validator.

use std::future::{Future, ready};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use aegis_adapters::install::{ComposeStacks, Layout, LocalHost, SopsEncrypt};
use aegis_adapters::{FsRepo, SerdeStackParser, SopsCheck, SopsDecrypt};
use aegis_application::{
    AgentAccount, AuthKey, ControllerChoice, ControllerSetup, ControllerUrl, CreateUser, Existing,
    FileText, Fixes, GroupId, HostAccount, HostFiles, HostKey, HostSide, ImageTag, Install,
    InstallError, InstallPlan, NodeKeys, NodeSeat, OwnerId, RenderedFile, RepoUrl, SecretDecryptor,
    SecretEncryptor, Sources, StackRunner, Written, load_desired_state, validate_desired_state,
};
use aegis_domain::{
    HostName, HostPath, ImagePins, ImageRef, RepoPath, Secret, StackName, TailnetTag, TailnetTags,
};

pub mod temp_root;
use temp_root::TempRoot;

#[cfg(test)]
fn block_on<Output>(future: impl Future<Output = Output>) -> Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(future)
}

#[cfg(test)]
fn read(path: &Path) -> String {
    block_on(tokio::fs::read_to_string(path)).unwrap()
}

#[cfg(test)]
fn mode_of(path: &Path) -> u32 {
    let metadata = block_on(tokio::fs::metadata(path)).unwrap();
    metadata.permissions().mode()
}

/// A scratch directory that starts empty.
#[cfg(test)]
fn scratch(name: &str) -> TempRoot {
    static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let unique = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let root = TempRoot::new(&format!("install-{unique}-{name}"));
    block_on(tokio::fs::create_dir_all(&root)).unwrap();
    root
}

#[cfg(test)]
fn host_in(root: &Path) -> LocalHost {
    let layout = Layout::new(
        root.join("repo"),
        root.join("stacks"),
        root.join("config/sops/age/keys.txt"),
    );
    LocalHost::new(layout)
}

#[cfg(test)]
fn file(path: &str, text: &str) -> RenderedFile {
    RenderedFile::new(RepoPath::new(path).unwrap(), FileText::new(text))
}

#[cfg(test)]
mod files {
    use super::*;

    #[test]
    fn the_age_key_is_generated_once_and_its_recipient_is_stable() {
        let root = scratch("age");
        let host = host_in(&root);
        let first = block_on(host.ensure_age_key()).unwrap();
        let second = block_on(host.ensure_age_key()).unwrap();
        assert_eq!(first, second);
        assert!(first.recipient().as_str().starts_with("age1"));
        let key = root.join("config/sops/age/keys.txt");
        let mode = mode_of(&key);
        assert_eq!(mode & 0o777, 0o600);
        let directory = key.parent().unwrap();
        let mode = mode_of(directory);
        assert_eq!(mode & 0o777, 0o700);
    }

    #[test]
    fn a_foreign_key_file_is_never_overwritten_and_never_printed() {
        let root = scratch("garbage");
        let key = root.join("config/sops/age/keys.txt");
        block_on(tokio::fs::create_dir_all(key.parent().unwrap())).unwrap();
        block_on(tokio::fs::write(&key, "not-a-key super-secret-material")).unwrap();
        let failure = block_on(host_in(&root).ensure_age_key()).unwrap_err();
        assert!(matches!(failure, InstallError::AgeKey(_)));
        assert!(!failure.to_string().contains("super-secret"), "{failure}");
        assert_eq!(read(&key), "not-a-key super-secret-material");
    }

    #[test]
    fn a_file_is_replaced_only_when_its_text_changes() {
        let root = scratch("write");
        let host = host_in(&root);
        let compose = file("aegis/agent/compose.yaml", "a: 1\n");
        let first = block_on(host.write(&compose, Existing::Replace)).unwrap();
        let again = block_on(host.write(&compose, Existing::Replace)).unwrap();
        let changed = file("aegis/agent/compose.yaml", "a: 2\n");
        let third = block_on(host.write(&changed, Existing::Replace)).unwrap();
        assert_eq!(
            [first, again, third],
            [Written::Changed, Written::Unchanged, Written::Changed]
        );
        let text = read(&root.join("stacks/aegis/agent/compose.yaml"));
        assert_eq!(text, "a: 2\n");
    }

    #[test]
    fn a_kept_file_survives_a_different_text_and_is_private() {
        let root = scratch("keep");
        let host = host_in(&root);
        let first = file("aegis/controller/controller.env", "first");
        let second = file("aegis/controller/controller.env", "second");
        block_on(host.write(&first, Existing::Keep)).unwrap();
        let kept = block_on(host.write(&second, Existing::Keep)).unwrap();
        assert_eq!(kept, Written::Unchanged);
        let path = root.join("stacks/aegis/controller/controller.env");
        assert_eq!(read(&path), "first");
        let mode = mode_of(&path);
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn the_repository_is_cloned_then_fetched_and_never_pushed() {
        let root = scratch("git");
        let origin = root.join("origin");
        git(&root, &["init", "--quiet", "origin"]);
        git(
            &origin,
            &["commit", "--quiet", "--allow-empty", "-m", "one"],
        );
        let host = host_in(&root);
        let url = RepoUrl::new(origin.display().to_string()).unwrap();
        block_on(host.ensure_checkout(&url)).unwrap();
        assert!(root.join("repo/.git").exists());
        git(
            &origin,
            &["commit", "--quiet", "--allow-empty", "-m", "two"],
        );
        block_on(host.ensure_checkout(&url)).unwrap();
        let log = git(&root.join("repo"), &["log", "--all", "--oneline"]);
        assert_eq!(log.lines().count(), 2);
    }

    #[test]
    fn a_failing_clone_names_git_and_not_the_url() {
        let root = scratch("badclone");
        let host = host_in(&root);
        let url = RepoUrl::new("/nonexistent/secret-token-repo").unwrap();
        let failure = block_on(host.ensure_checkout(&url)).unwrap_err();
        assert!(!failure.to_string().contains("secret-token"), "{failure}");
    }
}

#[cfg(test)]
fn git(directory: &Path, arguments: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(["-c", "commit.gpgsign=false", "-c", "user.name=t"])
        .args(["-c", "user.email=t@example.com", "-C"])
        .arg(directory)
        .args(arguments)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {arguments:?} failed");
    String::from_utf8(output.stdout).unwrap()
}

#[cfg(test)]
mod encryption {
    use super::*;

    #[test]
    fn the_credentials_are_encrypted_to_the_host_key_and_pass_the_sops_check() {
        let root = scratch("sops");
        let key = block_on(host_in(&root).ensure_age_key()).unwrap();
        let plain = Secret::new("TS_OAUTH_CLIENT_ID=abc\nTS_OAUTH_CLIENT_SECRET=hunter-two\n");
        let sealed = block_on(SopsEncrypt::new().encrypt(&plain, key.recipient())).unwrap();
        assert!(!sealed.as_str().contains("hunter-two"));
        assert!(sealed.as_str().contains(key.recipient().as_str()));
        let name = RepoPath::new("controller.env").unwrap();
        assert!(aegis_application::EncryptionCheck::is_encrypted(
            &SopsCheck,
            &name,
            sealed.as_str()
        ));
    }
}

#[cfg(test)]
mod compatibility {
    use super::*;

    const PLAIN: &str = "# note\nA=hunter2\nMULTI=one\\ntwo\nK_unencrypted=x\n";

    fn tool(program: &str, key: &Path, arguments: &[&str]) -> String {
        let output = std::process::Command::new(program)
            .env("SOPS_AGE_KEY_FILE", key)
            .args(arguments)
            .output()
            .unwrap();
        let failure = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{program}: {failure}");
        String::from_utf8(output.stdout).unwrap()
    }

    #[test]
    fn age_keygen_reads_the_generated_key() {
        let root = scratch("keygen");
        let generated = block_on(host_in(&root).ensure_age_key()).unwrap();
        let key = root.join("config/sops/age/keys.txt");
        let printed = tool("age-keygen", &key, &["-y", &key.to_string_lossy()]);
        assert_eq!(printed.trim(), generated.recipient().as_str());
        let lines: Vec<String> = read(&key).lines().map(str::to_owned).collect();
        assert!(lines[0].starts_with("# created: "), "{lines:?}");
        assert!(lines[1].ends_with(generated.recipient().as_str()));
        assert!(lines[2].starts_with("AGE-SECRET-KEY-1"));
    }

    #[test]
    fn sops_decrypts_and_updates_the_keys_of_what_aegis_encrypts() {
        let root = scratch("sops-reads");
        let key = block_on(host_in(&root).ensure_age_key()).unwrap();
        let plain = Secret::new(PLAIN);
        let sealed = block_on(SopsEncrypt::new().encrypt(&plain, key.recipient())).unwrap();
        let file = root.join("sealed.env");
        block_on(tokio::fs::write(&file, sealed.as_str())).unwrap();
        let identity = root.join("config/sops/age/keys.txt");
        let path = file.to_string_lossy();
        assert_eq!(tool("sops", &identity, &["decrypt", &path]), PLAIN);
        let recipient = key.recipient().as_str();
        let rules = root.join(".sops.yaml");
        let text = format!("creation_rules:\n  - age: {recipient}\n");
        block_on(tokio::fs::write(&rules, text)).unwrap();
        let rules = rules.to_string_lossy();
        tool(
            "sops",
            &identity,
            &["--config", &rules, "updatekeys", "--yes", &path],
        );
        assert_eq!(tool("sops", &identity, &["decrypt", &path]), PLAIN);
    }

    fn document(text: &str) -> serde_norway::Value {
        serde_norway::from_str(text).unwrap()
    }

    /// Aegis reads what real `sops` has just encrypted, in each format.
    fn assert_read_back(name: &str, text: &str) {
        let root = scratch("sops-writes");
        let key = block_on(host_in(&root).ensure_age_key()).unwrap();
        let identity = root.join("config/sops/age/keys.txt");
        let plain = root.join(name);
        block_on(tokio::fs::write(&plain, text)).unwrap();
        let recipient = key.recipient().as_str();
        let path = plain.to_string_lossy();
        let sealed = tool("sops", &identity, &["encrypt", "--age", recipient, &path]);
        block_on(tokio::fs::write(&plain, sealed)).unwrap();
        let printed = tool("sops", &identity, &["decrypt", &path]);
        let decryptor = SopsDecrypt::with_key_file(identity);
        let location = HostPath::new(path.into_owned()).unwrap();
        let opened = block_on(decryptor.decrypt(&location)).unwrap();
        match name.rsplit_once('.').unwrap().1 {
            "yaml" | "json" => assert_eq!(document(opened.expose()), document(&printed)),
            _ => assert_eq!(opened.expose(), printed),
        }
    }

    #[test]
    fn aegis_decrypts_what_sops_has_just_encrypted_in_each_format() {
        assert_read_back("a.env", PLAIN);
        assert_read_back("a.ini", "top = 1\n\n[s]\n; c\nk = v w\nlonger_key = 2\n");
        assert_read_back("a.yaml", "a: 1\nb:\n  - x\n  - true\nc: 1.5\n");
        assert_read_back("a.json", "{\"b\": \"two\", \"a\": [1, false, null]}");
    }
}

#[cfg(test)]
struct Fake {
    log: PathBuf,
    program: PathBuf,
    _root: Option<TempRoot>,
}

#[cfg(test)]
impl Fake {
    fn install(root: &Path, body: &str) -> Self {
        let log = root.join("docker.log");
        let script = format!(
            "#!/bin/sh\necho \"ARGS:$*\" >> {log}\necho \"KEY:${{AEGIS_TS_AUTHKEY-unset}}\" >> {log}\n{body}\n",
            log = log.display()
        );
        let program = root.join("fake-docker");
        block_on(tokio::fs::write(&program, script)).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        Self {
            log,
            program,
            _root: None,
        }
    }

    fn keeping(self, root: TempRoot) -> Self {
        Self {
            _root: Some(root),
            ..self
        }
    }

    fn logged(&self) -> String {
        block_on(tokio::fs::read_to_string(&self.log)).unwrap_or_default()
    }

    fn program(&self) -> String {
        self.program.display().to_string()
    }
}

#[cfg(test)]
mod compose {
    use super::*;

    fn stacks(body: &str) -> (Fake, ComposeStacks) {
        let root = scratch("compose");
        let directory = root.join("stacks/aegis/agent");
        block_on(tokio::fs::create_dir_all(&directory)).unwrap();
        let text = "services:\n  agent:\n    image: \"x:1\"\n";
        block_on(tokio::fs::write(directory.join("compose.yaml"), text)).unwrap();
        let fake = Fake::install(&root, body);
        let runner = ComposeStacks::with_program(fake.program(), root.join("stacks"));
        (fake.keeping(root), runner)
    }

    fn agent() -> StackName {
        StackName::new("agent").unwrap()
    }

    #[test]
    fn the_key_reaches_compose_through_the_environment_only() {
        let (fake, runner) = stacks("exit 0");
        let key = AuthKey::new("tskey-auth-one");
        block_on(runner.start(&agent(), Some(&key))).unwrap();
        let logged = fake.logged();
        assert!(logged.contains("KEY:tskey-auth-one"));
        assert!(logged.contains("compose -p aegis-agent -f compose.yaml"));
        assert!(
            !logged.contains("ARGS:")
                || !logged
                    .lines()
                    .any(|line| line.starts_with("ARGS:") && line.contains("tskey"))
        );
    }

    #[test]
    fn without_a_key_compose_gets_no_key_variable() {
        let (fake, runner) = stacks("exit 0");
        block_on(runner.start(&agent(), None)).unwrap();
        assert!(fake.logged().contains("KEY:unset"));
    }

    fn listing(rows: &str) -> String {
        format!(
            "case \" $* \" in\n*\" config \"*) echo agent;;\n*\" ps \"*) printf '%s' '{rows}';;\nesac"
        )
    }

    #[test]
    fn a_stack_whose_services_all_run_is_running() {
        let (fake, runner) = stacks(&listing("agent|running|\n"));
        assert!(block_on(runner.is_running(&agent())).unwrap());
        assert!(!fake.logged().contains(" up "));
    }

    #[test]
    fn a_healthy_service_counts_as_running() {
        let (_fake, runner) = stacks(&listing("agent|running|healthy\n"));
        assert!(block_on(runner.is_running(&agent())).unwrap());
    }

    #[test]
    fn a_service_that_is_still_starting_is_not_running() {
        let (_fake, runner) = stacks(&listing("agent|running|starting\n"));
        assert!(!block_on(runner.is_running(&agent())).unwrap());
    }

    #[test]
    fn an_exited_or_missing_service_is_not_running() {
        let (_fake, exited) = stacks(&listing("agent|exited|\n"));
        assert!(!block_on(exited.is_running(&agent())).unwrap());
        let (_fake, missing) = stacks(&listing(""));
        assert!(!block_on(missing.is_running(&agent())).unwrap());
    }

    /// A fake `docker` that lists the leftover `Created` container of a failed recreate for the
    /// project label filter and everything else as empty, and logs every call.
    fn leftover(ids: &str, remove: &str) -> String {
        format!(
            "case \" $* \" in\n*\" compose \"*) exit 0;;\n*\" ps \"*) printf '%s' '{ids}';;\n*\" rm \"*) {remove};;\nesac"
        )
    }

    #[test]
    fn the_created_containers_of_a_failed_recreate_are_removed() {
        let (fake, runner) = stacks(&leftover("3f2a9c\nb71d04\n", "exit 0"));
        block_on(runner.clear_stale(&agent())).unwrap();
        let logged = fake.logged();
        assert!(logged.contains("label=com.docker.compose.project=aegis-agent"));
        assert!(logged.contains("status=created"));
        assert!(logged.contains("ARGS:rm 3f2a9c b71d04"), "{logged}");
    }

    #[test]
    fn a_stack_without_leftovers_removes_nothing() {
        let (fake, runner) = stacks(&leftover("", "exit 0"));
        block_on(runner.clear_stale(&agent())).unwrap();
        assert!(!fake.logged().contains("ARGS:rm"));
    }

    #[test]
    fn only_created_containers_are_ever_selected() {
        let (fake, runner) = stacks(&leftover("3f2a9c\n", "exit 0"));
        block_on(runner.clear_stale(&agent())).unwrap();
        let logged = fake.logged();
        assert!(!logged.contains("status=running"));
        assert!(!logged.contains("status=exited"));
        assert!(!logged.contains("rm -f"));
    }

    #[test]
    fn a_failed_removal_names_the_command_that_fixes_it() {
        let (_fake, runner) = stacks(&leftover("3f2a9c\n", "exit 1"));
        let failure = block_on(runner.clear_stale(&agent()))
            .unwrap_err()
            .to_string();
        assert!(failure.contains("docker rm"), "{failure}");
        assert!(failure.contains("aegis-agent"), "{failure}");
    }

    #[test]
    fn a_compose_failure_never_leaks_the_key() {
        let (_fake, runner) = stacks("echo \"boom $AEGIS_TS_AUTHKEY\" >&2\nexit 1");
        let key = AuthKey::new("tskey-auth-leaky");
        let failure = block_on(runner.start(&agent(), Some(&key))).unwrap_err();
        assert!(
            !failure.to_string().contains("tskey-auth-leaky"),
            "{failure}"
        );
    }
}

/// A `HostFiles` that writes for real below a scratch directory but fakes the key and the clone.
#[cfg(test)]
struct Disk {
    host: LocalHost,
    key: HostKey,
}

#[cfg(test)]
impl HostAccount for Disk {
    fn account(
        &self,
        _create: CreateUser,
    ) -> impl Future<Output = Result<AgentAccount, InstallError>> + Send {
        let account = AgentAccount::new(OwnerId::new(964), GroupId::new(964), GroupId::new(963));
        ready(Ok(account))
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
impl HostFiles for Disk {
    fn ensure_age_key(&self) -> impl Future<Output = Result<HostKey, InstallError>> + Send {
        ready(Ok(self.key.clone()))
    }

    fn ensure_checkout(
        &self,
        _repo: &RepoUrl,
    ) -> impl Future<Output = Result<(), InstallError>> + Send {
        ready(Ok(()))
    }

    fn fleet_images(&self) -> impl Future<Output = Result<ImagePins, InstallError>> + Send {
        self.host.fleet_images()
    }

    fn write(
        &self,
        file: &RenderedFile,
        existing: Existing,
    ) -> impl Future<Output = Result<Written, InstallError>> + Send {
        self.host.write(file, existing)
    }
}

#[cfg(test)]
struct Joined;

#[cfg(test)]
impl NodeKeys for Joined {
    fn key_for(
        &self,
        _seat: &NodeSeat,
    ) -> impl Future<Output = Result<Option<AuthKey>, InstallError>> + Send {
        ready(Ok(None))
    }
}

#[cfg(test)]
#[derive(Default)]
struct Started(Mutex<Vec<String>>);

#[cfg(test)]
impl StackRunner for &Started {
    fn is_running(
        &self,
        _stack: &StackName,
    ) -> impl Future<Output = Result<bool, InstallError>> + Send {
        ready(Ok(false))
    }

    fn clear_stale(
        &self,
        _stack: &StackName,
    ) -> impl Future<Output = Result<(), InstallError>> + Send {
        ready(Ok(()))
    }

    fn start(
        &self,
        stack: &StackName,
        _key: Option<&AuthKey>,
    ) -> impl Future<Output = Result<(), InstallError>> + Send {
        self.0.lock().unwrap().push(stack.to_string());
        ready(Ok(()))
    }
}

#[cfg(test)]
fn render_to_disk(root: &Path, choice: ControllerChoice) -> PathBuf {
    install_on_disk(root, choice);
    root.join("stacks")
}

#[cfg(test)]
fn install_on_disk(root: &Path, choice: ControllerChoice) -> aegis_application::InstallReport {
    install_with(root, choice, SopsEncrypt::new())
}

/// A cipher that "encrypts" to the plaintext, so a test can read what the controller will see.
#[cfg(test)]
struct Clear;

#[cfg(test)]
impl SecretEncryptor for Clear {
    fn encrypt(
        &self,
        plaintext: &Secret,
        _recipient: &aegis_application::AgeRecipient,
    ) -> impl Future<Output = Result<FileText, InstallError>> + Send {
        ready(Ok(FileText::new(plaintext.expose())))
    }
}

#[cfg(test)]
fn install_with<Cipher: SecretEncryptor + Sync>(
    root: &Path,
    choice: ControllerChoice,
    cipher: Cipher,
) -> aegis_application::InstallReport {
    let host = host_in(root);
    let key = block_on(host.ensure_age_key()).unwrap();
    let sources = Sources::new(
        RepoUrl::new("git@github.com:me/infra.git").unwrap(),
        ControllerUrl::new("https://jao-server-aegis-controller.tailnet.ts.net:7480").unwrap(),
        HostPath::new("/var/lib/aegis/repo").unwrap(),
    );
    let image = ImageTag::new("0.1.0").unwrap();
    let plan = InstallPlan::new(HostName::new("jao-server").unwrap(), sources, image);
    let disk = Disk { host, key };
    let started = Started::default();
    let install = Install::new(HostSide::new(disk, cipher), Joined, &started);
    block_on(install.run(&plan.with_controller(choice))).unwrap()
}

#[cfg(test)]
const OAUTH_DOTENV: &str = "AEGIS_TS_CLIENT_ID=a\nAEGIS_TS_CLIENT_SECRET=b\n";

#[cfg(test)]
fn controller() -> ControllerChoice {
    let tags = TailnetTags::new(vec![TailnetTag::new("tag:app").unwrap()]);
    let setup = ControllerSetup::new(Secret::new(OAUTH_DOTENV), tags);
    ControllerChoice::Install(setup)
}

#[cfg(test)]
fn supplies(text: &str, name: &str) -> bool {
    text.contains(&format!("{name}=")) || text.contains(&format!("{name}:"))
}

#[cfg(test)]
mod rendered {
    use super::*;

    fn validated(stacks: &Path) -> aegis_application::Outcome {
        let repo = FsRepo::new(stacks);
        let loaded = load_desired_state(&repo, &SerdeStackParser::offline());
        validate_desired_state(&loaded, &repo, &SopsCheck)
    }

    fn rejected(outcome: &aegis_application::Outcome) -> Vec<String> {
        let rejected = outcome.rejected().iter();
        let found = rejected.flat_map(|rejection| rejection.violations().iter());
        found.map(ToString::to_string).collect()
    }

    #[test]
    fn the_rendered_agent_and_controller_stacks_pass_the_agents_own_validation() {
        let root = scratch("validate");
        let stacks = render_to_disk(&root, controller());
        let outcome = validated(&stacks);
        assert_eq!(rejected(&outcome), Vec::<String>::new());
        let names = outcome.state().reserved().iter();
        let names: Vec<String> = names.map(|stack| stack.name().to_string()).collect();
        assert_eq!(names, ["agent", "controller"]);
    }

    #[test]
    fn the_controller_stack_provides_every_variable_the_controller_requires() {
        let root = scratch("required");
        install_with(&root, controller(), Clear);
        let directory = root.join("stacks/aegis/controller");
        let provided = format!(
            "{}{}",
            read(&directory.join("compose.yaml")),
            read(&directory.join("controller.env"))
        );
        let required = aegis_adapters::api::CONTROLLER_REQUIRED
            .iter()
            .chain(aegis_adapters::api::REPOSITORY_REQUIRED.iter());
        let missing = required.filter(|name| !supplies(&provided, name));
        assert_eq!(missing.collect::<Vec<_>>(), Vec::<&&str>::new());
        assert!(provided.contains("AEGIS_LISTEN:"));
    }

    #[test]
    fn the_controller_stack_leaves_the_dashboard_to_the_image() {
        let root = scratch("dashboard");
        install_with(&root, controller(), Clear);
        let directory = root.join("stacks/aegis/controller");
        let provided = format!(
            "{}{}",
            read(&directory.join("compose.yaml")),
            read(&directory.join("controller.env"))
        );
        assert!(!supplies(&provided, "AEGIS_WEB_DIR"));
    }

    #[test]
    fn a_second_install_rewrites_nothing() {
        let root = scratch("twice");
        render_to_disk(&root, controller());
        let env = root.join("stacks/aegis/controller/controller.env");
        let before = read(&env);
        render_to_disk(&root, controller());
        assert_eq!(read(&env), before);
    }

    #[test]
    fn a_second_install_reports_nothing_to_do_and_keeps_every_file_byte_identical() {
        let root = scratch("noop");
        let first = install_on_disk(&root, controller());
        let compose = root.join("stacks/aegis/agent/compose.yaml");
        let before = read(&compose);
        let second = install_on_disk(&root, controller());
        assert!(!first.is_noop());
        assert!(second.is_noop(), "{second}");
        assert_eq!(read(&compose), before);
    }

    #[test]
    fn the_agent_alone_leaves_no_controller_directory() {
        let root = scratch("agent-only");
        let stacks = render_to_disk(&root, ControllerChoice::Skip);
        assert!(stacks.join("aegis/agent/compose.yaml").exists());
        assert!(!stacks.join("aegis/controller").exists());
    }

    #[test]
    fn a_checkout_without_a_fleet_file_pins_nothing() {
        let root = scratch("no-fleet");
        let found = block_on(host_in(&root).fleet_images()).unwrap();
        assert!(found.is_empty());
    }

    #[test]
    fn the_fleet_file_of_the_checkout_pins_the_sidecar_images() {
        let root = scratch("fleet");
        let aegis = root.join("repo/aegis");
        block_on(tokio::fs::create_dir_all(&aegis)).unwrap();
        block_on(tokio::fs::write(
            aegis.join("aegis.toml"),
            "[images]\ntailscale = \"tailscale/tailscale:v9.9.9\"\n",
        ))
        .unwrap();
        let found = block_on(host_in(&root).fleet_images()).unwrap();
        let wanted = ImageRef::new("tailscale/tailscale:v9.9.9").unwrap();
        assert_eq!(found.tailscale(), Some(&wanted));
        assert_eq!(found.caddy(), None);
    }

    #[test]
    fn an_invalid_fleet_file_stops_the_install_instead_of_falling_back() {
        let root = scratch("bad-fleet");
        let aegis = root.join("repo/aegis");
        block_on(tokio::fs::create_dir_all(&aegis)).unwrap();
        block_on(tokio::fs::write(
            aegis.join("aegis.toml"),
            "[images]\ncaddy = \"caddy:latest\"\n",
        ))
        .unwrap();
        let failure = block_on(host_in(&root).fleet_images()).unwrap_err();
        assert!(matches!(failure, InstallError::Fleet(_)), "{failure}");
        assert!(
            failure.to_string().contains("aegis/aegis.toml"),
            "{failure}"
        );
    }
}

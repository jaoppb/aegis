//! The `aegis` user of bootstrap on the real filesystem, with the programs it runs (`getent`,
//! `useradd`, `chown`, `install`, `systemd-tmpfiles`) replaced by a recorder.

use std::future::Future;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use aegis_adapters::bootstrap::{Layout, LocalHost};
use aegis_application::{
    AgentAccount, BootstrapError, CreateUser, Execute, Exit, Fix, GroupId, HostAccount, OwnerId,
    ProcessOutput, ProcessRequest, Reason,
};
use aegis_application::{Fixes, Printed};

/// Records every program run and answers `getent` from a script.
#[cfg(test)]
#[derive(Default)]
struct Recorder {
    runs: Mutex<Vec<String>>,
    passwd: Mutex<Vec<Option<String>>>,
}

#[cfg(test)]
impl Recorder {
    /// Answers `getent` with `answers` in turn: a line, or none for "no such user".
    fn knowing(answers: Vec<Option<&str>>) -> Self {
        let answers = answers.into_iter().rev();
        Self {
            runs: Mutex::default(),
            passwd: Mutex::new(answers.map(|line| line.map(str::to_owned)).collect()),
        }
    }

    fn runs(&self) -> Vec<String> {
        self.runs.lock().unwrap().clone()
    }
}

#[cfg(test)]
fn line(request: &ProcessRequest) -> String {
    let arguments = request.argument_list().as_slice().iter();
    let arguments: Vec<&str> = arguments
        .map(aegis_application::process::Argument::as_str)
        .collect();
    format!("{} {}", request.program().as_str(), arguments.join(" "))
}

#[cfg(test)]
impl Execute for Recorder {
    fn execute(
        &self,
        request: &ProcessRequest,
        _limit: Duration,
    ) -> impl Future<Output = Result<ProcessOutput, Reason>> + Send {
        self.runs.lock().unwrap().push(line(request));
        let answer = (request.program().as_str() == "getent")
            .then(|| self.passwd.lock().unwrap().pop())
            .flatten();
        let output = match answer {
            Some(Some(found)) => (Exit::code(0), found),
            Some(None) => (Exit::code(2), String::new()),
            None => (Exit::code(0), String::new()),
        };
        let printed = Printed::new(output.1.into_bytes());
        std::future::ready(Ok(ProcessOutput::new(
            output.0,
            printed,
            Printed::default(),
        )))
    }
}

#[cfg(test)]
fn block_on<Output>(future: impl Future<Output = Output>) -> Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(future)
}

#[cfg(test)]
fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("aegis-account-{}-{name}", std::process::id()));
    block_on(tokio::fs::remove_dir_all(&root)).ok();
    block_on(tokio::fs::create_dir_all(&root)).unwrap();
    root
}

#[cfg(test)]
fn host(root: &Path, runner: Recorder) -> LocalHost<Recorder> {
    let key = root.join("state/home/.config/sops/age/keys.txt");
    let layout = Layout::new(root.join("state/repo"), root.join("state/stacks"), key);
    let socket = root.join("docker.sock");
    block_on(tokio::fs::write(&socket, "")).unwrap();
    let system = layout
        .with_state(root.join("state"))
        .with_tmpfiles(root.join("tmpfiles.conf"))
        .with_runtime(root.join("run"))
        .with_socket(socket);
    LocalHost::with_runner(system, runner)
}

/// The account of a user other than the one running the test, so every scratch path is foreign.
#[cfg(test)]
fn stranger(root: &Path) -> AgentAccount {
    let uid = block_on(tokio::fs::metadata(root)).unwrap().uid();
    AgentAccount::new(
        OwnerId::new(uid.saturating_add(1)),
        GroupId::new(964),
        GroupId::new(963),
    )
}

#[cfg(test)]
fn mine(root: &Path) -> AgentAccount {
    let uid = block_on(tokio::fs::metadata(root)).unwrap().uid();
    AgentAccount::new(OwnerId::new(uid), GroupId::new(964), GroupId::new(963))
}

#[cfg(test)]
mod lookup {
    use super::*;

    const FOUND: &str = "aegis:x:964:962:Aegis:/var/lib/aegis:/usr/sbin/nologin\n";

    #[test]
    fn an_existing_user_is_read_with_the_group_of_the_docker_socket() {
        let root = scratch("found");
        let local = host(&root, Recorder::knowing(vec![Some(FOUND)]));
        let account = block_on(local.account(CreateUser::Refuse)).unwrap();
        let socket_gid = block_on(tokio::fs::metadata(root.join("docker.sock")))
            .unwrap()
            .gid();
        assert_eq!(account.user(), "964:962");
        assert_eq!(account.docker_group(), socket_gid.to_string());
    }

    #[test]
    fn a_missing_user_is_refused_unless_it_may_be_created() {
        let root = scratch("missing");
        let local = host(&root, Recorder::knowing(vec![None]));
        let refused = block_on(local.account(CreateUser::Refuse)).unwrap_err();
        assert_eq!(refused, BootstrapError::NoAccount);
    }

    #[test]
    fn a_missing_user_is_created_as_a_system_user_with_its_group_and_read_back() {
        let root = scratch("create");
        let answers = vec![None, Some(FOUND)];
        let local = host(&root, Recorder::knowing(answers));
        let account = block_on(local.account(CreateUser::Create)).unwrap();
        assert_eq!(account.user(), "964:962");
        let runs = local_runs(&local);
        assert_eq!(
            runs[1],
            "useradd --system --user-group --home-dir /var/lib/aegis --shell /usr/sbin/nologin aegis"
        );
        assert_eq!(runs.len(), 3);
    }

    #[test]
    fn a_docker_socket_that_is_missing_is_reported_without_the_user_being_blamed() {
        let root = scratch("nosocket");
        let local = host(&root, Recorder::knowing(vec![Some(FOUND)]));
        block_on(tokio::fs::remove_file(root.join("docker.sock"))).unwrap();
        let failure = block_on(local.account(CreateUser::Refuse)).unwrap_err();
        assert!(
            matches!(failure, BootstrapError::DockerSocket(_)),
            "{failure}"
        );
    }
}

#[cfg(test)]
fn local_runs(local: &LocalHost<Recorder>) -> Vec<String> {
    local.runner().runs()
}

#[cfg(test)]
mod fixes {
    use super::*;

    fn lay_out(root: &Path) {
        block_on(tokio::fs::create_dir_all(root.join("state/repo/.git"))).unwrap();
        block_on(tokio::fs::create_dir_all(root.join("state/stacks"))).unwrap();
    }

    #[test]
    fn an_install_the_user_owns_needs_nothing() {
        let root = scratch("owned");
        lay_out(&root);
        let local = host(&root, Recorder::default());
        let fixes = block_on(local.fixes(&mine(&root))).unwrap();
        assert!(fixes.is_empty());
    }

    #[test]
    fn a_fresh_host_needs_nothing() {
        let root = scratch("fresh");
        let local = host(&root, Recorder::default());
        assert!(block_on(local.fixes(&stranger(&root))).unwrap().is_empty());
    }

    #[test]
    fn a_foreign_state_directory_is_one_fix_that_covers_what_is_inside_it() {
        let root = scratch("foreign");
        lay_out(&root);
        let local = host(&root, Recorder::default());
        let fixes = block_on(local.fixes(&stranger(&root))).unwrap();
        let state = format!("chown -R aegis:aegis '{}'", root.join("state").display());
        assert_eq!(fixes.to_string(), format!("\n  {state}"));
    }

    #[test]
    fn what_a_root_agent_left_in_the_runtime_directory_is_a_fix_chown_runs_by_itself() {
        let root = scratch("runtime");
        lay_out(&root);
        block_on(tokio::fs::create_dir_all(root.join("run/aegis"))).unwrap();
        let local = host(&root, Recorder::default());
        assert!(block_on(local.fixes(&mine(&root))).unwrap().is_empty());
        let fixes = block_on(local.fixes(&stranger(&root))).unwrap();
        let runtime = format!("chown -R aegis:aegis '{}'", root.join("run").display());
        assert!(fixes.to_string().contains(&runtime), "{fixes}");
        assert!(fixes.manual().is_empty());
    }

    #[test]
    fn a_key_directory_outside_the_state_directory_is_a_fix_chown_never_runs_by_itself() {
        let root = scratch("ssh");
        lay_out(&root);
        let keys = root.join("keys");
        block_on(tokio::fs::create_dir_all(&keys)).unwrap();
        let layout = Layout::new(
            root.join("state/repo"),
            root.join("state/stacks"),
            root.join("state/key"),
        )
        .with_ssh_key_dir(keys);
        let system = layout
            .with_state(root.join("state"))
            .with_tmpfiles(root.join("t.conf"))
            .with_socket(root.join("s"));
        let local = LocalHost::with_runner(system, Recorder::default());
        assert!(block_on(local.fixes(&mine(&root))).unwrap().is_empty());
        let stranger = block_on(local.fixes(&stranger(&root))).unwrap();
        assert_eq!(stranger.manual().iter().count(), 1);
        assert!(matches!(
            stranger.manual().iter().next(),
            Some(Fix::OwnElsewhere(_))
        ));
    }

    fn legacy_host(root: &Path) -> (LocalHost<Recorder>, PathBuf, PathBuf) {
        lay_out(root);
        let old = root.join("root-home/keys.txt");
        block_on(tokio::fs::create_dir_all(old.parent().unwrap())).unwrap();
        block_on(tokio::fs::write(&old, "key")).unwrap();
        let key = root.join("state/home/.config/sops/age/keys.txt");
        let layout = Layout::new(
            root.join("state/repo"),
            root.join("state/stacks"),
            key.clone(),
        )
        .with_legacy_key(old.clone())
        .with_state(root.join("state"))
        .with_tmpfiles(root.join("t.conf"))
        .with_socket(root.join("s"));
        (
            LocalHost::with_runner(layout, Recorder::default()),
            old,
            key,
        )
    }

    #[test]
    fn an_age_key_left_in_the_old_place_is_offered_a_copy_to_the_new_one() {
        let root = scratch("legacy");
        let (local, old, key) = legacy_host(&root);
        let fixes = block_on(local.fixes(&mine(&root))).unwrap();
        let expected = format!(
            "\n  install -D -m 0600 -o aegis -g aegis '{}' '{}'",
            old.display(),
            key.display()
        );
        assert_eq!(fixes.to_string(), expected);
    }

    #[test]
    fn an_age_key_that_is_already_in_the_new_place_is_never_copied_over() {
        let root = scratch("legacy-kept");
        let (local, _old, key) = legacy_host(&root);
        block_on(tokio::fs::create_dir_all(key.parent().unwrap())).unwrap();
        block_on(tokio::fs::write(&key, "key")).unwrap();
        assert!(block_on(local.fixes(&mine(&root))).unwrap().is_empty());
    }
}

#[cfg(test)]
mod handover {
    use super::*;

    #[test]
    fn the_fixes_run_chown_without_following_links_and_install_with_the_user_ids() {
        let root = scratch("apply");
        let local = host(&root, Recorder::default());
        let path = aegis_domain::HostPath::new("/var/lib/aegis").unwrap();
        let key = aegis_domain::HostPath::new("/new/keys.txt").unwrap();
        let old = aegis_domain::HostPath::new("/old/keys.txt").unwrap();
        let fixes = Fixes::none()
            .with(Fix::Own(path))
            .with(Fix::CopyKey(old, key));
        block_on(local.apply(&fixes, &mine(&root))).unwrap();
        let uid = block_on(tokio::fs::metadata(&root)).unwrap().uid();
        assert_eq!(
            local_runs(&local),
            [
                format!("chown -R -h {uid}:964 /var/lib/aegis"),
                format!("install -D -m 0600 -o {uid} -g 964 /old/keys.txt /new/keys.txt"),
            ]
        );
    }

    #[test]
    fn handing_over_gives_the_state_to_the_user_and_keeps_the_runtime_directory_at_every_boot() {
        let root = scratch("hand");
        let local = host(&root, Recorder::default());
        block_on(tokio::fs::create_dir_all(root.join("state/repo"))).unwrap();
        block_on(local.hand_over(&mine(&root))).unwrap();
        let uid = block_on(tokio::fs::metadata(&root)).unwrap().uid();
        let state = root.join("state");
        let runs = local_runs(&local);
        assert_eq!(
            runs[0],
            format!("chown -R -h {uid}:964 {}", state.display())
        );
        assert_eq!(
            runs[1],
            format!(
                "chown -R -h {uid}:964 {}",
                root.join("state/repo").display()
            )
        );
        let tmpfiles = root.join("tmpfiles.conf");
        assert_eq!(
            runs.last().unwrap(),
            &format!("systemd-tmpfiles --create {}", tmpfiles.display())
        );
        let text = block_on(tokio::fs::read_to_string(&tmpfiles)).unwrap();
        assert_eq!(text, "d /run/aegis-agent 0700 aegis aegis -\n");
    }

    #[test]
    fn handing_over_creates_the_state_directory_of_the_agent_for_the_user() {
        let root = scratch("hand-markers");
        let local = host(&root, Recorder::default());
        block_on(local.hand_over(&mine(&root))).unwrap();
        let uid = block_on(tokio::fs::metadata(&root)).unwrap().uid();
        let markers = root.join("state/state");
        assert!(block_on(tokio::fs::try_exists(&markers)).unwrap());
        let chown = format!("chown -R -h {uid}:964 {}", markers.display());
        assert!(local_runs(&local).contains(&chown));
    }
}

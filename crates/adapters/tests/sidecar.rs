//! The sidecar decorator around a compose runner: the real tmpfs store, a fake state probe, a fake
//! controller and a fake runner that reads what Compose would see while it runs.

use std::collections::BTreeMap;
use std::future::{Future, ready};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use aegis_adapters::allowlist;
use aegis_adapters::{DecryptingCompose, SecretPorts, SidecarCompose, SidecarPorts, TmpfsStore};
use aegis_application::{
    AuthKey, BuiltServices, ComposeError, ComposeRunner, DecryptError, DeployRequest, EnrollError,
    Enrolled, EnrollmentRequest, Environment, Exposure, ExtraFiles, Extras, Grant, Reason,
    SecretDecryptor, SecretStore, SidecarEnroller, Slot, StateLocation, StateProbe, StateVolume,
    Target,
};
use aegis_domain::{
    CommitSha, HostPath, NodeLabel, Port, ProjectName, RepoPath, Route, RoutePath, Routes, Secret,
    SecretName, ServiceName, SlotName, StackName, TailnetName, TailnetNode, TailnetNodes,
    TailnetTag, TailnetTags,
};
use serde_norway::Value;

pub mod temp_root;
use temp_root::TempRoot;

const KEY: &str = "tskey-auth-minted-secret";

#[cfg(test)]
struct Probe(Result<StateVolume, &'static str>);

/// Reports `Populated` for the listed volumes and `Empty` for any other.
#[cfg(test)]
struct PerVolume(Vec<&'static str>);

#[cfg(test)]
impl StateProbe for PerVolume {
    fn probe(
        &self,
        location: &StateLocation,
    ) -> impl Future<Output = Result<StateVolume, Reason>> + Send {
        let known = self.0.contains(&location.volume().as_str());
        let state = [StateVolume::Empty, StateVolume::Populated][usize::from(known)];
        ready(Ok(state))
    }
}

#[cfg(test)]
impl StateProbe for Probe {
    fn probe(
        &self,
        _location: &StateLocation,
    ) -> impl Future<Output = Result<StateVolume, Reason>> + Send {
        ready(self.0.map_err(|text| Reason::new(&text)))
    }
}

/// Answers like a controller and remembers what it was asked.
#[cfg(test)]
struct Desk {
    answer: Result<Enrolled, &'static str>,
    asked: Arc<Mutex<Vec<EnrollmentRequest>>>,
}

#[cfg(test)]
impl SidecarEnroller for Desk {
    fn enroll(
        &self,
        request: &EnrollmentRequest,
    ) -> impl Future<Output = Result<Grant, EnrollError>> + Send {
        self.asked.lock().unwrap().push(request.clone());
        let tailnet = TailnetName::new("taildfab0.ts.net").unwrap();
        ready(match &self.answer {
            Ok(enrolled) => Ok(Grant::new(tailnet, enrolled.clone())),
            Err(text) => Err(EnrollError::Controller(Reason::new(text))),
        })
    }
}

/// Mints a key only for a node whose state volume is empty, like the controller.
#[cfg(test)]
struct StateAwareDesk;

#[cfg(test)]
impl SidecarEnroller for StateAwareDesk {
    fn enroll(
        &self,
        request: &EnrollmentRequest,
    ) -> impl Future<Output = Result<Grant, EnrollError>> + Send {
        let tailnet = TailnetName::new("taildfab0.ts.net").unwrap();
        let enrolled = match request.state() {
            StateVolume::Empty => minted(),
            StateVolume::Populated => Enrolled::AlreadyEnrolled,
        };
        ready(Ok(Grant::new(tailnet, enrolled)))
    }
}

/// What the runner saw while it ran.
#[derive(Debug, Clone)]
#[cfg(test)]
struct Seen {
    override_text: String,
    key_variable: Option<String>,
    keys: BTreeMap<String, String>,
    other_variable: Option<String>,
    dotenv: Option<String>,
    files: Vec<PathBuf>,
}

/// The auth key variables of `variables`, by name.
#[cfg(test)]
fn key_variables(variables: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let keyed = variables
        .iter()
        .filter(|entry| entry.0.starts_with("AEGIS_TS_AUTHKEY_"));
    keyed
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect()
}

#[cfg(test)]
impl Seen {
    fn from_request(request: &DeployRequest, override_text: String, files: Vec<PathBuf>) -> Self {
        let variables = request.extras().environment().variables();
        Self {
            override_text,
            key_variable: variables.get("AEGIS_TS_AUTHKEY_VAULTWARDEN").cloned(),
            keys: key_variables(variables),
            other_variable: variables.get("KEPT").cloned(),
            dotenv: request.extras().dotenv().map(ToString::to_string),
            files,
        }
    }
}

#[cfg(test)]
struct Runner {
    failure: Option<&'static str>,
    seen: Arc<Mutex<Vec<Seen>>>,
}

#[cfg(test)]
impl ComposeRunner for Runner {
    async fn converge(&self, request: &DeployRequest) -> Result<(), ComposeError> {
        let files: Vec<PathBuf> = request
            .extras()
            .files()
            .as_slice()
            .iter()
            .map(|file| PathBuf::from(file.as_str()))
            .collect();
        let text = read_all(&files).await;
        let seen = Seen::from_request(request, text, files);
        self.seen.lock().unwrap().push(seen);
        self.failure
            .map_or(Ok(()), |text| Err(ComposeError::new(Reason::new(&text))))
    }
}

#[cfg(test)]
struct Harness {
    compose: SidecarCompose<Runner, Probe, Desk, TmpfsStore>,
    seen: Arc<Mutex<Vec<Seen>>>,
    asked: Arc<Mutex<Vec<EnrollmentRequest>>>,
    store: TmpfsStore,
}

#[cfg(test)]
fn harness(
    name: &str,
    probe: Result<StateVolume, &'static str>,
    answer: Result<Enrolled, &'static str>,
) -> Harness {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let asked = Arc::new(Mutex::new(Vec::new()));
    let root =
        PathBuf::from("/dev/shm").join(format!("aegis-sidecar-{}-{name}", std::process::id()));
    let store = TmpfsStore::rooted_at(root);
    let runner = Runner {
        failure: None,
        seen: seen.clone(),
    };
    let desk = Desk {
        answer,
        asked: asked.clone(),
    };
    let ports = SidecarPorts::new(Probe(probe), desk, store.clone());
    Harness {
        compose: SidecarCompose::new(runner, ports),
        seen,
        asked,
        store,
    }
}

#[cfg(test)]
fn exposure() -> Exposure {
    let nodes = TailnetNodes::new(vec![web_node("vaultwarden")]);
    Exposure::new(nodes, tags())
}

#[cfg(test)]
fn tags() -> TailnetTags {
    std::iter::once(TailnetTag::new("tag:app").unwrap()).collect()
}

/// A node named `hostname` that serves a service of that name over HTTPS.
#[cfg(test)]
fn web_node(hostname: &str) -> TailnetNode {
    let route = Route::new(
        RoutePath::new("/").unwrap(),
        ServiceName::new(hostname).unwrap(),
        Port::new(80).unwrap(),
    );
    TailnetNode::new(NodeLabel::new(hostname).unwrap()).with_routes(Routes::new(vec![route]))
}

/// A node named `hostname` that `services` join.
#[cfg(test)]
fn raw_node(hostname: &str, services: &[&str]) -> TailnetNode {
    let joined = services.iter().map(|text| ServiceName::new(*text).unwrap());
    TailnetNode::new(NodeLabel::new(hostname).unwrap()).with_join(joined.collect())
}

#[cfg(test)]
fn request(exposure: Option<Exposure>) -> DeployRequest {
    let project = ProjectName::for_stack(&StackName::new("vaultwarden").unwrap()).unwrap();
    let target = Target::new(project, RepoPath::new("hosts/host/vaultwarden").unwrap());
    let commit = CommitSha::new("abc1234").unwrap();
    DeployRequest::new(
        target.with_exposure(exposure),
        commit,
        BuiltServices::default(),
    )
}

#[cfg(test)]
fn minted() -> Enrolled {
    Enrolled::Minted(AuthKey::new(KEY))
}

#[cfg(test)]
async fn read(file: &PathBuf) -> String {
    tokio::fs::read_to_string(file).await.unwrap()
}

#[cfg(test)]
async fn read_all(files: &[PathBuf]) -> String {
    let mut text = String::new();
    for file in files {
        text.push_str(&read(file).await);
    }
    text
}

#[cfg(test)]
async fn exists(file: &PathBuf) -> bool {
    tokio::fs::try_exists(file).await.unwrap()
}

#[cfg(test)]
async fn workspace_is_gone(files: &[PathBuf]) -> bool {
    let mut found = Vec::new();
    for file in files {
        found.push(exists(file).await);
    }
    found.iter().all(|present| !present)
}

#[test]
fn a_stack_that_exposes_nothing_is_run_untouched() {
    runtime().block_on(async {
        let rig = harness("plain", Ok(StateVolume::Empty), Ok(minted()));
        rig.compose.converge(&request(None)).await.unwrap();
        let seen = rig.seen.lock().unwrap().clone();
        assert!(seen[0].files.is_empty() && seen[0].key_variable.is_none());
        assert!(rig.asked.lock().unwrap().is_empty());
    });
}

#[test]
fn a_new_node_gets_the_override_and_its_key_only_in_the_environment() {
    runtime().block_on(async {
        let rig = harness("fresh", Ok(StateVolume::Empty), Ok(minted()));
        rig.compose
            .converge(&request(Some(exposure())))
            .await
            .unwrap();
        let seen = rig.seen.lock().unwrap().clone();
        assert_eq!(seen[0].key_variable.as_deref(), Some(KEY));
        assert!(seen[0].override_text.contains("TS_HOSTNAME: vaultwarden"));
        assert!(
            seen[0]
                .override_text
                .contains("vaultwarden.taildfab0.ts.net {")
        );
        assert!(!seen[0].override_text.contains(KEY));
        let asked = rig.asked.lock().unwrap().clone();
        assert_eq!(asked[0].state(), StateVolume::Empty);
        assert_eq!(asked[0].node().as_str(), "vaultwarden");
        assert!(workspace_is_gone(&seen[0].files).await);
    });
}

#[test]
fn a_node_with_join_is_enrolled_by_its_hostname_and_joined_without_caddy() {
    runtime().block_on(async {
        let rig = harness("raw", Ok(StateVolume::Empty), Ok(minted()));
        let nodes = TailnetNodes::new(vec![raw_node("sharefile", &["nfs", "timemachine"])]);
        let raw = Exposure::new(nodes, tags());
        rig.compose.converge(&request(Some(raw))).await.unwrap();
        let seen = rig.seen.lock().unwrap().clone();
        assert_eq!(
            seen[0]
                .keys
                .get("AEGIS_TS_AUTHKEY_SHAREFILE")
                .map(String::as_str),
            Some(KEY)
        );
        assert!(!seen[0].override_text.contains(KEY));
        let document: Value = serde_norway::from_str(&seen[0].override_text).unwrap();
        let joined = Value::from("service:tailscale-sharefile");
        assert_eq!(document["services"]["nfs"]["network_mode"], joined);
        assert_eq!(document["services"]["timemachine"]["network_mode"], joined);
        assert!(document["services"]["caddy-sharefile"].is_null());
        let asked = rig.asked.lock().unwrap().clone();
        assert_eq!(asked[0].node().as_str(), "sharefile");
        assert!(workspace_is_gone(&seen[0].files).await);
    });
}

#[test]
fn every_node_of_a_stack_is_enrolled_with_its_own_key_and_override() {
    runtime().block_on(async {
        let rig = harness("several", Ok(StateVolume::Empty), Ok(minted()));
        let nodes = TailnetNodes::new(vec![web_node("alpha"), raw_node("beta", &["nfs"])]);
        let several = Exposure::new(nodes, tags());
        rig.compose.converge(&request(Some(several))).await.unwrap();
        let seen = rig.seen.lock().unwrap().clone();
        let asked = rig.asked.lock().unwrap().clone();
        let hostnames: Vec<&str> = asked.iter().map(|ask| ask.node().as_str()).collect();
        assert_eq!(hostnames, ["alpha", "beta"]);
        assert!(asked.iter().all(|ask| ask.tags() == &tags()));
        let names: Vec<&str> = seen[0].keys.keys().map(String::as_str).collect();
        assert_eq!(names, ["AEGIS_TS_AUTHKEY_ALPHA", "AEGIS_TS_AUTHKEY_BETA"]);
        assert_eq!(seen[0].files.len(), 2);
        assert!(seen[0].files[0].ends_with("sidecar-alpha.yaml"));
        assert!(seen[0].files[1].ends_with("sidecar-beta.yaml"));
        assert!(seen[0].override_text.contains("tailscale-alpha:"));
        assert!(seen[0].override_text.contains("tailscale-beta:"));
        assert!(workspace_is_gone(&seen[0].files).await);
    });
}

#[test]
fn a_node_that_has_joined_gets_no_key_while_a_new_one_of_the_same_stack_does() {
    runtime().block_on(async {
        let probe = PerVolume(vec!["tailscale-state-alpha"]);
        let store = TmpfsStore::rooted_at(
            PathBuf::from("/dev/shm").join(format!("aegis-sidecar-{}-mixed", std::process::id())),
        );
        let seen = Arc::new(Mutex::new(Vec::new()));
        let runner = Runner {
            failure: None,
            seen: seen.clone(),
        };
        let compose = SidecarCompose::new(runner, SidecarPorts::new(probe, StateAwareDesk, store));
        let nodes = TailnetNodes::new(vec![web_node("alpha"), web_node("beta")]);
        let both = Exposure::new(nodes, tags());
        compose.converge(&request(Some(both))).await.unwrap();
        let seen = seen.lock().unwrap().clone();
        assert!(
            seen[0]
                .override_text
                .contains("TS_AUTHKEY: \"${AEGIS_TS_AUTHKEY_BETA}\"")
        );
        assert!(!seen[0].override_text.contains("AEGIS_TS_AUTHKEY_ALPHA"));
        let names: Vec<&str> = seen[0].keys.keys().map(String::as_str).collect();
        assert_eq!(names, ["AEGIS_TS_AUTHKEY_BETA"]);
    });
}

#[test]
fn a_known_node_is_deployed_without_a_key() {
    runtime().block_on(async {
        let rig = harness(
            "known",
            Ok(StateVolume::Populated),
            Ok(Enrolled::AlreadyEnrolled),
        );
        rig.compose
            .converge(&request(Some(exposure())))
            .await
            .unwrap();
        let seen = rig.seen.lock().unwrap().clone();
        assert!(seen[0].key_variable.is_none());
        assert!(!seen[0].override_text.contains("TS_AUTHKEY"));
        let asked = rig.asked.lock().unwrap().clone();
        assert_eq!(asked[0].state(), StateVolume::Populated);
    });
}

#[test]
fn the_rendered_override_is_valid_yaml_with_no_tags() {
    runtime().block_on(async {
        let rig = harness("yaml", Ok(StateVolume::Empty), Ok(minted()));
        rig.compose
            .converge(&request(Some(exposure())))
            .await
            .unwrap();
        let seen = rig.seen.lock().unwrap().clone();
        let document: Value = serde_norway::from_str(&seen[0].override_text).unwrap();
        assert_eq!(allowlist::tags(&document).len(), 0);
        let caddy = &document["services"]["caddy-vaultwarden"];
        assert_eq!(
            caddy["network_mode"],
            Value::from("service:tailscale-vaultwarden")
        );
        assert!(document["configs"]["aegis-caddyfile-vaultwarden"]["content"].is_string());
    });
}

#[test]
fn an_unreachable_controller_fails_the_stack_before_compose_runs() {
    runtime().block_on(async {
        let rig = harness("down", Ok(StateVolume::Empty), Err("503"));
        let error = rig
            .compose
            .converge(&request(Some(exposure())))
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("cannot enrol the sidecar"),
            "{error}"
        );
        assert!(rig.seen.lock().unwrap().is_empty());
    });
}

#[test]
fn an_unreadable_state_volume_fails_the_stack_and_enrols_nothing() {
    runtime().block_on(async {
        let rig = harness("probe", Err("docker is down"), Ok(minted()));
        let error = rig
            .compose
            .converge(&request(Some(exposure())))
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("cannot check the sidecar state"),
            "{error}"
        );
        assert!(rig.asked.lock().unwrap().is_empty());
    });
}

#[test]
fn a_failing_compose_still_removes_the_override() {
    runtime().block_on(async {
        let mut rig = harness("boom", Ok(StateVolume::Empty), Ok(minted()));
        rig.compose = SidecarCompose::new(
            Runner {
                failure: Some("compose failed"),
                seen: rig.seen.clone(),
            },
            SidecarPorts::new(
                Probe(Ok(StateVolume::Empty)),
                Desk {
                    answer: Ok(minted()),
                    asked: rig.asked.clone(),
                },
                rig.store.clone(),
            ),
        );
        let error = rig
            .compose
            .converge(&request(Some(exposure())))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("compose failed"));
        let seen = rig.seen.lock().unwrap().clone();
        assert!(workspace_is_gone(&seen[0].files).await);
    });
}

#[cfg(test)]
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

#[cfg(test)]
struct NothingToDecrypt;

#[cfg(test)]
impl SecretDecryptor for NothingToDecrypt {
    fn decrypt(
        &self,
        _file: &HostPath,
    ) -> impl Future<Output = Result<Secret, DecryptError>> + Send {
        ready(Err(DecryptError::Missing))
    }
}

#[test]
fn extras_already_on_the_request_survive_next_to_the_override_and_the_key() {
    runtime().block_on(async {
        let rig = harness("extras", Ok(StateVolume::Empty), Ok(minted()));
        let path = TempRoot::new("kept");
        tokio::fs::write(&path, "kept: true\n").await.unwrap();
        let kept = HostPath::new(path.to_string_lossy()).unwrap();
        let variables = BTreeMap::from([("KEPT".to_owned(), "yes".to_owned())]);
        let extras = Extras::new(ExtraFiles::new(vec![kept]), Environment::new(variables))
            .with_dotenv(HostPath::new("/srv/.env").unwrap());
        let asked = request(Some(exposure())).with_extras(extras);
        rig.compose.converge(&asked).await.unwrap();
        let seen = rig.seen.lock().unwrap().clone();
        assert!(seen[0].override_text.starts_with("kept: true"));
        assert!(seen[0].override_text.contains("TS_HOSTNAME: vaultwarden"));
        assert_eq!(seen[0].other_variable.as_deref(), Some("yes"));
        assert_eq!(seen[0].key_variable.as_deref(), Some(KEY));
        assert_eq!(seen[0].dotenv.as_deref(), Some("/srv/.env"));
        assert_eq!(seen[0].files.len(), 2);
        assert!(seen[0].files[1].ends_with("sidecar-vaultwarden.yaml"));
        tokio::fs::remove_file(path).await.unwrap();
    });
}

#[test]
fn the_sidecar_runs_over_the_decrypting_runner_and_both_clean_up() {
    runtime().block_on(async {
        let rig = harness("layered", Ok(StateVolume::Empty), Ok(minted()));
        let inner = Runner {
            failure: None,
            seen: rig.seen.clone(),
        };
        let secrets = SecretPorts::new(NothingToDecrypt, rig.store.clone());
        let decrypting = DecryptingCompose::new(inner, secrets, "/srv/checkout");
        let desk = Desk {
            answer: Ok(minted()),
            asked: rig.asked.clone(),
        };
        let ports = SidecarPorts::new(Probe(Ok(StateVolume::Empty)), desk, rig.store.clone());
        let layered = SidecarCompose::new(decrypting, ports);
        layered.converge(&request(Some(exposure()))).await.unwrap();
        let seen = rig.seen.lock().unwrap().clone();
        assert_eq!(seen[0].key_variable.as_deref(), Some(KEY));
        assert!(seen[0].override_text.contains("TS_HOSTNAME: vaultwarden"));
        assert!(workspace_is_gone(&seen[0].files).await);
    });
}

#[test]
fn the_sidecar_cleanup_keeps_the_file_secrets_of_the_stack() {
    runtime().block_on(async {
        let rig = harness("keeps", Ok(StateVolume::Empty), Ok(minted()));
        let stack = request(Some(exposure())).target().project().clone();
        let name = SlotName::kept(&SecretName::new("token").unwrap());
        let slot = Slot::new(stack, name);
        let kept = rig.store.place(&slot, &Secret::new("A=1")).await.unwrap();
        rig.compose
            .converge(&request(Some(exposure())))
            .await
            .unwrap();
        let survived = tokio::fs::try_exists(kept.as_str()).await.unwrap();
        rig.store.discard(slot.project()).await.unwrap();
        assert!(survived);
    });
}

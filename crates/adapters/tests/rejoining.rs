//! The decorator that rejoins the services of a node's sidecar after a deploy, through fakes.

use std::future::{Future, ready};
use std::sync::{Arc, Mutex};

use aegis_adapters::RejoiningCompose;
use aegis_application::{
    BuiltServices, ComposeError, ComposeRunner, DeployRequest, Exposure, Reason, Rejoin, Target,
};
use aegis_domain::{
    CommitSha, NodeLabel, ProjectName, RepoPath, StackName, TailnetNode, TailnetNodes, TailnetTag,
    TailnetTags,
};

#[cfg(test)]
struct Runner(Option<&'static str>);

#[cfg(test)]
impl ComposeRunner for Runner {
    fn converge(
        &self,
        _request: &DeployRequest,
    ) -> impl Future<Output = Result<(), ComposeError>> + Send {
        let failed = |text: &&str| Err(ComposeError::new(Reason::new(text)));
        ready(self.0.as_ref().map_or(Ok(()), failed))
    }
}

#[cfg(test)]
struct Repair {
    failure: Option<&'static str>,
    seen: Arc<Mutex<Vec<String>>>,
}

#[cfg(test)]
impl Rejoin for Repair {
    fn rejoin(
        &self,
        project: &ProjectName,
        node: &TailnetNode,
    ) -> impl Future<Output = Result<(), Reason>> + Send {
        self.seen
            .lock()
            .unwrap()
            .push(format!("{project}/{}", node.hostname()));
        let failed = |text: &&str| Err(Reason::new(text));
        ready(self.failure.as_ref().map_or(Ok(()), failed))
    }
}

#[cfg(test)]
fn request(nodes: &[&str]) -> DeployRequest {
    let project = ProjectName::for_stack(&StackName::new("sharefile").unwrap()).unwrap();
    let target = Target::new(project, RepoPath::new("hosts/host/sharefile").unwrap());
    let nodes: Vec<TailnetNode> = nodes
        .iter()
        .map(|name| TailnetNode::new(NodeLabel::new(*name).unwrap()))
        .collect();
    let tags: TailnetTags = std::iter::once(TailnetTag::new("tag:app").unwrap()).collect();
    let exposure = (!nodes.is_empty()).then(|| Exposure::new(TailnetNodes::new(nodes), tags));
    let commit = CommitSha::new("abc1234").unwrap();
    DeployRequest::new(
        target.with_exposure(exposure),
        commit,
        BuiltServices::default(),
    )
}

/// A decorator over a runner and a repair that fail with the given texts, and what it rejoined.
#[cfg(test)]
fn compose(
    compose_failure: Option<&'static str>,
    repair_failure: Option<&'static str>,
) -> (RejoiningCompose<Runner, Repair>, Arc<Mutex<Vec<String>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let repair = Repair {
        failure: repair_failure,
        seen: seen.clone(),
    };
    (RejoiningCompose::new(Runner(compose_failure), repair), seen)
}

#[test]
fn every_node_of_the_stack_is_rejoined_after_a_deploy() {
    runtime().block_on(async {
        let (compose, seen) = compose(None, None);
        compose.converge(&request(&["nfs", "web"])).await.unwrap();
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen, ["aegis-sharefile/nfs", "aegis-sharefile/web"]);
    });
}

#[test]
fn a_stack_without_nodes_is_not_touched() {
    runtime().block_on(async {
        let (compose, seen) = compose(None, None);
        compose.converge(&request(&[])).await.unwrap();
        assert!(seen.lock().unwrap().is_empty());
    });
}

#[test]
fn a_failed_deploy_rejoins_nothing() {
    runtime().block_on(async {
        let (compose, seen) = compose(Some("compose broke"), None);
        let error = compose.converge(&request(&["nfs"])).await.unwrap_err();
        assert!(error.to_string().contains("compose broke"), "{error}");
        assert!(seen.lock().unwrap().is_empty());
    });
}

#[test]
fn a_failed_repair_fails_the_stack_and_names_the_node() {
    runtime().block_on(async {
        let (compose, _) = compose(None, Some("docker broke"));
        let error = compose.converge(&request(&["nfs"])).await.unwrap_err();
        let text = error.to_string();
        assert!(
            text.contains("node nfs") && text.contains("docker broke"),
            "{text}"
        );
    });
}

#[test]
fn the_first_failing_node_stops_the_repair() {
    runtime().block_on(async {
        let (compose, seen) = compose(None, Some("docker broke"));
        compose
            .converge(&request(&["nfs", "web"]))
            .await
            .unwrap_err();
        assert_eq!(seen.lock().unwrap().len(), 1);
    });
}

#[cfg(test)]
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

//! The web pages of the target's stacks: one entry for each route of each node of the active
//! stacks, at the node's declared hostname under the tailnet's name. It is made of the target
//! commit and the name alone, never of a report.

use aegis_api::version_1::{Served, ServedNode, ServedRoute};
use aegis_application::Goal;
use aegis_domain::{Host, HostName, RepoPath, Route, Stack, StackState, TailnetName, TailnetNode};

use super::{FleetPart, Shared};

/// The stack whose nodes are listed, and the tailnet they are reached in.
#[derive(Clone, Copy)]
struct Site<'goal> {
    host: &'goal HostName,
    stack: &'goal Stack,
    tailnet: &'goal TailnetName,
}

impl<'goal> Site<'goal> {
    fn served(self, node: &'goal TailnetNode) -> impl Iterator<Item = Served> + 'goal {
        node.routes()
            .iter()
            .map(move |route| self.entry(node, route))
    }

    fn entry(self, node: &TailnetNode, route: &Route) -> Served {
        let name = node.hostname().as_str();
        let root = RepoPath::hosts_root().listed(self.host.as_str());
        let directory = root.listed(self.stack.name().as_str()).to_string();
        let path = route.path().as_str();
        let url = format!("https://{name}.{}{path}", self.tailnet.as_str());
        let place = ServedNode::new(self.host.as_str(), directory, name);
        Served::new(place, ServedRoute::new(route.service().as_str(), path, url))
    }
}

impl Shared {
    /// The routes `goal` serves, once the name of the tailnet has been learned.
    pub(super) fn served(&self, goal: Option<&Goal>) -> Vec<Served> {
        let known = self.memory.observed.tailnet.cached();
        let both = goal.zip(known);
        both.map_or_else(Vec::new, |(goal, tailnet)| entries(goal, tailnet))
    }

    /// Learn the name of the tailnet while it is unknown, so the fleet can list what is served.
    pub(super) async fn learn_tailnet(&self) {
        let _name = self.tailnet_name().await;
    }

    /// The name of the tailnet, when it is known or can be learned now.
    pub(super) async fn tailnet_name(&self) -> Option<TailnetName> {
        let tailnet = &self.memory.observed.tailnet;
        let learned = tailnet.cached().is_none() && tailnet.learn().await;
        self.changes.announce(learned.then_some(FleetPart::Served));
        tailnet.cached().cloned()
    }
}

fn entries(goal: &Goal, tailnet: &TailnetName) -> Vec<Served> {
    let hosts = goal.outcome().state().hosts().iter();
    hosts.flat_map(|host| of_host(host, tailnet)).collect()
}

fn of_host<'goal>(
    host: &'goal Host,
    tailnet: &'goal TailnetName,
) -> impl Iterator<Item = Served> + 'goal {
    let stacks = host.stacks().iter();
    let active = stacks.filter(|stack| stack.policy().state() == StackState::Active);
    active.flat_map(move |stack| {
        of_stack(Site {
            host: host.name(),
            stack,
            tailnet,
        })
    })
}

fn of_stack(site: Site<'_>) -> impl Iterator<Item = Served> + '_ {
    let nodes = site.stack.policy().nodes().iter();
    nodes.flat_map(move |node| site.served(node))
}

//! What the controller knows about the repository and the fleet: the commit it wants every host
//! at, what is wrong with the newest commit, and which hosts have confirmed the wanted commit.

use aegis_domain::{CommitSha, HostName, HostNames, Violations};

use crate::outcome::Outcome;
use crate::source::Reason;

/// The commit every host should converge to, and what loading it produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Goal {
    commit: CommitSha,
    outcome: Outcome,
}

impl Goal {
    /// The `outcome` of loading `commit`.
    #[must_use]
    pub const fn new(commit: CommitSha, outcome: Outcome) -> Self {
        Self { commit, outcome }
    }

    /// The commit.
    #[must_use]
    pub const fn commit(&self) -> &CommitSha {
        &self.commit
    }

    /// The stacks of the commit per host, and the stacks that were rejected.
    #[must_use]
    pub const fn outcome(&self) -> &Outcome {
        &self.outcome
    }
}

/// A commit whose tree could not be read at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invalid {
    commit: CommitSha,
    violations: Violations,
}

impl Invalid {
    /// `commit` is unreadable for `violations`.
    #[must_use]
    pub const fn new(commit: CommitSha, violations: Violations) -> Self {
        Self { commit, violations }
    }

    /// The commit.
    #[must_use]
    pub const fn commit(&self) -> &CommitSha {
        &self.commit
    }

    /// Why its tree cannot be read.
    #[must_use]
    pub const fn violations(&self) -> &Violations {
        &self.violations
    }
}

/// What one look at the repository found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Observation {
    /// The newest commit loaded: it is the new goal.
    Loaded(Goal),
    /// The newest commit cannot be read at all.
    Unloadable(Invalid),
    /// The remote could not be fetched.
    Unreachable(Reason),
}

/// What is wrong at the moment, if anything. The goal is kept in every case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// The newest commit is the goal.
    Clear,
    /// The newest commit cannot be read, so the last good one stays the goal.
    Unloadable(Invalid),
    /// The remote could not be fetched, so nothing changed.
    Unreachable(Reason),
}

/// Why there is no commit to sync the hosts to.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Unsyncable {
    /// The remote could not be fetched.
    #[error("{0}")]
    Unreachable(Reason),
    /// The newest commit cannot be read.
    #[error("commit {0} cannot be read")]
    Unloadable(CommitSha),
    /// No commit has loaded yet.
    #[error("no commit has loaded yet")]
    Unloaded,
}

/// The hosts that still have to converge to a commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Order {
    commit: CommitSha,
    hosts: HostNames,
}

impl Order {
    /// Tell `hosts` to converge to `commit`.
    #[must_use]
    pub const fn new(commit: CommitSha, hosts: HostNames) -> Self {
        Self { commit, hosts }
    }

    /// The commit.
    #[must_use]
    pub const fn commit(&self) -> &CommitSha {
        &self.commit
    }

    /// The hosts to tell.
    #[must_use]
    pub const fn hosts(&self) -> &HostNames {
        &self.hosts
    }
}

/// The controller's view: the goal, the notice and the hosts that confirmed the goal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fleet {
    goal: Option<Goal>,
    notice: Notice,
    confirmed: HostNames,
}

impl Default for Fleet {
    fn default() -> Self {
        Self {
            goal: None,
            notice: Notice::Clear,
            confirmed: HostNames::default(),
        }
    }
}

impl Fleet {
    /// Take in what the repository looked like. An unreadable commit or a failed fetch changes
    /// the notice and nothing else.
    pub fn observe(&mut self, observation: Observation) {
        match observation {
            Observation::Loaded(goal) => self.adopt(goal),
            Observation::Unloadable(invalid) => self.notice = Notice::Unloadable(invalid),
            Observation::Unreachable(reason) => self.notice = Notice::Unreachable(reason),
        }
    }

    fn adopt(&mut self, goal: Goal) {
        self.notice = Notice::Clear;
        let known = self.goal.as_ref().map(Goal::commit);
        let same = known == Some(goal.commit());
        self.confirmed = self.confirmed.iter().filter(|_| same).cloned().collect();
        self.goal = Some(goal);
    }

    /// Record that `host` reported `commit`. Only the goal's commit counts.
    pub fn acknowledge(&mut self, host: &HostName, commit: &CommitSha) {
        let wanted = self.goal.as_ref().map(Goal::commit);
        let counts = wanted == Some(commit) && !self.is_confirmed(host);
        let added = counts.then(|| host.clone());
        self.confirmed = self.confirmed.iter().cloned().chain(added).collect();
    }

    /// Forget that `host` confirmed the goal, because its agent no longer answers.
    pub fn lapse(&mut self, host: &HostName) {
        self.confirmed = self
            .confirmed
            .iter()
            .filter(|known| *known != host)
            .cloned()
            .collect();
    }

    /// The hosts of `mapped` that confirmed the goal.
    #[must_use]
    pub fn confirmed_among(&self, mapped: &HostNames) -> HostNames {
        let confirmed = mapped.iter().filter(|host| self.is_confirmed(host));
        confirmed.cloned().collect()
    }

    /// The hosts of `mapped` that have not confirmed the goal, or `None` when there is nothing to
    /// tell anybody.
    #[must_use]
    pub fn order(&self, mapped: &HostNames) -> Option<Order> {
        let goal = self.goal.as_ref()?;
        let pending: HostNames = mapped
            .iter()
            .filter(|host| !self.is_confirmed(host))
            .cloned()
            .collect();
        (!pending.is_empty()).then(|| Order::new(goal.commit().clone(), pending))
    }

    /// Whether `host` confirmed the goal.
    #[must_use]
    pub fn is_confirmed(&self, host: &HostName) -> bool {
        self.confirmed.iter().any(|known| known == host)
    }

    /// The commit a sync should bring the hosts to: the goal, unless the remote cannot be fetched
    /// or the newest commit cannot be read.
    ///
    /// # Errors
    ///
    /// Returns [`Unsyncable`] when the notice is not clear or no commit has loaded.
    pub fn target(&self) -> Result<CommitSha, Unsyncable> {
        match &self.notice {
            Notice::Unreachable(reason) => Err(Unsyncable::Unreachable(reason.clone())),
            Notice::Unloadable(found) => Err(Unsyncable::Unloadable(found.commit().clone())),
            Notice::Clear => self
                .goal
                .as_ref()
                .map(|goal| goal.commit().clone())
                .ok_or(Unsyncable::Unloaded),
        }
    }

    /// The commit every host should be at, once one has loaded.
    #[must_use]
    pub const fn goal(&self) -> Option<&Goal> {
        self.goal.as_ref()
    }

    /// What is wrong with the newest commit or the remote.
    #[must_use]
    pub const fn notice(&self) -> &Notice {
        &self.notice
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(text: &str) -> CommitSha {
        CommitSha::new(text).unwrap()
    }

    fn host(name: &str) -> HostName {
        HostName::new(name).unwrap()
    }

    fn goal(text: &str) -> Observation {
        Observation::Loaded(Goal::new(commit(text), Outcome::default()))
    }

    fn hosts(names: &[&str]) -> HostNames {
        names.iter().map(|name| host(name)).collect()
    }

    #[test]
    fn a_fleet_without_a_goal_orders_nobody() {
        assert!(Fleet::default().order(&hosts(&["a"])).is_none());
    }

    #[test]
    fn a_loaded_commit_becomes_the_goal_for_every_mapped_host() {
        let mut fleet = Fleet::default();
        fleet.observe(goal("aaaaaaa"));
        let order = fleet.order(&hosts(&["a", "b"])).unwrap();
        assert_eq!(order.commit(), &commit("aaaaaaa"));
        assert_eq!(order.hosts().len(), 2);
    }

    #[test]
    fn a_confirmed_host_is_not_told_again_until_the_goal_moves() {
        let mut fleet = Fleet::default();
        fleet.observe(goal("aaaaaaa"));
        fleet.acknowledge(&host("a"), &commit("aaaaaaa"));
        let order = fleet.order(&hosts(&["a", "b"])).unwrap();
        assert_eq!(order.hosts(), &hosts(&["b"]));
        fleet.observe(goal("bbbbbbb"));
        assert_eq!(fleet.order(&hosts(&["a"])).unwrap().hosts(), &hosts(&["a"]));
    }

    #[test]
    fn a_report_for_an_old_commit_does_not_confirm_the_goal() {
        let mut fleet = Fleet::default();
        fleet.observe(goal("bbbbbbb"));
        fleet.acknowledge(&host("a"), &commit("aaaaaaa"));
        assert!(!fleet.is_confirmed(&host("a")));
    }

    #[test]
    fn an_unreadable_commit_keeps_the_last_good_goal() {
        let mut fleet = Fleet::default();
        fleet.observe(goal("aaaaaaa"));
        let invalid = Invalid::new(commit("bbbbbbb"), Violations::default());
        fleet.observe(Observation::Unloadable(invalid.clone()));
        assert_eq!(fleet.goal().unwrap().commit(), &commit("aaaaaaa"));
        assert_eq!(fleet.notice(), &Notice::Unloadable(invalid));
    }

    #[test]
    fn a_failed_fetch_keeps_the_goal_and_the_confirmations() {
        let mut fleet = Fleet::default();
        fleet.observe(goal("aaaaaaa"));
        fleet.acknowledge(&host("a"), &commit("aaaaaaa"));
        fleet.observe(Observation::Unreachable(Reason::new(&"offline")));
        assert!(fleet.is_confirmed(&host("a")));
        assert!(matches!(fleet.notice(), Notice::Unreachable(_)));
        fleet.observe(goal("aaaaaaa"));
        assert_eq!(fleet.notice(), &Notice::Clear);
        assert!(fleet.is_confirmed(&host("a")));
    }

    #[test]
    fn an_unreadable_first_commit_leaves_no_goal() {
        let mut fleet = Fleet::default();
        let invalid = Invalid::new(commit("bbbbbbb"), Violations::default());
        fleet.observe(Observation::Unloadable(invalid));
        assert!(fleet.goal().is_none());
        assert!(fleet.order(&hosts(&["a"])).is_none());
    }

    #[test]
    fn a_lapsed_host_is_told_again_and_the_others_stay_confirmed() {
        let mut fleet = Fleet::default();
        fleet.observe(goal("aaaaaaa"));
        fleet.acknowledge(&host("a"), &commit("aaaaaaa"));
        fleet.acknowledge(&host("b"), &commit("aaaaaaa"));
        fleet.lapse(&host("a"));
        assert_eq!(
            fleet.order(&hosts(&["a", "b"])).unwrap().hosts(),
            &hosts(&["a"])
        );
        assert_eq!(fleet.confirmed_among(&hosts(&["a", "b"])), hosts(&["b"]));
    }

    #[test]
    fn confirming_a_host_twice_counts_it_once() {
        let mut fleet = Fleet::default();
        fleet.observe(goal("aaaaaaa"));
        fleet.acknowledge(&host("a"), &commit("aaaaaaa"));
        fleet.acknowledge(&host("a"), &commit("aaaaaaa"));
        fleet.acknowledge(&host("b"), &commit("aaaaaaa"));
        assert!(fleet.order(&hosts(&["a", "b"])).is_none());
        assert_eq!(fleet.confirmed.len(), 2);
    }
}

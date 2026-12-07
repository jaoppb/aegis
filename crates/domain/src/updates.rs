//! The update policy of a stack: which tags count as newer, per stack and per service.

use regex::Regex;
use semver::{Version, VersionReq};

use crate::image::{TagName, TagNames};
use crate::value::{ServiceName, ValueError, collection};

/// How far a version may move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateLevel {
    /// Only the patch number moves: `1.2.3` to `1.2.4`.
    Patch,
    /// The minor and patch numbers move: `1.2.3` to `1.4.0`.
    Minor,
    /// Anything newer.
    Major,
}

/// A semver range such as `^1.2`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionRange(VersionReq);

impl VersionRange {
    /// The range `text` writes.
    ///
    /// # Errors
    ///
    /// Returns [`ValueError::BadRange`] when `text` is not a semver range.
    pub fn new(text: &str) -> Result<Self, ValueError> {
        let range = VersionReq::parse(text).map_err(|_| ValueError::BadRange)?;
        Ok(Self(range))
    }

    fn admits(&self, version: &Version) -> bool {
        self.0.matches(version)
    }
}

/// A regular expression a tag must match to be a candidate.
#[derive(Debug, Clone)]
pub struct TagPattern(Regex);

impl TagPattern {
    /// The pattern `text` writes.
    ///
    /// # Errors
    ///
    /// Returns [`ValueError::BadPattern`] when `text` is not a regular expression.
    pub fn new(text: &str) -> Result<Self, ValueError> {
        Regex::new(text)
            .map(Self)
            .map_err(|_| ValueError::BadPattern)
    }

    fn matches(&self, tag: &TagName) -> bool {
        self.0.is_match(tag.as_str())
    }
}

impl PartialEq for TagPattern {
    fn eq(&self, other: &Self) -> bool {
        self.0.as_str() == other.0.as_str()
    }
}

impl Eq for TagPattern {}

/// What kind of newer version is wanted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Selection {
    /// Nothing is checked.
    #[default]
    Manual,
    /// A newer version within a level.
    Level(UpdateLevel),
    /// A newer version inside a range.
    Range(VersionRange),
}

impl Selection {
    /// How the selection reads in an `aegis.toml`: `manual`, `patch`, `minor`, `major` or
    /// `range <range>`.
    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Self::Manual => "manual".to_owned(),
            Self::Level(UpdateLevel::Patch) => "patch".to_owned(),
            Self::Level(UpdateLevel::Minor) => "minor".to_owned(),
            Self::Level(UpdateLevel::Major) => "major".to_owned(),
            Self::Range(range) => format!("range {}", range.0),
        }
    }

    fn allows(&self, current: &Version, found: &Version) -> bool {
        found > current && within(self, current, found)
    }
}

/// Whether moving from `current` to `found` stays inside what `selection` wants.
fn within(selection: &Selection, current: &Version, found: &Version) -> bool {
    match selection {
        Selection::Manual => false,
        Selection::Level(UpdateLevel::Patch) => {
            found.major == current.major && found.minor == current.minor
        }
        Selection::Level(UpdateLevel::Minor) => found.major == current.major,
        Selection::Level(UpdateLevel::Major) => true,
        Selection::Range(range) => range.admits(found),
    }
}

/// How many numbers a tag writes: `16`, `16.4` or `16.4.1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Precision {
    Major,
    Minor,
    Patch,
}

/// The suffix of a tag after its numbers, such as `alpine` in `16.4-alpine`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Variant(String);

/// The way a tag is written, which a newer tag must share.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Shape {
    precision: Precision,
    variant: Variant,
}

/// A tag read as a version.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Release {
    version: Version,
    shape: Shape,
}

impl Release {
    /// The version a tag such as `v1.2`, `16` or `3.20.1-alpine` writes, or `None` for a tag
    /// that is no version.
    fn parse(tag: &TagName) -> Option<Self> {
        let text = tag.as_str();
        let text = text.strip_prefix('v').unwrap_or(text);
        let (core, variant) = text.split_once('-').unwrap_or((text, ""));
        let numbers = core
            .split('.')
            .map(str::parse::<u64>)
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        let precision = match numbers.len() {
            1 => Precision::Major,
            2 => Precision::Minor,
            3 => Precision::Patch,
            _ => return None,
        };
        let part = |position: usize| numbers.get(position).copied().unwrap_or_default();
        Some(Self {
            version: Version::new(part(0), part(1), part(2)),
            shape: Shape {
                precision,
                variant: Variant(variant.to_owned()),
            },
        })
    }
}

/// A tag of the registry and the version it writes.
struct Found<'tag> {
    tag: &'tag TagName,
    release: Release,
}

impl<'tag> Found<'tag> {
    fn read(tag: &'tag TagName) -> Option<Self> {
        let release = Release::parse(tag)?;
        Some(Self { tag, release })
    }
}

/// How a bump of an image reaches git.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CommitMode {
    /// A pull request that a person merges.
    #[default]
    PullRequest,
    /// A pull request that merges itself once the repository's rules allow it.
    Merge,
}

/// What a stack or a service wants: a selection, an optional filter on the tags and how a bump
/// reaches git.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpdateRule {
    selection: Selection,
    pattern: Option<TagPattern>,
    commit: CommitMode,
}

impl UpdateRule {
    /// A rule that applies `selection`.
    #[must_use]
    pub const fn new(selection: Selection) -> Self {
        Self {
            selection,
            pattern: None,
            commit: CommitMode::PullRequest,
        }
    }

    /// The same rule that commits its bumps the way `commit` says.
    #[must_use]
    pub fn committing(self, commit: CommitMode) -> Self {
        Self { commit, ..self }
    }

    /// How a bump under this rule reaches git.
    #[must_use]
    pub const fn commit(&self) -> CommitMode {
        self.commit
    }

    /// The same rule that only considers the tags `pattern` matches.
    #[must_use]
    pub fn matching(self, pattern: TagPattern) -> Self {
        Self {
            pattern: Some(pattern),
            ..self
        }
    }

    /// How the rule's selection reads: see [`Selection::label`].
    #[must_use]
    pub fn policy(&self) -> String {
        self.selection.label()
    }

    /// Whether the rule never checks anything.
    #[must_use]
    pub const fn is_manual(&self) -> bool {
        matches!(self.selection, Selection::Manual)
    }

    /// The newest of `tags` that is newer than `current` under the rule, or `None`.
    ///
    /// A candidate is written like `current` (the same number of parts and, without a pattern,
    /// the same suffix), so `16-alpine` moves to `17-alpine` and a release candidate is never
    /// picked unless the pattern names it.
    #[must_use]
    pub fn newest<'tag>(&self, current: &TagName, tags: &'tag TagNames) -> Option<&'tag TagName> {
        let now = Release::parse(current)?;
        let versions = tags.iter().filter_map(Found::read);
        let admitted = versions.filter(|found| self.admits(&now, found));
        let newest =
            admitted.max_by(|left, right| left.release.version.cmp(&right.release.version));
        newest.map(|found| found.tag)
    }

    fn admits(&self, now: &Release, found: &Found<'_>) -> bool {
        let same_precision = found.release.shape.precision == now.shape.precision;
        let named = self.pattern.as_ref().map_or_else(
            || found.release.shape.variant == now.shape.variant,
            |pattern| pattern.matches(found.tag),
        );
        same_precision && named && self.selection.allows(&now.version, &found.release.version)
    }
}

/// The rule of one service of a stack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceRule {
    service: ServiceName,
    rule: UpdateRule,
}

impl ServiceRule {
    /// The `rule` of `service`.
    #[must_use]
    pub const fn new(service: ServiceName, rule: UpdateRule) -> Self {
        Self { service, rule }
    }
}

collection!(
    /// The rules services set for themselves.
    ServiceRules,
    ServiceRule
);

/// How image updates of a stack are detected: the stack's rule and the services' own.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpdatePolicy {
    stack: UpdateRule,
    services: ServiceRules,
}

impl UpdatePolicy {
    /// A policy where every service follows `stack`.
    #[must_use]
    pub fn new(stack: UpdateRule) -> Self {
        Self {
            stack,
            services: ServiceRules::default(),
        }
    }

    /// The same policy with the rules `services` set for themselves.
    #[must_use]
    pub fn with_services(self, services: ServiceRules) -> Self {
        Self { services, ..self }
    }

    /// The rule of `service`: its own, else the stack's.
    #[must_use]
    pub fn rule_for(&self, service: &ServiceName) -> &UpdateRule {
        let own = self.services.iter().find(|set| set.service == *service);
        own.map_or(&self.stack, |set| &set.rule)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(names: &[&str]) -> TagNames {
        names
            .iter()
            .map(|name| TagName::new(*name).unwrap())
            .collect()
    }

    fn tag(name: &str) -> TagName {
        TagName::new(name).unwrap()
    }

    fn level(level: UpdateLevel) -> UpdateRule {
        UpdateRule::new(Selection::Level(level))
    }

    fn newest(rule: &UpdateRule, current: &str, names: &[&str]) -> Option<String> {
        let tags = tags(names);
        rule.newest(&tag(current), &tags).map(ToString::to_string)
    }

    #[test]
    fn manual_never_finds_a_newer_tag() {
        let rule = UpdateRule::default();
        assert_eq!(newest(&rule, "1.0.0", &["2.0.0"]), None);
    }

    #[test]
    fn patch_stays_within_the_minor() {
        let rule = level(UpdateLevel::Patch);
        let found = newest(&rule, "1.2.3", &["1.2.4", "1.2.9", "1.3.0", "2.0.0"]);
        assert_eq!(found.as_deref(), Some("1.2.9"));
    }

    #[test]
    fn minor_stays_within_the_major() {
        let rule = level(UpdateLevel::Minor);
        let found = newest(&rule, "1.2.3", &["1.2.4", "1.9.0", "2.0.0"]);
        assert_eq!(found.as_deref(), Some("1.9.0"));
    }

    #[test]
    fn major_takes_the_newest_version() {
        let rule = level(UpdateLevel::Major);
        let found = newest(&rule, "1.2.3", &["1.9.0", "2.0.0", "10.1.0"]);
        assert_eq!(found.as_deref(), Some("10.1.0"));
    }

    #[test]
    fn an_older_or_equal_tag_is_not_an_update() {
        let rule = level(UpdateLevel::Major);
        assert_eq!(newest(&rule, "2.0.0", &["1.0.0", "2.0.0"]), None);
    }

    #[test]
    fn a_range_bounds_the_candidates() {
        let range = VersionRange::new("^1.2").unwrap();
        let rule = UpdateRule::new(Selection::Range(range));
        let found = newest(&rule, "1.2.0", &["1.4.1", "2.0.0"]);
        assert_eq!(found.as_deref(), Some("1.4.1"));
    }

    #[test]
    fn a_floating_major_tag_moves_to_another_major_tag() {
        let rule = level(UpdateLevel::Major);
        let found = newest(&rule, "16", &["16.4", "17", "17.1.2"]);
        assert_eq!(found.as_deref(), Some("17"));
    }

    #[test]
    fn a_suffix_must_match_without_a_pattern() {
        let rule = level(UpdateLevel::Major);
        let found = newest(&rule, "3.19-alpine", &["3.20", "3.20-alpine", "3.21-slim"]);
        assert_eq!(found.as_deref(), Some("3.20-alpine"));
    }

    #[test]
    fn a_release_candidate_is_skipped_unless_the_pattern_names_it() {
        let rule = level(UpdateLevel::Major);
        assert_eq!(newest(&rule, "1.2.0", &["1.3.0-rc1"]), None);
        let pattern = TagPattern::new("rc").unwrap();
        let named = level(UpdateLevel::Major).matching(pattern);
        let found = newest(&named, "1.2.0", &["1.2.1", "1.3.0-rc1"]);
        assert_eq!(found.as_deref(), Some("1.3.0-rc1"));
    }

    #[test]
    fn a_pattern_filters_the_candidates() {
        let pattern = TagPattern::new("-alpine$").unwrap();
        let rule = level(UpdateLevel::Major).matching(pattern);
        let found = newest(&rule, "1.0-alpine", &["1.1", "1.1-alpine", "1.2-slim"]);
        assert_eq!(found.as_deref(), Some("1.1-alpine"));
    }

    #[test]
    fn a_current_tag_that_is_no_version_has_no_update() {
        let rule = level(UpdateLevel::Major);
        assert_eq!(newest(&rule, "latest", &["2.0.0"]), None);
    }

    #[test]
    fn a_service_rule_overrides_the_stack_rule() {
        let database = ServiceName::new("db").unwrap();
        let own = ServiceRule::new(database.clone(), UpdateRule::default());
        let policy = UpdatePolicy::new(level(UpdateLevel::Minor))
            .with_services(ServiceRules::new(vec![own]));
        assert!(policy.rule_for(&database).is_manual());
        let app = ServiceName::new("app").unwrap();
        assert!(!policy.rule_for(&app).is_manual());
    }

    #[test]
    fn an_invalid_range_or_pattern_is_refused() {
        assert_eq!(VersionRange::new("not a range"), Err(ValueError::BadRange));
        assert_eq!(TagPattern::new("("), Err(ValueError::BadPattern));
    }
}

//! Reads an `aegis.toml`, rejecting every key outside the schema.

use std::collections::BTreeMap;

use aegis_application::ParseError;
use aegis_domain::{
    ArgWord, Argv, BackupPolicy, CertExport, CertOwner, Cidr, Cidrs, CommitMode, Consistency,
    ExitNode, FirewallMode, HostPath, ImagePins, ImageRef, Interval, Keep, KeyPath, Line,
    NodeLabel, PathHandling, Place, Port, PreCommand, Recipient, Recipients, Route, RoutePath,
    Routes, Schedule, Selection, ServiceName, ServiceNames, ServiceRule, ServiceRules, StackPolicy,
    StackState, Stopping, TagPattern, TailnetNode, TailnetNodes, TailnetTag, TailnetTags,
    TunnelMode, UpdateLevel, UpdatePolicy, UpdateRule, ValueError, VersionRange, VolumeName,
    VolumeNames, pinned_image,
};
mod privileges;

use serde::Deserialize;
use serde_path_to_error::Segment;
use toml::Spanned;
use toml::de::{DeTable, DeValue, Deserializer, ValueDeserializer};

/// A key the format renamed or dropped, and what replaces it.
struct Legacy {
    old: &'static str,
    new: &'static str,
}

/// The format versions this build reads. A file without a `version` key is the first.
const SUPPORTED_VERSIONS: [u32; 1] = [1];

const EXPOSE_HINT: &str =
    "`[nodes.<hostname>]`, following docs/exposure.md#moving-from-expose-and-node";
const LEGACY_TOP: [Legacy; 5] = [
    Legacy {
        old: "tailnet_tags",
        new: "`tags`",
    },
    Legacy {
        old: "state",
        new: "`state` under `[lifecycle]`",
    },
    Legacy {
        old: "update",
        new: "`policy` under `[updates]`",
    },
    Legacy {
        old: "expose",
        new: EXPOSE_HINT,
    },
    Legacy {
        old: "node",
        new: EXPOSE_HINT,
    },
];
const LEGACY_NODE: [Legacy; 1] = [Legacy {
    old: "services",
    new: "`join`",
}];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPolicy {
    tags: Option<Vec<Spanned<String>>>,
    nodes: Option<BTreeMap<String, RawNode>>,
    lifecycle: Option<RawLifecycle>,
    updates: Option<RawUpdates>,
}

/// The `[images]` table: the sidecar images, each a tagged reference, and the rule that keeps
/// them current.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawImages {
    tailscale: Option<Spanned<String>>,
    caddy: Option<Spanned<String>>,
    updates: Option<RawRule>,
}

/// The fleet file `aegis/aegis.toml`, which holds only the `[images]` table.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFleet {
    images: Option<RawImages>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBackup {
    volumes: Vec<Spanned<String>>,
    archive: RawArchive,
    schedule: RawSchedule,
    consistency: Option<RawConsistency>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawArchive {
    destination: Spanned<String>,
    recipients: Vec<Spanned<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSchedule {
    every: Spanned<String>,
    keep: Spanned<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConsistency {
    stop: Option<bool>,
    pre_command: Option<RawPreCommand>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPreCommand {
    service: Spanned<String>,
    command: Vec<Spanned<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawNode {
    tags: Option<Vec<Spanned<String>>>,
    routes: Option<Vec<Spanned<RawRoute>>>,
    join: Option<Vec<Spanned<String>>>,
    via: Option<Spanned<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRoute {
    path: Option<Spanned<String>>,
    service: Spanned<String>,
    port: Spanned<u16>,
    strip_prefix: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLifecycle {
    state: Option<RawState>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawUpdates {
    policy: Option<RawUpdate>,
    range: Option<Spanned<String>>,
    tag_pattern: Option<Spanned<String>>,
    services: Option<BTreeMap<Spanned<String>, RawRule>>,
}

/// What a service says about its updates, which replaces the stack's rule for it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRule {
    policy: Option<RawUpdate>,
    range: Option<Spanned<String>>,
    tag_pattern: Option<Spanned<String>>,
    commit: Option<Spanned<String>>,
}

/// The `commit` of `[updates]`, which is taken out of the table before the strict structs read it
/// (they stop at four keys) and read like the `commit` of a service.
struct StackCommit(Option<Spanned<String>>);

/// The `commit` key of `[updates]`, removed from the table. A value that is no string is kept as
/// the empty string so that it is refused as a value.
fn take_commit(top: &mut DeTable<'_>) -> StackCommit {
    let Some(updates) = top.get_mut("updates") else {
        return StackCommit(None);
    };
    let DeValue::Table(table) = updates.get_mut() else {
        return StackCommit(None);
    };
    let taken = table.remove("commit");
    StackCommit(taken.map(|value| {
        let written = value.get_ref().as_str().unwrap_or_default().to_owned();
        Spanned::new(value.span(), written)
    }))
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum RawUpdate {
    Manual,
    Patch,
    Minor,
    Major,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum RawState {
    Active,
    Purged,
}

/// Read `text` as a policy. The text is parsed once; a renamed key gets a hint, and any other
/// key outside the schema, at the top level, under a node or in a route, is an error.
///
/// # Errors
///
/// Returns [`ParseError::Renamed`] for a key the format renamed or dropped and
/// [`ParseError::Invalid`] or [`ParseError::InvalidAt`] for malformed TOML, an unknown key or an
/// invalid value.
pub fn parse(text: &str) -> Result<StackPolicy, ParseError> {
    let mut document = DeTable::parse(text).map_err(|error| located(text, &error))?;
    if let Some(renamed) = legacy_key(text, document.get_ref()) {
        return Err(renamed);
    }
    check_version(text, document.get_mut())?;
    let commit = take_commit(document.get_mut());
    let backup = take_backup(text, document.get_mut())?;
    let images = take_images(text, document.get_mut())?;
    let declared = privileges::take(text, document.get_mut())?;
    let reader = reader_of(text, document.get_mut())?;
    let raw: RawPolicy = serde_path_to_error::deserialize(Deserializer::from(document))
        .map_err(|error| shaped(text, &error, KeyPath::root()))?;
    let policy = reader.policy(raw, commit)?.with_privileges(declared);
    let policy = match images {
        Some(declared) => policy.with_images(reader.images(declared)?),
        None => policy,
    };
    match backup {
        Some(declared) => Ok(policy.with_backup(reader.backup(declared)?)),
        None => Ok(policy),
    }
}

/// Read `text` as the fleet file `aegis/aegis.toml`: an `[images]` table and nothing else.
///
/// # Errors
///
/// Returns [`ParseError::Invalid`], [`ParseError::InvalidAt`] or [`ParseError::InvalidValue`] for
/// malformed TOML, a key outside the schema or an image that is not a tagged reference.
pub fn parse_fleet(text: &str) -> Result<ImagePins, ParseError> {
    let document = DeTable::parse(text).map_err(|error| located(text, &error))?;
    let raw: RawFleet = serde_path_to_error::deserialize(Deserializer::from(document))
        .map_err(|error| shaped(text, &error, KeyPath::root()))?;
    let reader = Reader {
        text,
        starts: BTreeMap::new(),
        advertising: BTreeMap::new(),
    };
    raw.images
        .map_or_else(|| Ok(ImagePins::none()), |images| reader.images(images))
}

/// Take the `images` table out of the document and read it on its own, so the top-level struct
/// stays small; its errors are blamed on the keys under `images`.
fn take_images(text: &str, top: &mut DeTable<'_>) -> Result<Option<RawImages>, ParseError> {
    let Some((_, value)) = top.remove_entry("images") else {
        return Ok(None);
    };
    let base = KeyPath::root().key("images");
    serde_path_to_error::deserialize(ValueDeserializer::from(value))
        .map(Some)
        .map_err(|error| shaped(text, &error, base))
}

/// Take the `backup` table out of the document and read it on its own, so the top-level struct
/// stays small; its errors are blamed on the keys under `backup`.
fn take_backup(text: &str, top: &mut DeTable<'_>) -> Result<Option<RawBackup>, ParseError> {
    let Some((_, value)) = top.remove_entry("backup") else {
        return Ok(None);
    };
    let base = KeyPath::root().key("backup");
    serde_path_to_error::deserialize(ValueDeserializer::from(value))
        .map(Some)
        .map_err(|error| shaped(text, &error, base))
}

/// Check the optional `version` key and take it out of the table, so the strict structs never
/// see it. A missing key means version 1.
fn check_version(text: &str, top: &mut DeTable<'_>) -> Result<(), ParseError> {
    let Some((key, value)) = top.remove_entry("version") else {
        return Ok(());
    };
    let number = value.get_ref().as_integer();
    let found = number.and_then(|digits| u32::from_str_radix(digits.as_str(), digits.radix()).ok());
    if found.is_some_and(|version| SUPPORTED_VERSIONS.contains(&version)) {
        return Ok(());
    }
    let written = text.get(value.span()).unwrap_or_default().trim();
    Err(ParseError::UnsupportedVersion {
        found: written.to_owned(),
        supported: SUPPORTED_VERSIONS
            .map(|version| version.to_string())
            .join(", "),
        line: line_at(text, key.span().start),
    })
}

/// A TOML error at the line of its span, when it has one.
fn located(text: &str, error: &toml::de::Error) -> ParseError {
    let reason = error.message().to_owned();
    match error.span().and_then(|span| line_at(text, span.start)) {
        Some(line) => ParseError::InvalidAt { reason, line },
        None => ParseError::Invalid(reason),
    }
}

/// A serde error with the key path where it happened, when it has one. An unknown field is
/// blamed on the table that holds it.
fn shaped(
    text: &str,
    error: &serde_path_to_error::Error<toml::de::Error>,
    base: KeyPath,
) -> ParseError {
    let inner = error.inner();
    let reason = inner.message().to_owned();
    let mut steps = key_steps(error.path(), base);
    if reason.starts_with("unknown field") {
        steps.pop();
    }
    let line = inner.span().and_then(|span| line_at(text, span.start));
    match (steps.pop(), line) {
        (Some(path), _) if path != KeyPath::root() => {
            ParseError::InvalidValue { path, reason, line }
        }
        (_, Some(line)) => ParseError::InvalidAt { reason, line },
        _ => ParseError::Invalid(reason),
    }
}

/// Every prefix of a serde path as a key path, the whole path last. The private keys `toml`
/// uses to carry a span are skipped.
fn key_steps(path: &serde_path_to_error::Path, base: KeyPath) -> Vec<KeyPath> {
    let mut steps = vec![base];
    for segment in path {
        let last = steps.last().cloned().unwrap_or_else(KeyPath::root);
        steps.push(match segment {
            Segment::Seq { index } => last.index(*index),
            Segment::Map { key } if !key.starts_with("$__serde_spanned") => last.key(key),
            Segment::Enum { variant } => last.key(variant),
            _ => last,
        });
    }
    steps
}

/// What a node writes under `certs` and `cert_owner`.
#[derive(Default, Clone)]
struct RawCerts {
    services: Vec<Spanned<String>>,
    owner: Option<Spanned<String>>,
}

/// What a node writes under `userspace` and `firewall`.
#[derive(Default, Clone, Copy)]
struct RawTunnel {
    userspace: Option<bool>,
    firewall: Option<RawFirewall>,
}

/// What a node writes under `firewall`.
#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum RawFirewall {
    Auto,
    Nftables,
    Iptables,
}

/// What a node writes under `exit_node`, `advertise_routes`, `userspace`, `firewall` and
/// `certs`.
#[derive(Default, Clone)]
struct RawAdvertising {
    exit: Option<bool>,
    networks: Vec<Spanned<String>>,
    tunnel: RawTunnel,
    certs: RawCerts,
}

/// Take `exit_node` and `advertise_routes` out of every node table, so the strict node struct
/// stays small; their errors are blamed on the keys under the node.
fn take_advertising(
    text: &str,
    top: &mut DeTable<'_>,
) -> Result<BTreeMap<String, RawAdvertising>, ParseError> {
    let Some(nodes) = top.get_mut("nodes") else {
        return Ok(BTreeMap::new());
    };
    let DeValue::Table(nodes) = nodes.get_mut() else {
        return Ok(BTreeMap::new());
    };
    nodes
        .iter_mut()
        .filter_map(|(hostname, node)| match node.get_mut() {
            DeValue::Table(table) => Some((hostname.get_ref().to_string(), table)),
            _ => None,
        })
        .map(|(hostname, table)| {
            let base = KeyPath::root().key("nodes").key(&hostname);
            Ok((hostname, take_advertised(text, table, base)?))
        })
        .collect()
}

fn take_advertised(
    text: &str,
    node: &mut DeTable<'_>,
    base: KeyPath,
) -> Result<RawAdvertising, ParseError> {
    let table = Taking { text, base };
    let exit = table.take(node, "exit_node")?;
    let networks = table.take(node, "advertise_routes")?;
    let userspace = table.take(node, "userspace")?;
    let firewall = table.take(node, "firewall")?;
    let services = table.take(node, "certs")?;
    let owner = table.take(node, "cert_owner")?;
    Ok(RawAdvertising {
        exit,
        networks: networks.unwrap_or_default(),
        tunnel: RawTunnel {
            userspace,
            firewall,
        },
        certs: RawCerts {
            services: services.unwrap_or_default(),
            owner,
        },
    })
}

/// Read `value`, whose key is at `path`, blamed on that key.
fn read_value<T: serde::de::DeserializeOwned>(
    text: &str,
    value: toml::Spanned<DeValue<'_>>,
    path: KeyPath,
) -> Result<T, ParseError> {
    serde_path_to_error::deserialize(ValueDeserializer::from(value))
        .map_err(|error| shaped(text, &error, path))
}

/// The table keys are taken out of, and where it is in the file.
struct Taking<'text> {
    text: &'text str,
    base: KeyPath,
}

impl Taking<'_> {
    /// Remove `name` from `table` and read its value, blamed on the key.
    fn take<T: serde::de::DeserializeOwned>(
        &self,
        table: &mut DeTable<'_>,
        name: &str,
    ) -> Result<Option<T>, ParseError> {
        let path = self.base.key(name);
        let taken = table.remove_entry(name);
        let read = |(_, value)| read_value(self.text, value, path);
        taken.map(read).transpose()
    }
}

/// The reader of `text`, with where each node starts and what it advertises, which it takes out
/// of the document.
fn reader_of<'text>(text: &'text str, top: &mut DeTable<'_>) -> Result<Reader<'text>, ParseError> {
    let starts = node_starts(top);
    let advertising = take_advertising(text, top)?;
    Ok(Reader {
        text,
        starts,
        advertising,
    })
}

/// Where each node's key starts, by hostname.
fn node_starts(top: &DeTable<'_>) -> BTreeMap<String, usize> {
    let nodes = top
        .get("nodes")
        .and_then(|nodes| nodes.get_ref().as_table());
    let keys = nodes.into_iter().flat_map(|table| table.keys());
    keys.map(|key| (key.get_ref().to_string(), key.span().start))
        .collect()
}

/// The 1-based line of a byte offset.
fn line_at(text: &str, offset: usize) -> Option<Line> {
    let head = text.get(..offset)?;
    Line::new(head.matches('\n').count().saturating_add(1))
}

/// The first renamed key of the top level or of a node, as a hint.
fn legacy_key(text: &str, top: &DeTable<'_>) -> Option<ParseError> {
    renamed_in(text, top, &LEGACY_TOP).or_else(|| legacy_node_key(text, top))
}

fn legacy_node_key(text: &str, top: &DeTable<'_>) -> Option<ParseError> {
    let nodes = top.get("nodes")?.get_ref().as_table()?;
    nodes.iter().find_map(|(name, node)| {
        let renamed = renamed_in(text, node.get_ref().as_table()?, &LEGACY_NODE)?;
        Some(under_node(renamed, name.get_ref()))
    })
}

fn renamed_in(text: &str, table: &DeTable<'_>, legacy: &[Legacy]) -> Option<ParseError> {
    table.keys().find_map(|key| {
        let found = legacy
            .iter()
            .find(|item| item.old == key.get_ref().as_ref())?;
        Some(ParseError::Renamed {
            old: found.old.to_owned(),
            new: found.new.to_owned(),
            line: line_at(text, key.span().start),
        })
    })
}

/// A hint for a key of node `hostname` names its path from the top.
fn under_node(error: ParseError, hostname: &str) -> ParseError {
    match error {
        ParseError::Renamed { old, new, line } => ParseError::Renamed {
            old: format!("nodes.{hostname}.{old}"),
            new,
            line,
        },
        other => other,
    }
}

/// Where a value is: its key path and the byte offset it starts at.
struct Site {
    path: KeyPath,
    start: usize,
}

impl Site {
    fn spanning<T>(path: KeyPath, value: &Spanned<T>) -> Self {
        Self {
            path,
            start: value.span().start,
        }
    }
}

/// Turns the raw structs into a policy, blaming a rejected value on its place in the text.
struct Reader<'text> {
    text: &'text str,
    starts: BTreeMap<String, usize>,
    advertising: BTreeMap<String, RawAdvertising>,
}

impl Reader<'_> {
    fn check<T>(&self, site: &Site, result: Result<T, ValueError>) -> Result<T, ParseError> {
        result.map_err(|error| ParseError::InvalidValue {
            path: site.path.clone(),
            reason: error.to_string(),
            line: line_at(self.text, site.start),
        })
    }

    fn policy(&self, raw: RawPolicy, commit: StackCommit) -> Result<StackPolicy, ParseError> {
        let root = KeyPath::root();
        let tags = self.tags(&root.key("tags"), raw.tags.unwrap_or_default())?;
        let state = raw.lifecycle.and_then(|lifecycle| lifecycle.state);
        let update = self.updates(raw.updates.unwrap_or_default(), commit)?;
        let nodes = raw.nodes.unwrap_or_default().into_iter();
        let nodes = nodes
            .map(|(hostname, node)| self.node(&hostname, node))
            .collect::<Result<TailnetNodes, _>>()?;
        let policy = StackPolicy::new(nodes, tags, state.map_or(StackState::Active, self::state));
        Ok(policy.with_update(update))
    }

    fn images(&self, raw: RawImages) -> Result<ImagePins, ParseError> {
        let path = KeyPath::root().key("images");
        let tailscale = self.pin(path.key("tailscale"), raw.tailscale.as_ref())?;
        let caddy = self.pin(path.key("caddy"), raw.caddy.as_ref())?;
        let pins = ImagePins::pinning(tailscale, caddy);
        match raw.updates {
            Some(rule) => Ok(pins.with_updates(self.rule(&path.key("updates"), rule)?)),
            None => Ok(pins),
        }
    }

    fn pin(
        &self,
        path: KeyPath,
        written: Option<&Spanned<String>>,
    ) -> Result<Option<ImageRef>, ParseError> {
        let pinned = written
            .map(|value| self.check(&Site::spanning(path, value), pinned_image(value.get_ref())));
        pinned.transpose()
    }

    fn backup(&self, raw: RawBackup) -> Result<BackupPolicy, ParseError> {
        let path = KeyPath::root().key("backup");
        let archive = path.key("archive");
        let site = Site::spanning(archive.key("destination"), &raw.archive.destination);
        let destination = HostPath::new(raw.archive.destination.get_ref().as_str());
        let destination = self.check(&site, destination)?;
        let schedule = self.schedule(&path.key("schedule"), &raw.schedule)?;
        let recipients = self.recipients(&archive.key("recipients"), raw.archive.recipients)?;
        let volumes = self.volumes(&path.key("volumes"), raw.volumes)?;
        let policy = BackupPolicy::new(destination, schedule, recipients).backing_up(volumes);
        let consistency = self.consistency(raw.consistency)?;
        Ok(policy.with_consistency(consistency))
    }

    fn schedule(&self, path: &KeyPath, raw: &RawSchedule) -> Result<Schedule, ParseError> {
        let site = Site::spanning(path.key("every"), &raw.every);
        let interval = self.check(&site, Interval::parse(raw.every.get_ref()))?;
        let site = Site::spanning(path.key("keep"), &raw.keep);
        let keep = self.check(&site, Keep::new(*raw.keep.get_ref()))?;
        Ok(Schedule::new(interval, keep))
    }

    fn recipients(
        &self,
        path: &KeyPath,
        names: Vec<Spanned<String>>,
    ) -> Result<Recipients, ParseError> {
        let listed = entries(path, names).into_iter();
        let keys = listed.map(|entry| self.check(&entry.site, Recipient::new(entry.text)));
        non_empty(path, keys.collect::<Result<Vec<_>, _>>()?).map(Recipients::new)
    }

    fn volumes(
        &self,
        path: &KeyPath,
        names: Vec<Spanned<String>>,
    ) -> Result<VolumeNames, ParseError> {
        let listed = entries(path, names).into_iter();
        let volumes = listed.map(|entry| self.check(&entry.site, VolumeName::new(entry.text)));
        non_empty(path, volumes.collect::<Result<Vec<_>, _>>()?).map(VolumeNames::new)
    }

    fn consistency(&self, raw: Option<RawConsistency>) -> Result<Consistency, ParseError> {
        raw.map_or_else(
            || Ok(Consistency::default()),
            |declared| self.declared_consistency(declared),
        )
    }

    fn declared_consistency(&self, raw: RawConsistency) -> Result<Consistency, ParseError> {
        let stopping = match raw.stop {
            Some(true) => Stopping::Briefly,
            Some(false) | None => Stopping::Never,
        };
        let consistency = Consistency::default().stopping(stopping);
        match raw.pre_command {
            Some(command) => Ok(consistency.running(self.pre_command(command)?)),
            None => Ok(consistency),
        }
    }

    fn pre_command(&self, raw: RawPreCommand) -> Result<PreCommand, ParseError> {
        let path = KeyPath::root()
            .key("backup")
            .key("consistency")
            .key("pre_command");
        let service = self.service(path.key("service"), raw.service)?;
        let words = path.key("command");
        let listed = entries(&words, raw.command).into_iter();
        let argv = listed.map(|entry| self.check(&entry.site, ArgWord::new(entry.text)));
        let argv = non_empty(&words, argv.collect::<Result<Vec<_>, _>>()?)?;
        Ok(PreCommand::new(service, Argv::new(argv)))
    }

    fn updates(&self, raw: RawUpdates, commit: StackCommit) -> Result<UpdatePolicy, ParseError> {
        let path = KeyPath::root().key("updates");
        let stack = RawRule {
            policy: raw.policy,
            range: raw.range,
            tag_pattern: raw.tag_pattern,
            commit: commit.0,
        };
        let stack = self.rule(&path, stack)?;
        let own = raw.services.unwrap_or_default().into_iter();
        let services = own
            .map(|(name, rule)| self.service_rule(name, rule))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(UpdatePolicy::new(stack).with_services(ServiceRules::new(services)))
    }

    fn service_rule(&self, name: Spanned<String>, raw: RawRule) -> Result<ServiceRule, ParseError> {
        let path = KeyPath::root().key("updates").key("services");
        let path = path.key(name.get_ref());
        let site = Site::spanning(path.clone(), &name);
        let service = self.check(&site, ServiceName::new(name.into_inner()))?;
        Ok(ServiceRule::new(service, self.rule(&path, raw)?))
    }

    /// The rule a table writes: a `range`, or else a `policy`, and an optional `tag_pattern`.
    fn rule(&self, path: &KeyPath, raw: RawRule) -> Result<UpdateRule, ParseError> {
        let commit = self.commit(path, raw.commit.as_ref())?;
        let rule = UpdateRule::new(self.selection(path, &raw)?).committing(commit);
        let pattern = raw
            .tag_pattern
            .map(|written| self.pattern(path, &written))
            .transpose()?;
        Ok(match pattern {
            Some(found) => rule.matching(found),
            None => rule,
        })
    }

    /// How the table says a bump reaches git: `"pr"` (the default) or `"merge"`.
    fn commit(
        &self,
        path: &KeyPath,
        written: Option<&Spanned<String>>,
    ) -> Result<CommitMode, ParseError> {
        let mode = written.map(|text| self.mode(path, text));
        mode.unwrap_or(Ok(CommitMode::PullRequest))
    }

    fn mode(&self, path: &KeyPath, written: &Spanned<String>) -> Result<CommitMode, ParseError> {
        match written.get_ref().as_str() {
            "pr" => Ok(CommitMode::PullRequest),
            "merge" => Ok(CommitMode::Merge),
            _ => Err(ParseError::InvalidValue {
                path: path.key("commit"),
                reason: "`commit` must be \"pr\" or \"merge\"".to_owned(),
                line: line_at(self.text, written.span().start),
            }),
        }
    }

    fn pattern(&self, path: &KeyPath, written: &Spanned<String>) -> Result<TagPattern, ParseError> {
        let site = Site::spanning(path.key("tag_pattern"), written);
        self.check(&site, TagPattern::new(written.get_ref()))
    }

    fn selection(&self, path: &KeyPath, raw: &RawRule) -> Result<Selection, ParseError> {
        self.exclusive(path, raw)?;
        raw.range.as_ref().map_or_else(
            || Ok(raw.policy.map_or(Selection::Manual, selection)),
            |written| self.range(path, written),
        )
    }

    /// A `range` cannot be combined with a `policy` other than `manual`.
    fn exclusive(&self, path: &KeyPath, raw: &RawRule) -> Result<(), ParseError> {
        let level = raw.policy.filter(|each| *each != RawUpdate::Manual);
        let clash = raw.range.as_ref().filter(|_| level.is_some());
        clash.map_or(Ok(()), |written| Err(self.clash(path, written)))
    }

    fn clash(&self, path: &KeyPath, written: &Spanned<String>) -> ParseError {
        let site = Site::spanning(path.key("range"), written);
        ParseError::InvalidValue {
            path: site.path,
            reason: "`range` cannot be combined with a `policy` other than \"manual\"".to_owned(),
            line: line_at(self.text, site.start),
        }
    }

    fn range(&self, path: &KeyPath, written: &Spanned<String>) -> Result<Selection, ParseError> {
        let site = Site::spanning(path.key("range"), written);
        let range = self.check(&site, VersionRange::new(written.get_ref()))?;
        Ok(Selection::Range(range))
    }

    fn tags(&self, path: &KeyPath, names: Vec<Spanned<String>>) -> Result<TailnetTags, ParseError> {
        let tags = names.into_iter().enumerate();
        tags.map(|(position, name)| self.tag(path.index(position), name))
            .collect()
    }

    fn tag(&self, path: KeyPath, name: Spanned<String>) -> Result<TailnetTag, ParseError> {
        let site = Site::spanning(path, &name);
        self.check(&site, TailnetTag::new(name.into_inner()))
    }

    fn services(
        &self,
        path: &KeyPath,
        names: Vec<Spanned<String>>,
    ) -> Result<ServiceNames, ParseError> {
        let services = names.into_iter().enumerate();
        services
            .map(|(position, name)| self.service(path.index(position), name))
            .collect()
    }

    fn networks(&self, path: &KeyPath, names: Vec<Spanned<String>>) -> Result<Cidrs, ParseError> {
        let networks = names.into_iter().enumerate();
        networks
            .map(|(position, name)| self.network(path.index(position), name))
            .collect()
    }

    fn network(&self, path: KeyPath, name: Spanned<String>) -> Result<Cidr, ParseError> {
        let site = Site::spanning(path, &name);
        self.check(&site, Cidr::new(name.into_inner()))
    }

    fn service(&self, path: KeyPath, name: Spanned<String>) -> Result<ServiceName, ParseError> {
        let site = Site::spanning(path, &name);
        self.check(&site, ServiceName::new(name.into_inner()))
    }

    fn node(&self, hostname: &str, raw: RawNode) -> Result<TailnetNode, ParseError> {
        let path = KeyPath::root().key("nodes").key(hostname);
        let start = self.starts.get(hostname).copied().unwrap_or_default();
        let site = Site {
            path: path.clone(),
            start,
        };
        let label = self.check(&site, NodeLabel::new(hostname))?;
        let routes = self.routes(&path.key("routes"), raw.routes.unwrap_or_default())?;
        let join = self.services(&path.key("join"), raw.join.unwrap_or_default())?;
        let place = Place::new(line_at(self.text, start));
        let node = TailnetNode::new(label)
            .with_routes(routes)
            .with_join(join)
            .in_place(place);
        let node = self.advertised(hostname, node)?;
        let node = match raw.via {
            Some(via) => node.with_via(self.service(path.key("via"), via)?),
            None => node,
        };
        match raw.tags {
            Some(names) => Ok(node.with_tags(self.tags(&path.key("tags"), names)?)),
            None => Ok(node),
        }
    }

    /// The node with what its table says under `exit_node` and `advertise_routes`.
    fn advertised(&self, hostname: &str, node: TailnetNode) -> Result<TailnetNode, ParseError> {
        let written = self.advertising.get(hostname).cloned().unwrap_or_default();
        let path = KeyPath::root().key("nodes").key(hostname);
        let networks = self.networks(&path.key("advertise_routes"), written.networks)?;
        let certs = self.certs(&path, written.certs)?;
        Ok(node
            .with_exit_node(exit_of(written.exit))
            .with_tunnel_mode(tunnel_mode_of(written.tunnel.userspace))
            .with_firewall(firewall_of(written.tunnel.firewall))
            .with_advertised_routes(networks)
            .with_certs(certs))
    }

    /// The certificate export a node's `certs` and `cert_owner` ask for.
    fn certs(&self, path: &KeyPath, written: RawCerts) -> Result<CertExport, ParseError> {
        let services = self.services(&path.key("certs"), written.services)?;
        let export = CertExport::to_services(services);
        let owner = written.owner.map(|owner| self.cert_owner(path, owner));
        match owner.transpose()? {
            Some(owner) => Ok(export.owned_by(owner)),
            None => Ok(export),
        }
    }

    fn cert_owner(&self, path: &KeyPath, owner: Spanned<String>) -> Result<CertOwner, ParseError> {
        let site = Site::spanning(path.key("cert_owner"), &owner);
        self.check(&site, CertOwner::new(owner.into_inner()))
    }

    fn routes(&self, path: &KeyPath, raw: Vec<Spanned<RawRoute>>) -> Result<Routes, ParseError> {
        let routes = raw.into_iter().enumerate();
        routes
            .map(|(position, route)| self.route(&path.index(position), route))
            .collect()
    }

    fn route(&self, path: &KeyPath, written: Spanned<RawRoute>) -> Result<Route, ParseError> {
        let place = Place::new(line_at(self.text, written.span().start));
        let raw = written.into_inner();
        let route_path = match raw.path {
            Some(written) => self.route_path(path.key("path"), written)?,
            None => self.default_path(path)?,
        };
        let service = self.service(path.key("service"), raw.service)?;
        let port = Site::spanning(path.key("port"), &raw.port);
        let port = self.check(&port, Port::new(raw.port.into_inner()))?;
        let handling = match raw.strip_prefix {
            Some(true) => PathHandling::Strip,
            Some(false) | None => PathHandling::Keep,
        };
        Ok(Route::new(route_path, service, port)
            .with_handling(handling)
            .in_place(place))
    }

    fn route_path(&self, path: KeyPath, written: Spanned<String>) -> Result<RoutePath, ParseError> {
        let site = Site::spanning(path, &written);
        self.check(&site, RoutePath::new(written.into_inner()))
    }

    fn default_path(&self, path: &KeyPath) -> Result<RoutePath, ParseError> {
        let site = Site {
            path: path.clone(),
            start: 0,
        };
        self.check(&site, RoutePath::new("/".to_owned()))
    }
}

/// How the sidecar of a node runs tailscale: userspace only when `userspace = true`.
const fn tunnel_mode_of(written: Option<bool>) -> TunnelMode {
    match written {
        Some(true) => TunnelMode::Userspace,
        Some(false) | None => TunnelMode::Kernel,
    }
}

/// Whether the `exit_node` key of a node, when it is written, offers an exit node.
const fn exit_of(written: Option<bool>) -> ExitNode {
    match written {
        Some(true) => ExitNode::Offered,
        Some(false) | None => ExitNode::Declined,
    }
}

/// A string of a list and where it is written.
struct Entry {
    site: Site,
    text: String,
}

/// The strings of the list at `path`, each with the site of its element.
fn entries(path: &KeyPath, names: Vec<Spanned<String>>) -> Vec<Entry> {
    let names = names.into_iter().enumerate();
    let sited = names.map(|(position, name)| Entry {
        site: Site::spanning(path.index(position), &name),
        text: name.into_inner(),
    });
    sited.collect()
}

/// A list that must name at least one item.
fn non_empty<Item>(path: &KeyPath, items: Vec<Item>) -> Result<Vec<Item>, ParseError> {
    let empty = || ParseError::InvalidValue {
        path: path.clone(),
        reason: ValueError::Empty.to_string(),
        line: None,
    };
    (!items.is_empty()).then_some(items).ok_or_else(empty)
}

const fn selection(raw: RawUpdate) -> Selection {
    match raw {
        RawUpdate::Manual => Selection::Manual,
        RawUpdate::Patch => Selection::Level(UpdateLevel::Patch),
        RawUpdate::Minor => Selection::Level(UpdateLevel::Minor),
        RawUpdate::Major => Selection::Level(UpdateLevel::Major),
    }
}

const fn state(raw: RawState) -> StackState {
    match raw {
        RawState::Active => StackState::Active,
        RawState::Purged => StackState::Purged,
    }
}

/// The firewall backend a node's `firewall` picks: `auto` when it writes none.
const fn firewall_of(written: Option<RawFirewall>) -> FirewallMode {
    match written {
        Some(RawFirewall::Nftables) => FirewallMode::Nftables,
        Some(RawFirewall::Iptables) => FirewallMode::Iptables,
        Some(RawFirewall::Auto) | None => FirewallMode::Auto,
    }
}

//! The command line: which command runs and the `--flag value` pairs it was given.
//!
//! The commands and their flags are declared once, as tables, and `clap` is built from them: it
//! parses the command line, writes the help and the usage errors, and is the definition the shell
//! completions and the man pages are generated from ([`command`]). Every command reads its own
//! flags from [`Flags`], so a new command adds a table, a variant to [`Invocation`] and changes
//! nothing else here.

use std::collections::BTreeMap;

use aegis_domain::ValueError;
use clap::parser::ValueSource;
use clap::{Arg, ArgAction, ArgMatches};

/// A flag: its name with the dashes, the name of its value (empty for a switch) and what it does.
struct Opt {
    name: &'static str,
    value: &'static str,
    help: &'static str,
    times: Times,
}

/// How often a flag may be given.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Times {
    Once,
    Repeated,
}

impl Opt {
    const fn switch(name: &'static str, help: &'static str) -> Self {
        Self {
            name,
            value: "",
            help,
            times: Times::Once,
        }
    }

    const fn valued(name: &'static str, value: &'static str, help: &'static str) -> Self {
        Self {
            name,
            value,
            help,
            times: Times::Once,
        }
    }

    /// A valued flag that may be given more than once.
    const fn repeatable(name: &'static str, value: &'static str, help: &'static str) -> Self {
        Self {
            name,
            value,
            help,
            times: Times::Repeated,
        }
    }

    fn identifier(&self) -> &'static str {
        self.name.trim_start_matches("--")
    }

    fn action(&self) -> ArgAction {
        match (self.value, self.times) {
            ("", _) => ArgAction::SetTrue,
            (_, Times::Repeated) => ArgAction::Append,
            (_, Times::Once) => ArgAction::Set,
        }
    }

    fn arg(&self) -> Arg {
        let base = Arg::new(self.identifier())
            .long(self.identifier())
            .help(self.help)
            .action(self.action());
        let names = Some(self.value).filter(|name| !name.is_empty());
        names.into_iter().fold(base, Arg::value_name)
    }
}

/// What a command may take as its first word.
#[derive(Clone, Copy, PartialEq, Eq)]
enum First {
    /// Only flags.
    Flag,
    /// A path, then flags.
    Path,
    /// One of the shells completions can be written for.
    Shell,
}

/// The flags one command accepts: switches take no value, valued flags take one, and a command
/// may take one word first.
struct Spec {
    about: &'static str,
    switches: &'static [Opt],
    valued: &'static [Opt],
    first: First,
}

/// The name a command's first word goes by in [`Flags`].
const PATH: &str = "<path>";

/// The shells the completions are written for.
const SHELLS: [&str; 3] = ["bash", "zsh", "fish"];

const CONTROLLER: Opt = Opt::valued(
    "--controller",
    "URL",
    "where the controller is (default: AEGIS_CONTROLLER)",
);

/// The name of the flag that sets how many events `aegis status` shows per host.
pub const EVENTS: &str = "--events";

/// The name of the flag that sets a host variable, which may be given more than once.
pub const HOST_VALUE: &str = "--host-value";

/// The flags of `aegis validate`: a path and the host values.
const VALIDATE: Spec = Spec {
    about: "Check a checkout of the repository, offline",
    switches: &[],
    valued: &[Opt::repeatable(
        HOST_VALUE,
        "NAME=VALUE",
        "the value of an AEGIS_HOST_* variable on the host (default: a stand-in)",
    )],
    first: First::Path,
};

/// The flags of `aegis status`.
const STATUS: Spec = Spec {
    about: "Show the commit, hosts, stacks, drift and recent events the controller knows",
    switches: &[],
    valued: &[
        CONTROLLER,
        Opt::valued(
            EVENTS,
            "COUNT",
            "how many recent events to show per host (default: 5)",
        ),
    ],
    first: First::Flag,
};

/// The flags of `aegis diff`: a path and the controller.
const DIFF: Spec = Spec {
    about: "Compare the checkout with what the hosts run",
    switches: &[],
    valued: &[
        CONTROLLER,
        Opt::repeatable(
            HOST_VALUE,
            "NAME=VALUE",
            "the value of an AEGIS_HOST_* variable on the host (default: a stand-in)",
        ),
    ],
    first: First::Path,
};

/// The flags of `aegis sync`.
const SYNC: Spec = Spec {
    about: "Converge now, instead of at the next poll",
    switches: &[],
    valued: &[
        CONTROLLER,
        Opt::valued("--host", "NAME", "only this host"),
        Opt::valued("--stack", "NAME", "only this stack"),
    ],
    first: First::Flag,
};

/// The flags of `aegis restore`.
const RESTORE: Spec = Spec {
    about: "Restore a volume of a stack from one of its backup archives",
    switches: &[
        Opt::switch(
            "--list",
            "list the archives of the volume instead of restoring",
        ),
        Opt::switch("--yes", "overwrite a volume that holds data without asking"),
    ],
    valued: &[
        CONTROLLER,
        Opt::valued("--host", "NAME", "the host the stack runs on"),
        Opt::valued("--stack", "NAME", "the stack"),
        Opt::valued(
            "--volume",
            "NAME",
            "the volume, by its name in compose.yaml",
        ),
        Opt::valued(
            "--archive",
            "TIME",
            "the archive to restore: its time in Unix seconds or its file name (default: newest)",
        ),
        Opt::valued(
            "--identity",
            "FILE",
            "the age identity file that decrypts the archive (default: AEGIS_AGE_IDENTITY)",
        ),
        Opt::valued(
            "--wait-timeout",
            "SECONDS",
            "how long the restored stack may take to be healthy (default: 300)",
        ),
    ],
    first: First::Flag,
};

/// The flags of `aegis markers`.
const MARKERS: Spec = Spec {
    about: "List the commits an agent rolled back, or clear one",
    switches: &[],
    valued: &[
        CONTROLLER,
        Opt::valued(
            "--host",
            "NAME",
            "ask the controller for this host's agent instead of reading this host's state",
        ),
        Opt::valued(
            "--state",
            "DIR",
            "the agent's state directory (default: /var/lib/aegis/state)",
        ),
        Opt::valued(
            "--clear",
            "STACK",
            "forget the marker of this stack, so the agent tries its commit again",
        ),
    ],
    first: First::Flag,
};

/// The flags of `aegis updates`.
const UPDATES: Spec = Spec {
    about: "Show the newer images the controller found",
    switches: &[],
    valued: &[CONTROLLER],
    first: First::Flag,
};

/// The flags of `aegis install`.
const INSTALL: Spec = Spec {
    about: "Install Aegis on this host",
    switches: &[
        Opt::switch(
            "--with-controller",
            "also install the controller on this host",
        ),
        Opt::switch(
            "--allow-image-tag-mismatch",
            "go on although --image-tag is not the version of this aegis",
        ),
        Opt::switch("--create-user", "create the aegis user when it is missing"),
        Opt::switch(
            "--chown",
            "hand the files of an earlier install to the aegis user",
        ),
    ],
    first: First::Flag,
    valued: &[
        Opt::valued("--repo", "GIT_URL", "the repository of the stacks"),
        Opt::valued("--host", "NAME", "the name of this host"),
        CONTROLLER,
        Opt::valued("--checkout", "DIR", "where the repository is checked out"),
        Opt::valued(
            "--state",
            "DIR",
            "where the agent keeps its rollback markers (default: /var/lib/aegis/state)",
        ),
        Opt::valued("--stacks", "DIR", "where the stacks are installed"),
        Opt::valued("--image-tag", "TAG", "the release of the images to install"),
        Opt::valued(
            "--enroll-tags",
            "TAG,...",
            "the tags the agents enroll with",
        ),
        Opt::valued("--agents", "HOST=URL,...", "where the other agents are"),
        Opt::valued("--ssh-key-dir", "DIR", "where the SSH keys are kept"),
        Opt::valued(
            "--operators",
            "LOGIN,...",
            "the logins accepted as operators",
        ),
    ],
};

/// The flags of `aegis render`: those of `aegis install` that shape the stack files.
const RENDER: Spec = Spec {
    about: "Render the stack files of this host again for this release",
    switches: &[
        Opt::switch(
            "--with-controller",
            "also render the controller of this host",
        ),
        Opt::switch(
            "--allow-image-tag-mismatch",
            "go on although --image-tag is not the version of this aegis",
        ),
    ],
    first: First::Flag,
    valued: &[
        Opt::valued("--repo", "GIT_URL", "the repository of the stacks"),
        Opt::valued("--host", "NAME", "the name of this host"),
        CONTROLLER,
        Opt::valued("--checkout", "DIR", "where the repository is checked out"),
        Opt::valued(
            "--state",
            "DIR",
            "where the agent keeps its rollback markers (default: /var/lib/aegis/state)",
        ),
        Opt::valued("--stacks", "DIR", "where the stacks are installed"),
        Opt::valued("--image-tag", "TAG", "the release of the images to render"),
        Opt::valued(
            "--enroll-tags",
            "TAG,...",
            "the tags the agents enroll with",
        ),
        Opt::valued("--agents", "HOST=URL,...", "where the other agents are"),
        Opt::valued("--ssh-key-dir", "DIR", "where the SSH keys are kept"),
        Opt::valued(
            "--operators",
            "LOGIN,...",
            "the logins accepted as operators",
        ),
    ],
};

/// The flags of `aegis completions`: the shell.
const COMPLETIONS: Spec = Spec {
    about: "Write the completions of a shell (bash, zsh or fish) to the standard output",
    switches: &[],
    valued: &[],
    first: First::Shell,
};

/// The flags of `aegis man`.
const MAN: Spec = Spec {
    about: "Write the man pages, one per command, into a directory",
    switches: &[],
    valued: &[Opt::valued(
        "--dir",
        "DIR",
        "the directory to write the pages into",
    )],
    first: First::Flag,
};

/// The command line is not one Aegis understands.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UsageError {
    /// A required flag is absent.
    #[error("{0} is required")]
    Required(&'static str),
    /// A tag a stack's node may carry is one of Aegis's own role tags.
    #[error("{0} is reserved for Aegis itself and cannot be a stack tag")]
    ReservedTag(String),
    /// A flag is only meaningful together with another one.
    #[error("{flag} needs {other}")]
    Needs {
        /// The flag that was given.
        flag: &'static str,
        /// The flag it depends on.
        other: &'static str,
    },
    /// The image tag is not the version of this binary, which renders the layout of its own release.
    #[error(
        "--image-tag {tag} is not this binary's version {version}: the files it renders are the \
         layout of {version}, which the {tag} images may not expect; install the matching aegis, \
         or pass --allow-image-tag-mismatch to go on anyway"
    )]
    ImageTagMismatch {
        /// The tag that was asked for.
        tag: String,
        /// The version of this binary.
        version: String,
    },
    /// The command line does not follow the command's definition; the text is the parser's own.
    #[error("{0}")]
    Refused(String),
    /// A flag holds a value that is not valid.
    #[error("{flag}: {cause}")]
    Invalid {
        /// The flag.
        flag: &'static str,
        /// Why the value was refused.
        cause: ValueError,
    },
}

/// The flags of one command, by name. A switch has an empty value.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Flags(BTreeMap<String, String>);

impl Flags {
    pub(crate) fn with(mut self, name: &str, value: &str) -> Self {
        self.0.insert(name.to_owned(), value.to_owned());
        self
    }

    /// These flags with the ones of `other` on top: a flag `other` gives replaces this one.
    #[must_use]
    pub fn overlaid(mut self, other: &Self) -> Self {
        self.0.extend(other.0.clone());
        self
    }

    /// The value of the flag `name`, if it was given.
    #[must_use]
    pub fn value(&self, name: &str) -> Option<&str> {
        self.0.get(name).map(String::as_str)
    }

    /// The value of the flag `name`.
    ///
    /// # Errors
    ///
    /// Returns [`UsageError::Required`] when the flag was not given.
    pub fn required(&self, name: &'static str) -> Result<&str, UsageError> {
        self.value(name).ok_or(UsageError::Required(name))
    }

    /// The path the command was given as its first word, if any.
    #[must_use]
    pub fn path(&self) -> Option<&str> {
        self.value(PATH)
    }

    /// The values of the repeatable flag `name`, in the order given.
    pub fn values(&self, name: &str) -> impl Iterator<Item = &str> {
        self.value(name).into_iter().flat_map(str::lines)
    }

    /// Whether the switch `name` was given.
    #[must_use]
    pub fn has(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }
}

/// What the command line asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Invocation {
    /// `aegis install`, with its flags.
    Install(Flags),
    /// `aegis install`, the deprecated name of `aegis install`, with its flags.
    Bootstrap(Flags),
    /// `aegis render`, with its flags.
    Render(Flags),
    /// `aegis validate [path]`.
    Validate(Flags),
    /// `aegis status`.
    Status(Flags),
    /// `aegis diff [path]`.
    Diff(Flags),
    /// `aegis sync`.
    Sync(Flags),
    /// `aegis updates`.
    Updates(Flags),
    /// `aegis restore`.
    Restore(Flags),
    /// `aegis markers`.
    Markers(Flags),
    /// Print the version of this binary.
    Version,
    /// Print the usage: the help of the whole command line or of one command.
    Help(String),
    /// `aegis completions <shell>`.
    Completions(Flags),
    /// `aegis man --dir <dir>`.
    Man(Flags),
}

/// Whether the help, the completions and the man pages list a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Listing {
    Shown,
    Hidden,
}

/// A command by its name: the flags it accepts and what it makes of them.
struct Command {
    name: &'static str,
    spec: Spec,
    invoke: fn(Flags) -> Invocation,
    listing: Listing,
}

const COMMANDS: [Command; 12] = [
    Command {
        name: "install",
        spec: INSTALL,
        invoke: Invocation::Install,
        listing: Listing::Shown,
    },
    Command {
        name: "bootstrap",
        spec: INSTALL,
        invoke: Invocation::Bootstrap,
        listing: Listing::Hidden,
    },
    Command {
        name: "render",
        spec: RENDER,
        invoke: Invocation::Render,
        listing: Listing::Shown,
    },
    Command {
        name: "validate",
        spec: VALIDATE,
        invoke: Invocation::Validate,
        listing: Listing::Shown,
    },
    Command {
        name: "status",
        spec: STATUS,
        invoke: Invocation::Status,
        listing: Listing::Shown,
    },
    Command {
        name: "diff",
        spec: DIFF,
        invoke: Invocation::Diff,
        listing: Listing::Shown,
    },
    Command {
        name: "sync",
        spec: SYNC,
        invoke: Invocation::Sync,
        listing: Listing::Shown,
    },
    Command {
        name: "restore",
        spec: RESTORE,
        invoke: Invocation::Restore,
        listing: Listing::Shown,
    },
    Command {
        name: "markers",
        spec: MARKERS,
        invoke: Invocation::Markers,
        listing: Listing::Shown,
    },
    Command {
        name: "updates",
        spec: UPDATES,
        invoke: Invocation::Updates,
        listing: Listing::Shown,
    },
    Command {
        name: "completions",
        spec: COMPLETIONS,
        invoke: Invocation::Completions,
        listing: Listing::Shown,
    },
    Command {
        name: "man",
        spec: MAN,
        invoke: Invocation::Man,
        listing: Listing::Shown,
    },
];

/// What the command line says after the program name, and the exit codes.
const AFTER_HELP: &str =
    "status, diff, sync and updates need the controller URL from --controller or \
AEGIS_CONTROLLER, and call it with your Tailscale identity: your login must be listed in \
AEGIS_OPERATORS on the controller.
install reads AEGIS_TS_CLIENT_ID and AEGIS_TS_CLIENT_SECRET from the environment and keeps what it was \
given in install.toml in the stacks directory; render reads that file, needs no credentials and \
rewrites only the compose files.

exit codes: 0 clean, 1 a check found something, 2 the command could not complete";

/// The word that asks for the release of this binary.
const VERSION: &str = "version";

impl Spec {
    fn first_arg(&self) -> Option<Arg> {
        match self.first {
            First::Flag => None,
            First::Path => Some(
                Arg::new(PATH)
                    .value_name("path")
                    .help("the checkout (default: .)"),
            ),
            First::Shell => Some(
                Arg::new(PATH)
                    .value_name("shell")
                    .required(true)
                    .value_parser(SHELLS)
                    .help("the shell to write the completions for"),
            ),
        }
    }

    fn options(&self) -> impl Iterator<Item = &Opt> {
        self.switches.iter().chain(self.valued)
    }
}

impl Command {
    fn definition(&self) -> clap::Command {
        let base = clap::Command::new(self.name)
            .about(self.spec.about)
            .hide(self.listing == Listing::Hidden);
        let with_first = match self.spec.first_arg() {
            Some(first) => base.arg(first),
            None => base,
        };
        self.spec
            .options()
            .fold(with_first, |each, flag| each.arg(flag.arg()))
    }
}

/// The definition of the whole command line with the commands `listing` keeps.
fn definition(keep: impl Fn(Listing) -> bool) -> clap::Command {
    let version_flag = Arg::new(VERSION)
        .short('V')
        .long(VERSION)
        .action(ArgAction::SetTrue)
        .help("Print the release of this aegis");
    let root = clap::Command::new("aegis")
        .about("GitOps for Docker Compose stacks")
        .after_help(AFTER_HELP)
        .disable_version_flag(true)
        .arg(version_flag)
        .subcommand(clap::Command::new(VERSION).about("Print the release of this aegis"));
    COMMANDS
        .iter()
        .filter(|found| keep(found.listing))
        .fold(root, |each, found| each.subcommand(found.definition()))
}

/// The definition of the whole command line: the one `clap` parses, deprecated aliases included.
#[must_use]
pub fn command() -> clap::Command {
    definition(|_| true)
}

/// The definition the shell completions and the man pages are generated from: the commands
/// `aegis` lists, without its deprecated aliases.
#[must_use]
pub fn published() -> clap::Command {
    definition(|listing| listing == Listing::Shown)
}

fn given(matches: &ArgMatches, name: &str) -> bool {
    matches.value_source(name) == Some(ValueSource::CommandLine)
}

/// The value of `name`; a repeated flag gives its values one per line.
fn word(matches: &ArgMatches, name: &str) -> Option<String> {
    let values = matches.try_get_many::<String>(name).ok().flatten()?;
    Some(values.map(String::as_str).collect::<Vec<_>>().join("\n"))
}

impl Flags {
    fn taking(self, matches: &ArgMatches, flag: &Opt) -> Self {
        self.with(
            flag.name,
            &word(matches, flag.identifier()).unwrap_or_default(),
        )
    }
}

/// The flags of a command that were given on the command line.
fn read(matches: &ArgMatches, spec: &Spec) -> Flags {
    let first = word(matches, PATH).map(|each| Flags::default().with(PATH, &each));
    spec.options()
        .filter(|flag| given(matches, flag.identifier()))
        .fold(first.unwrap_or_default(), |all, flag| {
            all.taking(matches, flag)
        })
}

/// What a command line without a command asks for: the release, or the help.
fn bare(matches: &ArgMatches) -> Invocation {
    if matches.get_flag(VERSION) {
        return Invocation::Version;
    }
    Invocation::Help(command().render_help().to_string())
}

fn invocation(matches: &ArgMatches) -> Invocation {
    let Some((name, inner)) = matches.subcommand() else {
        return bare(matches);
    };
    COMMANDS
        .iter()
        .find(|each| each.name == name)
        .map_or(Invocation::Version, |found| {
            (found.invoke)(read(inner, &found.spec))
        })
}

fn refused(failure: &clap::Error) -> Result<Invocation, UsageError> {
    use clap::error::ErrorKind;
    match failure.kind() {
        ErrorKind::DisplayHelp => Ok(Invocation::Help(failure.render().to_string())),
        ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand => {
            Ok(Invocation::Help(failure.render().to_string()))
        }
        _ => Err(UsageError::Refused(failure.render().to_string())),
    }
}

/// Read the command line, without the program name.
///
/// # Errors
///
/// Returns a [`UsageError`] for an unknown command or flag, a flag without its value, or a word
/// the command does not take.
pub fn parse(arguments: &[String]) -> Result<Invocation, UsageError> {
    let line = std::iter::once("aegis".to_owned()).chain(arguments.iter().cloned());
    match command().try_get_matches_from(line) {
        Ok(matches) => Ok(invocation(&matches)),
        Err(failure) => refused(&failure),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refusal(line: &str) -> String {
        match parse(&words(line)) {
            Err(UsageError::Refused(text)) => text,
            other => panic!("not refused: {other:?}"),
        }
    }

    fn words(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn no_command_prints_the_usage() {
        assert!(matches!(parse(&[]), Ok(Invocation::Help(_))));
    }

    #[test]
    fn bootstrap_is_the_deprecated_name_of_install_with_the_same_flags() {
        let parsed = parse(&words("bootstrap --repo r --with-controller")).unwrap();
        let flags = match parsed {
            Invocation::Bootstrap(flags) => flags,
            other => panic!("not a bootstrap: {other:?}"),
        };
        assert_eq!(flags.value("--repo"), Some("r"));
        assert!(flags.has("--with-controller"));
    }

    #[test]
    fn install_reads_valued_flags_and_switches() {
        let parsed = parse(&words("install --repo git@host:r.git --with-controller")).unwrap();
        let flags = match parsed {
            Invocation::Install(flags) => flags,
            other => panic!("not an install: {other:?}"),
        };
        assert_eq!(flags.value("--repo"), Some("git@host:r.git"));
        assert!(flags.has("--with-controller"));
        assert_eq!(flags.value("--host"), None);
    }

    #[test]
    fn an_unknown_command_is_refused() {
        assert!(refusal("frobnicate").contains("frobnicate"));
    }

    fn flags_of(line: &str) -> Flags {
        match parse(&words(line)) {
            Ok(
                Invocation::Validate(flags)
                | Invocation::Diff(flags)
                | Invocation::Sync(flags)
                | Invocation::Updates(flags)
                | Invocation::Status(flags),
            ) => flags,
            other => panic!("not an operator command: {other:?}"),
        }
    }

    #[test]
    fn validate_and_diff_take_an_optional_path() {
        assert_eq!(flags_of("validate ./repo").path(), Some("./repo"));
        let diff = flags_of("diff ./repo --controller https://c:7480");
        assert_eq!(diff.path(), Some("./repo"));
        assert_eq!(diff.value("--controller"), Some("https://c:7480"));
        assert_eq!(flags_of("validate").path(), None);
    }

    #[test]
    fn a_second_path_is_refused() {
        assert!(refusal("validate a b").contains('b'));
    }

    #[test]
    fn status_and_sync_take_no_path_and_sync_takes_a_host_and_a_stack() {
        assert!(refusal("status ./repo").contains("./repo"));
        let flags = flags_of("sync --host h --stack web");
        assert_eq!(flags.value("--host"), Some("h"));
        assert_eq!(flags.value("--stack"), Some("web"));
    }

    #[test]
    fn updates_takes_a_controller_and_no_path() {
        let flags = flags_of("updates --controller https://c:7480");
        assert_eq!(flags.value("--controller"), Some("https://c:7480"));
        assert!(refusal("updates ./repo").contains("./repo"));
    }

    #[test]
    fn a_flag_of_another_command_is_refused_by_validate() {
        assert!(refusal("validate --controller https://c").contains("--controller"));
    }

    #[test]
    fn an_unknown_flag_is_refused() {
        assert!(refusal("install --force").contains("--force"));
    }

    #[test]
    fn the_version_is_asked_by_a_command_or_a_flag() {
        let asked = ["version", "--version", "-V"].map(|line| parse(&words(line)));
        assert!(asked.iter().all(|each| *each == Ok(Invocation::Version)));
    }

    #[test]
    fn the_version_command_takes_no_argument() {
        assert!(refusal("version now").contains("now"));
    }

    #[test]
    fn an_install_flag_of_a_newer_binary_is_refused() {
        assert!(refusal("install --repo r --host-network on").contains("--host-network"));
    }

    #[test]
    fn a_valued_flag_without_a_value_is_refused() {
        assert!(refusal("install --host").contains("--host"));
    }

    #[test]
    fn completions_take_one_known_shell_and_man_takes_a_directory() {
        let shell = match parse(&words("completions zsh")) {
            Ok(Invocation::Completions(flags)) => flags,
            other => panic!("not completions: {other:?}"),
        };
        assert_eq!(shell.path(), Some("zsh"));
        assert!(refusal("completions elvish").contains("elvish"));
        assert!(refusal("completions").contains("shell"));
        let man = match parse(&words("man --dir pages")) {
            Ok(Invocation::Man(flags)) => flags,
            other => panic!("not man: {other:?}"),
        };
        assert_eq!(man.value("--dir"), Some("pages"));
    }

    #[test]
    fn the_command_help_names_the_command() {
        match parse(&words("sync --help")) {
            Ok(Invocation::Help(text)) => assert!(text.contains("aegis sync")),
            other => panic!("not help: {other:?}"),
        }
    }

    #[test]
    fn a_required_flag_that_is_absent_is_named() {
        let flags = Flags::default();
        assert_eq!(
            flags.required("--repo"),
            Err(UsageError::Required("--repo"))
        );
    }
}

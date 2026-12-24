//! `aegis install`: turn the flags and the environment into a plan and run it on the local
//! host.

use std::path::PathBuf;

use aegis_adapters::DockerStateProbe;
use aegis_adapters::install::{
    ComposeStacks, CredentialsError, DockerEnvironment, FileRecords, Layout, LineProgress,
    LocalHost, OAuthEnvironment, SopsEncrypt,
};
use aegis_adapters::logging::{Tracing, installing};
use aegis_adapters::tailscale::TailscaleApi;
use aegis_application::{
    AccountPolicy, AegisNodes, AgentEndpoints, ControllerChoice, ControllerSetup, ControllerUrl,
    Enrollment, HostSide, ImageTag, Install, InstallError, InstallPlan, InstallRecord,
    InstallRecords, InstallReport, RecordError, RepoUrl, Sources, TailnetError,
};
use aegis_domain::{AegisRole, HostName, HostPath, Logins, Secret, TailnetTags, ValueError};

use crate::VERSION;
use crate::args::{Flags, UsageError};

/// Where the agent keeps its rollback markers, unless `--state` says otherwise.
const DEFAULT_STATE: &str = "/var/lib/aegis/state";

/// Where the repository is cloned, unless `--checkout` says otherwise.
const DEFAULT_CHECKOUT: &str = "/var/lib/aegis/repo";

/// Where the stack files are rendered, unless `--stacks` says otherwise.
pub(crate) const DEFAULT_STACKS: &str = "/var/lib/aegis/stacks";

/// Something went wrong while installing.
#[derive(Debug, thiserror::Error)]
pub enum InstallFailure {
    /// A flag is missing or invalid.
    #[error("{0}")]
    Usage(#[from] UsageError),
    /// The OAuth credentials are missing or unusable.
    #[error("{0}")]
    Credentials(#[from] CredentialsError),
    /// The Tailscale client could not be built.
    #[error("{0}")]
    Tailnet(TailnetError),
    /// A step of the install failed.
    #[error("{0}")]
    Step(#[from] InstallError),
    /// The install went through but its record could not be kept.
    #[error("{0}")]
    Record(#[from] RecordError),
}

fn parsed<Value>(
    flag: &'static str,
    result: Result<Value, ValueError>,
) -> Result<Value, UsageError> {
    result.map_err(|cause| UsageError::Invalid { flag, cause })
}

pub(crate) fn path_of(
    flags: &Flags,
    flag: &'static str,
    default: &str,
) -> Result<HostPath, UsageError> {
    let text = flags.value(flag).unwrap_or(default);
    parsed(flag, HostPath::new(text))
}

fn sources(flags: &Flags) -> Result<Sources, UsageError> {
    let repo = parsed("--repo", RepoUrl::new(flags.required("--repo")?))?;
    let controller = flags.required("--controller")?;
    let controller = parsed("--controller", ControllerUrl::new(controller))?;
    let checkout = path_of(flags, "--checkout", DEFAULT_CHECKOUT)?;
    let state = path_of(flags, "--state", DEFAULT_STATE)?;
    let sources = Sources::new(repo, controller, checkout).with_state(state);
    match flags.value("--ssh-key-dir") {
        Some(directory) => {
            Ok(sources.with_ssh_key_dir(parsed("--ssh-key-dir", HostPath::new(directory))?))
        }
        None => Ok(sources),
    }
}

/// The logins of `--operators`, comma-separated, who may use `aegis status`, `diff` and `sync`.
fn operators(flags: &Flags) -> Result<Logins, UsageError> {
    let listed = flags.value("--operators").unwrap_or_default();
    parsed("--operators", Logins::parse_list(listed))
}

/// The tags of `--enroll-tags`, comma-separated: the only tags a stack's node may carry, so none
/// may be an Aegis role tag.
fn enroll_tags(flags: &Flags) -> Result<TailnetTags, UsageError> {
    let listed = flags.required("--enroll-tags")?;
    let tags = parsed("--enroll-tags", TailnetTags::parse_list(listed))?;
    let role = tags.iter().find(|tag| AegisRole::is_role_tag(tag));
    if let Some(reserved) = role {
        return Err(UsageError::ReservedTag(reserved.to_string()));
    }
    if tags.is_empty() {
        return Err(UsageError::Required("--enroll-tags"));
    }
    Ok(tags)
}

/// The agents of other hosts from `--agents`, as comma-separated `host=url` pairs.
fn agents(flags: &Flags) -> Result<AgentEndpoints, UsageError> {
    let listed = flags.value("--agents").unwrap_or_default();
    parsed("--agents", AgentEndpoints::parse_list(listed))
}

/// Without the controller, a flag that configures it has nothing to configure.
fn without_controller(flags: &Flags) -> Result<ControllerChoice, UsageError> {
    if flags.has("--operators") {
        return Err(UsageError::Needs {
            flag: "--operators",
            other: "--with-controller",
        });
    }
    Ok(ControllerChoice::Skip)
}

fn choice(flags: &Flags, credentials: &Secret) -> Result<ControllerChoice, UsageError> {
    if !flags.has("--with-controller") {
        return without_controller(flags);
    }
    let setup = ControllerSetup::new(credentials.clone(), enroll_tags(flags)?);
    let setup = setup
        .with_agents(agents(flags)?)
        .with_operators(operators(flags)?);
    Ok(ControllerChoice::Install(setup))
}

/// What to say about an `--image-tag` that is not `version`, the release of this binary: nothing
/// when the tag is the version or absent, a warning when `--allow-image-tag-mismatch` is given.
///
/// # Errors
///
/// Returns [`UsageError::ImageTagMismatch`] for another tag without the override.
/// Returns [`UsageError::Needs`] for `--allow-image-tag-mismatch` without `--image-tag`.
pub fn image_tag_notice(flags: &Flags, version: &str) -> Result<Option<String>, UsageError> {
    let given = flags.value("--image-tag");
    if flags.has("--allow-image-tag-mismatch") && given.is_none() {
        return Err(UsageError::Needs {
            flag: "--allow-image-tag-mismatch",
            other: "--image-tag",
        });
    }
    let Some(tag) = given.filter(|tag| *tag != version) else {
        return Ok(None);
    };
    if flags.has("--allow-image-tag-mismatch") {
        return Ok(Some(format!(
            "aegis: warning: --image-tag {tag} is not this binary's version {version}; the \
             files rendered are the layout of {version}\n"
        )));
    }
    Err(UsageError::ImageTagMismatch {
        tag: tag.to_owned(),
        version: version.to_owned(),
    })
}

/// The plan the flags and the credentials ask for.
///
/// # Errors
///
/// Returns a [`UsageError`] for a missing or invalid flag.
pub fn plan(flags: &Flags, oauth: &OAuthEnvironment) -> Result<InstallPlan, UsageError> {
    planned(flags, oauth.dotenv())
}

/// The plan the flags ask for, whose controller, if any, has these `credentials`.
///
/// # Errors
///
/// Returns a [`UsageError`] for a missing or invalid flag.
pub fn planned(flags: &Flags, credentials: &Secret) -> Result<InstallPlan, UsageError> {
    let host = parsed("--host", HostName::new(flags.required("--host")?))?;
    let tag = flags.value("--image-tag").unwrap_or(VERSION);
    let image = parsed("--image-tag", ImageTag::new(tag))?;
    let plan = InstallPlan::new(host, sources(flags)?, image);
    Ok(plan.with_controller(choice(flags, credentials)?))
}

/// What the flags say about the `aegis` user: whether to create it and whether to change owners.
fn policy(flags: &Flags) -> AccountPolicy {
    let policy = AccountPolicy::refusing();
    let policy = if flags.has("--create-user") {
        policy.creating()
    } else {
        policy
    };
    if flags.has("--chown") {
        policy.handing_over()
    } else {
        policy
    }
}

/// Where the files of this install live: the key of the `aegis` user, offering the key of the
/// user who ran an earlier install, and the ssh key directory when there is one.
pub(crate) fn layout(flags: &Flags, checkout: PathBuf, stacks: PathBuf) -> Layout {
    let layout = Layout::new(checkout, stacks, Layout::default_key())
        .with_docker_environment(DockerEnvironment::from_environment());
    let layout = match flags.value("--state") {
        Some(directory) => layout.with_agent_state(PathBuf::from(directory)),
        None => layout,
    };
    let layout = match Layout::invoker_key() {
        Some(key) => layout.with_legacy_key(key),
        None => layout,
    };
    match flags.value("--ssh-key-dir") {
        Some(directory) => layout.with_ssh_key_dir(PathBuf::from(directory)),
        None => layout,
    }
}

/// Run the install the flags ask for on this host.
///
/// # Errors
///
/// Returns a [`InstallFailure`] for a bad flag, missing credentials or a failed step.
pub async fn run(flags: &Flags) -> Result<InstallReport, InstallFailure> {
    let oauth = OAuthEnvironment::from_environment()?;
    let plan = plan(flags, &oauth)?;
    let stacks = PathBuf::from(path_of(flags, "--stacks", DEFAULT_STACKS)?.as_str());
    let checkout = PathBuf::from(plan.sources().checkout().as_str());
    let layout = layout(flags, checkout, stacks.clone());
    let api = TailscaleApi::new(oauth.credentials().clone()).map_err(InstallFailure::Tailnet)?;
    let host = HostSide::new(LocalHost::new(layout), SopsEncrypt::new()).with_policy(policy(flags));
    let keys = AegisNodes::new(DockerStateProbe::default(), Enrollment::new(api));
    let runner = ComposeStacks::new(stacks.clone(), Layout::default_key());
    let install = Install::new(host, keys, runner)
        .with_progress(LineProgress::stderr())
        .with_events(Tracing);
    let report = Box::pin(installing(plan.host(), install.run(&plan))).await?;
    FileRecords::in_stacks(&stacks)
        .save(&InstallRecord::from_plan(&plan))
        .await?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::args::{Invocation, parse};
    use aegis_domain::Login;

    fn flags(line: &str) -> Flags {
        let words: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
        match parse(&words) {
            Ok(Invocation::Install(flags)) => flags,
            other => panic!("not an install: {other:?}"),
        }
    }

    fn oauth() -> OAuthEnvironment {
        let client = Some("abc".to_owned());
        OAuthEnvironment::from_values(client, Some("def".to_owned())).unwrap()
    }

    fn installed(plan: &InstallPlan) -> &ControllerSetup {
        match plan.controller() {
            ControllerChoice::Install(setup) => setup,
            ControllerChoice::Skip => panic!("the controller is not installed"),
        }
    }

    const REQUIRED: &str =
        "install --repo git@host:r.git --host jao-server --controller https://c:7480";

    #[test]
    fn the_agent_state_directory_has_a_default_and_can_be_set() {
        let plain = plan(&flags(REQUIRED), &oauth()).unwrap();
        assert_eq!(plain.sources().state().as_str(), DEFAULT_STATE);
        let moved = plan(&flags(&format!("{REQUIRED} --state /srv/state")), &oauth()).unwrap();
        assert_eq!(moved.sources().state().as_str(), "/srv/state");
    }

    #[test]
    fn the_user_is_created_only_when_the_flag_says_so() {
        let plain = policy(&flags(REQUIRED));
        let asked = policy(&flags(&format!("{REQUIRED} --create-user --chown")));
        assert_eq!(plain, AccountPolicy::refusing());
        assert_eq!(asked, AccountPolicy::refusing().creating().handing_over());
    }

    #[test]
    fn the_defaults_fill_what_the_flags_leave_out() {
        let plan = plan(&flags(REQUIRED), &oauth()).unwrap();
        assert_eq!(plan.sources().checkout().as_str(), DEFAULT_CHECKOUT);
        assert_eq!(plan.image().as_str(), VERSION);
        assert_eq!(plan.controller(), &ControllerChoice::Skip);
    }

    #[test]
    fn with_controller_carries_the_credentials_to_encrypt() {
        let line = format!("{REQUIRED} --with-controller --enroll-tags tag:app,tag:db");
        let plan = plan(&flags(&line), &oauth()).unwrap();
        let setup = match plan.controller() {
            ControllerChoice::Install(setup) => setup,
            ControllerChoice::Skip => panic!("the controller is not installed"),
        };
        assert_eq!(setup.credentials(), oauth().dotenv());
        assert_eq!(setup.enroll_tags(), "tag:app,tag:db");
    }

    #[test]
    fn the_ssh_key_directory_and_the_operators_reach_the_plan() {
        let line = format!(
            "{REQUIRED} --ssh-key-dir /var/lib/aegis/ssh --with-controller --enroll-tags tag:app \
             --operators Ada@Example.com,bob@example.com"
        );
        let plan = plan(&flags(&line), &oauth()).unwrap();
        let directory = plan.sources().ssh_key_dir().unwrap();
        assert_eq!(directory.as_str(), "/var/lib/aegis/ssh");
        let setup = installed(&plan);
        let logins: Vec<&str> = setup.operators().iter().map(Login::as_str).collect();
        assert_eq!(logins, ["ada@example.com", "bob@example.com"]);
    }

    #[test]
    fn without_the_new_flags_there_are_no_keys_and_no_operators() {
        let line = format!("{REQUIRED} --with-controller --enroll-tags tag:app");
        let plan = plan(&flags(&line), &oauth()).unwrap();
        assert_eq!(plan.sources().ssh_key_dir(), None);
        let setup = installed(&plan);
        assert!(setup.operators().is_empty());
    }

    #[test]
    fn a_relative_ssh_key_directory_is_refused() {
        let line = format!("{REQUIRED} --ssh-key-dir keys");
        let error = plan(&flags(&line), &oauth()).unwrap_err();
        assert!(matches!(
            error,
            UsageError::Invalid {
                flag: "--ssh-key-dir",
                ..
            }
        ));
    }

    #[test]
    fn operators_need_the_controller() {
        let line = format!("{REQUIRED} --operators ada@example.com");
        let error = plan(&flags(&line), &oauth()).unwrap_err();
        assert_eq!(
            error,
            UsageError::Needs {
                flag: "--operators",
                other: "--with-controller"
            }
        );
    }

    #[test]
    fn an_invalid_operator_login_names_its_flag() {
        let line =
            format!("{REQUIRED} --with-controller --enroll-tags tag:app --operators a\u{e9}b");
        let error = plan(&flags(&line), &oauth()).unwrap_err();
        assert!(matches!(
            error,
            UsageError::Invalid {
                flag: "--operators",
                ..
            }
        ));
    }

    #[test]
    fn a_missing_required_flag_is_named() {
        let line = "install --host jao-server --controller https://c:7480";
        assert_eq!(
            plan(&flags(line), &oauth()).unwrap_err(),
            UsageError::Required("--repo")
        );
    }

    #[test]
    fn an_invalid_value_names_its_flag() {
        let line = "install --repo r --host bad/host --controller https://c:7480";
        let error = plan(&flags(line), &oauth()).unwrap_err();
        assert!(matches!(error, UsageError::Invalid { flag: "--host", .. }));
        let relative = format!("{REQUIRED} --checkout relative/dir");
        let error = plan(&flags(&relative), &oauth()).unwrap_err();
        assert!(matches!(
            error,
            UsageError::Invalid {
                flag: "--checkout",
                ..
            }
        ));
    }

    #[test]
    fn the_overrides_replace_the_defaults() {
        let line =
            format!("{REQUIRED} --image-tag 9.9.9 --checkout /srv/repo --stacks /srv/stacks");
        let plan = plan(&flags(&line), &oauth()).unwrap();
        assert_eq!(plan.image().as_str(), "9.9.9");
        assert_eq!(plan.sources().checkout().as_str(), "/srv/repo");
        let stacks = path_of(&flags(&line), "--stacks", DEFAULT_STACKS).unwrap();
        assert_eq!(stacks.as_str(), "/srv/stacks");
    }

    #[test]
    fn a_flag_of_another_command_is_not_accepted_by_install() {
        let words: Vec<String> = ["install", "--force"].map(str::to_owned).to_vec();
        assert!(parse(&words).is_err());
    }

    #[test]
    fn an_image_tag_of_another_release_is_refused() {
        let flags = flags(&format!("{REQUIRED} --image-tag 9.9.9"));
        let error = image_tag_notice(&flags, "0.1.0-rc.5").unwrap_err();
        assert_eq!(
            error,
            UsageError::ImageTagMismatch {
                tag: "9.9.9".to_owned(),
                version: "0.1.0-rc.5".to_owned()
            }
        );
    }

    #[test]
    fn the_refusal_names_both_versions_and_the_override() {
        let flags = flags(&format!("{REQUIRED} --image-tag 9.9.9"));
        let message = image_tag_notice(&flags, "0.1.0-rc.5")
            .unwrap_err()
            .to_string();
        assert!(message.contains("9.9.9") && message.contains("0.1.0-rc.5"));
        assert!(message.contains("--allow-image-tag-mismatch"));
    }

    #[test]
    fn the_override_turns_the_refusal_into_a_warning() {
        let line = format!("{REQUIRED} --image-tag 9.9.9 --allow-image-tag-mismatch");
        let notice = image_tag_notice(&flags(&line), "0.1.0-rc.5").unwrap();
        let text = notice.unwrap();
        assert!(text.starts_with("aegis: warning:") && text.contains("9.9.9"));
    }

    #[test]
    fn the_override_needs_an_image_tag() {
        let line = format!("{REQUIRED} --allow-image-tag-mismatch");
        let error = image_tag_notice(&flags(&line), "0.1.0-rc.5").unwrap_err();
        assert_eq!(
            error,
            UsageError::Needs {
                flag: "--allow-image-tag-mismatch",
                other: "--image-tag"
            }
        );
    }

    #[test]
    fn the_binary_own_version_and_no_tag_pass_without_a_notice() {
        let own = flags(&format!("{REQUIRED} --image-tag 0.1.0-rc.5"));
        assert_eq!(image_tag_notice(&own, "0.1.0-rc.5"), Ok(None));
        assert_eq!(image_tag_notice(&flags(REQUIRED), "0.1.0-rc.5"), Ok(None));
    }

    #[test]
    fn the_controller_needs_the_tags_its_stacks_may_carry() {
        let line = format!("{REQUIRED} --with-controller");
        let error = plan(&flags(&line), &oauth()).unwrap_err();
        assert_eq!(error, UsageError::Required("--enroll-tags"));
    }

    #[test]
    fn a_stack_tag_cannot_be_an_aegis_role_tag() {
        let line = format!("{REQUIRED} --with-controller --enroll-tags tag:app,tag:aegis-agent");
        let error = plan(&flags(&line), &oauth()).unwrap_err();
        assert_eq!(error, UsageError::ReservedTag("tag:aegis-agent".to_owned()));
    }

    #[test]
    fn enroll_tags_are_not_needed_without_the_controller() {
        assert!(plan(&flags(REQUIRED), &oauth()).is_ok());
    }

    #[test]
    fn blank_enroll_tags_count_as_none() {
        let line = format!("{REQUIRED} --with-controller --enroll-tags ,");
        let error = plan(&flags(&line), &oauth()).unwrap_err();
        assert_eq!(error, UsageError::Required("--enroll-tags"));
    }

    #[test]
    fn agents_of_other_hosts_are_listed_with_their_urls() {
        let line = format!(
            "{REQUIRED} --with-controller --enroll-tags tag:app --agents h2=https://h2-agent.tailnet.ts.net:7480"
        );
        let plan = plan(&flags(&line), &oauth()).unwrap();
        let setup = match plan.controller() {
            ControllerChoice::Install(setup) => setup,
            ControllerChoice::Skip => panic!("the controller is not installed"),
        };
        let entries: Vec<String> = setup
            .agents()
            .iter()
            .map(aegis_application::AgentEndpoint::entry)
            .collect();
        assert_eq!(entries, ["h2=https://h2-agent.tailnet.ts.net:7480"]);
    }

    #[test]
    fn an_agent_url_with_credentials_is_refused() {
        let line = format!(
            "{REQUIRED} --with-controller --enroll-tags tag:app --agents h2=https://user:pw@h2:7480"
        );
        let error = plan(&flags(&line), &oauth()).unwrap_err();
        assert!(matches!(
            error,
            UsageError::Invalid {
                flag: "--agents",
                ..
            }
        ));
    }
}

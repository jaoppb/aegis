//! The native adapter of the [`SecretDecryptor`] port, which reads SOPS files with `aegis_sops`.
//!
//! The age key comes from the host's own key file, and a failure names the file and a fixed reason,
//! never a key or a value.

use std::ffi::OsString;
use std::path::PathBuf;

use aegis_application::{DecryptError, Reason, SecretDecryptor};
use aegis_domain::{HostPath, Secret};
use serde_norway::Value;
use zeroize::Zeroizing;

use crate::operator::Identity;
use crate::sops::Layout;

/// The key groups `sops` can use besides age, which older `sops` wrote as empty `null` entries.
/// The file's author picks the groups, and `sops` would act on them (a request to a URL of the
/// author's choosing, `gpg`, cloud credentials of the host). Only these names are tolerated when
/// empty; every other name, and every non-empty group, is refused, so a group a newer `sops` adds
/// (such as `hckms`) is refused too.
const FOREIGN_KEYS: [&str; 5] = ["kms", "gcp_kms", "azure_kv", "hc_vault", "pgp"];

/// The keys of the `sops` metadata of a YAML or JSON file that are accepted. A foreign group is
/// accepted only when empty, as older `sops` wrote it. Anything else, such as a misspelt, escaped,
/// differently cased or Unicode-folded name that the parser in `sops` might read as a group, is
/// refused.
const METADATA_KEYS: [&str; 12] = [
    "age",
    "mac",
    "version",
    "lastmodified",
    "unencrypted_suffix",
    "encrypted_suffix",
    "unencrypted_regex",
    "encrypted_regex",
    "unencrypted_comment_regex",
    "encrypted_comment_regex",
    "mac_only_encrypted",
    "shamir_threshold",
];

fn is_empty_value(value: &Value) -> bool {
    value.is_null() || value.as_sequence().is_some_and(Vec::is_empty)
}

fn is_empty_foreign_key(name: &str, value: &Value) -> bool {
    FOREIGN_KEYS.contains(&name) && is_empty_value(value)
}

/// A key group with an `age` entry and nothing else but empty foreign lists, as `sops` writes
/// them in YAML and JSON.
fn group_is_age_only(group: &Value) -> bool {
    let allowed = |(key, value): (&Value, &Value)| {
        key.as_str()
            .is_some_and(|name| name == "age" || is_empty_foreign_key(name, value))
    };
    let map = group.as_mapping();
    map.is_some_and(|map| map.contains_key("age") && map.iter().all(allowed))
}

/// A `key_groups` list of which every group holds age recipients only.
fn groups_are_age_only(groups: &Value) -> bool {
    groups
        .as_sequence()
        .is_some_and(|list| list.iter().all(group_is_age_only))
}

fn metadata_entry_is_age_only(key: &Value, value: &Value) -> bool {
    match key.as_str() {
        Some("key_groups") => groups_are_age_only(value),
        Some(name) if METADATA_KEYS.contains(&name) => true,
        Some(name) => is_empty_foreign_key(name, value),
        None => false,
    }
}

/// Whether a top-level key could be read as, or merged into, the `sops` metadata by the parser in
/// `sops` without being exactly `sops`: another case, a merge key, or any non-ASCII name that
/// Unicode folding could turn into it.
fn masquerades_as_metadata(key: &str) -> bool {
    (key.eq_ignore_ascii_case("sops") && key != "sops") || key == "<<" || !key.is_ascii()
}

/// YAML tags (`!!binary sops`) and directives (`%TAG`) that change how the parser in `sops` reads
/// a key, but that this parser drops silently. `sops` writes none, and its encrypted values and
/// comments are `ENC[...]`; a plaintext part of a file, such as a key name or a value left
/// unencrypted by an `unencrypted_*` option, must avoid `!` and a leading `%` too.
fn has_tag_or_directive(text: &str) -> bool {
    text.contains('!') || text.lines().any(|line| line.starts_with('%'))
}

/// YAML and JSON: one document whose `sops` metadata holds only keys that are known and age-only.
/// A file the parser cannot read, several documents, duplicate keys, a tag or directive, and a
/// merge key in the metadata are all refused, because the parser in `sops` may read them
/// differently.
fn structured_is_age_only(text: &str) -> bool {
    let Ok(document) = serde_norway::from_str::<Value>(text) else {
        return false;
    };
    let Some(root) = document.as_mapping() else {
        return false;
    };
    if has_tag_or_directive(text)
        || root
            .keys()
            .filter_map(Value::as_str)
            .any(masquerades_as_metadata)
    {
        return false;
    }
    let metadata = root.get("sops").and_then(Value::as_mapping);
    metadata.is_some_and(|sops| {
        sops.iter()
            .all(|(key, value)| metadata_entry_is_age_only(key, value))
    })
}

/// Whether `rest`, the flattened key after `key_groups__list_`, is `<digits>__map_age` followed by
/// nothing or by `__list_...`: a key group whose only key is `age`. `sops` splits a flattened key
/// on `__map_` and `__list_` only, so a looser reading of `__` would let a group it builds from
/// `key_groups__map_hc_vault__map_age` pass.
fn key_group_is_age_only(rest: &str) -> bool {
    let Some((index, tail)) = rest.split_once("__map_age") else {
        return false;
    };
    let numbered = !index.is_empty() && index.chars().all(|digit| digit.is_ascii_digit());
    numbered && (tail.is_empty() || tail.starts_with("__list_"))
}

/// Whether the first token of the flattened key `key`, up to the first `__map_` or `__list_`, is a
/// metadata name `sops` writes for age.
fn first_token_is_metadata(key: &str) -> bool {
    let first = key.split("__map_").next().unwrap_or_default();
    let first = first.split("__list_").next().unwrap_or_default();
    METADATA_KEYS.contains(&first)
}

/// Whether the flattened metadata key `key` (without any `sops_` prefix) is one that
/// `sops` writes for age: a known metadata name as its first token, or a `key_groups` entry whose
/// group holds only `age`. `sops` writes lowercase only and matches `__map_` and `__list_` with
/// their case, so a key with an uppercase letter is refused rather than lowercased.
fn flat_key_is_age_only(key: &str) -> bool {
    if key.bytes().any(|byte| byte.is_ascii_uppercase()) {
        return false;
    }
    let group = key.strip_prefix("key_groups__list_");
    group.map_or_else(|| first_token_is_metadata(key), key_group_is_age_only)
}

/// The prefix of the flattened metadata entries of a dotenv file.
const DOTENV_PREFIX: &str = "sops_";

/// Dotenv: every entry whose key starts with `sops_` (in any case, stricter than `sops`) must be
/// age-only metadata. Other entries are the file's data.
fn dotenv_is_age_only(text: &str) -> bool {
    let entries = text.lines().filter_map(|line| line.split_once('='));
    let keys = entries.map(|(key, _)| key.trim());
    let split = keys.filter_map(|key| key.split_at_checked(DOTENV_PREFIX.len()));
    let mut metadata = split.filter(|(prefix, _)| prefix.eq_ignore_ascii_case(DOTENV_PREFIX));
    metadata.all(|(_, rest)| flat_key_is_age_only(rest))
}

/// Whether an INI line is one physical line for every reader. The INI reader in `sops` joins a line
/// that ends with `\` to the next one and reads `"""`, `'''` and backtick values over several lines,
/// so a `[section]` or a key can hide inside a value for a line-based scan. `sops` writes none of
/// these (its values are `ENC[...]`), so a file with any is refused.
fn is_plain_ini_line(line: &str) -> bool {
    !line.ends_with('\\')
        && !["\"\"\"", "'''", "`"]
            .iter()
            .any(|quote| line.contains(quote))
}

/// The name of a section header `[name]`, given the text `inner` after its `[`, which is how every
/// INI reader takes it. A header followed by anything (`[sops] ; c`, `[sops]x`) is read differently
/// by different readers, so it has no name here.
fn section_name(inner: &str) -> Option<&str> {
    let name = inner.strip_suffix(']')?;
    (!name.contains(']')).then_some(name.trim())
}

/// Which INI section a scan is in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Sops,
    Other,
}

const fn section_named(name: &str) -> Section {
    if name.eq_ignore_ascii_case("sops") {
        Section::Sops
    } else {
        Section::Other
    }
}

/// One INI line, in `section`. `None` refuses the file: a line that is not plain, a header that is
/// not exactly `[name]`, or a key of the `[sops]` section that is not age metadata.
fn ini_step(section: Section, line: &str) -> Option<Section> {
    let line = line.trim();
    if !is_plain_ini_line(line) {
        return None;
    }
    if let Some(inner) = line.strip_prefix('[') {
        return section_name(inner).map(section_named);
    }
    let key = line.split(['=', ':']).next().unwrap_or_default().trim();
    let skipped = key.is_empty() || key.starts_with([';', '#']);
    let fine = section == Section::Other || skipped || flat_key_is_age_only(key);
    fine.then_some(section)
}

/// INI: every key of a `[sops]` section (the header in any case, stricter than `sops`) must be
/// age-only metadata, and no line may
/// be one that readers could split or join differently.
fn ini_is_age_only(text: &str) -> bool {
    text.lines().try_fold(Section::Other, ini_step).is_some()
}

/// Whether the file read as `layout` uses only age recipients. Dotenv and INI files must also be
/// ASCII, because a non-ASCII key could fold into a name `sops` knows.
fn is_age_only(layout: Layout, text: &str) -> bool {
    match layout {
        Layout::Json | Layout::Yaml | Layout::Binary => structured_is_age_only(text),
        Layout::Ini => text.is_ascii() && ini_is_age_only(text),
        Layout::Dotenv => text.is_ascii() && dotenv_is_age_only(text),
    }
}

/// The key file `sops` reads: `SOPS_AGE_KEY_FILE`, else `sops/age/keys.txt` below
/// `XDG_CONFIG_HOME`, else below `HOME/.config`. `variable` reads the environment.
fn key_file(variable: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let set = |name| variable(name).filter(|value| !value.is_empty());
    let chosen = set("SOPS_AGE_KEY_FILE").map(PathBuf::from);
    let base = set("XDG_CONFIG_HOME").map(PathBuf::from);
    let base = base.or_else(|| set("HOME").map(|home| PathBuf::from(home).join(".config")));
    let default = base.map(|base| base.join("sops").join("age").join("keys.txt"));
    chosen.or(default)
}

/// Decrypts with the age key of the agent's own host.
#[derive(Debug, Clone)]
pub struct SopsDecrypt {
    key_file: Option<PathBuf>,
}

impl Default for SopsDecrypt {
    fn default() -> Self {
        Self::from_environment()
    }
}

impl SopsDecrypt {
    /// Decrypt with the key file the environment points at.
    #[must_use]
    pub fn from_environment() -> Self {
        Self {
            key_file: key_file(|name| std::env::var_os(name)),
        }
    }

    /// Decrypt with the key file at `path`.
    #[must_use]
    pub const fn with_key_file(path: PathBuf) -> Self {
        Self {
            key_file: Some(path),
        }
    }

    async fn identity(&self, file: &HostPath) -> Result<Identity, DecryptError> {
        let missing = || failed(file, &"no age key file");
        let path = self.key_file.as_ref().ok_or_else(missing)?;
        let text = tokio::fs::read_to_string(path).await;
        let text = Zeroizing::new(text.map_err(|_| missing())?);
        Identity::parse(&text).map_err(|failure| failed(file, &failure))
    }
}

fn failed(file: &HostPath, cause: &impl std::fmt::Display) -> DecryptError {
    DecryptError::Failed(Reason::new(&format!("cannot decrypt {file}: {cause}")))
}

impl SecretDecryptor for SopsDecrypt {
    async fn decrypt(&self, file: &HostPath) -> Result<Secret, DecryptError> {
        let present = tokio::fs::try_exists(file.as_str()).await;
        let present = present.map_err(|cause| failed(file, &cause.kind()))?;
        present.then_some(()).ok_or(DecryptError::Missing)?;
        let text = tokio::fs::read_to_string(file.as_str()).await;
        let text = text.map_err(|cause| failed(file, &cause.kind()))?;
        let layout = Layout::detect(file.as_str(), &text);
        is_age_only(layout, &text)
            .then_some(())
            .ok_or_else(|| failed(file, &"only age recipients are accepted"))?;
        let identity = self.identity(file).await?;
        let identities: Vec<_> = identity.references().collect();
        let plain = aegis_sops::decrypt(&text, layout, &identities);
        let plain = plain.map_err(|failure| failed(file, &failure))?;
        Ok(Secret::new(plain.into_string()))
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::PathBuf;

    use super::key_file;

    fn found(variables: &[[&str; 2]]) -> Option<PathBuf> {
        key_file(|name| value_of(variables, name))
    }

    fn value_of(variables: &[[&str; 2]], name: &str) -> Option<OsString> {
        let set = variables.iter().find(|[key, _]| *key == name);
        set.map(|[_, value]| OsString::from(value))
    }

    #[test]
    fn the_key_file_variable_wins_over_the_configuration_directories() {
        let all = [
            ["SOPS_AGE_KEY_FILE", "/k"],
            ["XDG_CONFIG_HOME", "/x"],
            ["HOME", "/h"],
        ];
        assert_eq!(found(&all), Some(PathBuf::from("/k")));
    }

    #[test]
    fn the_xdg_directory_wins_over_home() {
        let both = [["XDG_CONFIG_HOME", "/x"], ["HOME", "/h"]];
        assert_eq!(found(&both), Some(PathBuf::from("/x/sops/age/keys.txt")));
    }

    #[test]
    fn home_is_the_last_resort_and_an_empty_variable_is_unset() {
        let empty = [["SOPS_AGE_KEY_FILE", ""], ["HOME", "/h"]];
        let expected = PathBuf::from("/h/.config/sops/age/keys.txt");
        assert_eq!(found(&empty), Some(expected));
        assert_eq!(found(&[["SOPS_AGE_KEY", "secret"]]), None);
    }
}

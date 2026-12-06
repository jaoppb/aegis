//! The parts of an image reference: the registry, the repository, the tag and the digest.

use std::fmt;

use crate::value::{ImageRef, ValueError, string_newtype};

/// The registry Docker Hub answers on.
const DOCKER_HUB: &str = "registry-1.docker.io";

const fn validate_text(value: &str) -> Result<(), ValueError> {
    if value.is_empty() {
        return Err(ValueError::Empty);
    }
    Ok(())
}

fn validate_tag(value: &str) -> Result<(), ValueError> {
    if value.is_empty() {
        return Err(ValueError::Empty);
    }
    let literal = |candidate: char| candidate.is_ascii_alphanumeric() || "_-.".contains(candidate);
    value
        .chars()
        .all(literal)
        .then_some(())
        .ok_or(ValueError::BadImageTag)
}

fn validate_digest(value: &str) -> Result<(), ValueError> {
    let hex = value
        .split_once(':')
        .map(|(_, hex)| hex)
        .unwrap_or_default();
    let valid = !hex.is_empty() && hex.chars().all(|digit| digit.is_ascii_hexdigit());
    valid.then_some(()).ok_or(ValueError::BadDigest)
}

string_newtype!(
    /// The host of a registry, such as `ghcr.io`.
    RegistryHost,
    validate_text
);
string_newtype!(
    /// The repository of an image in its registry, such as `library/postgres`.
    Repository,
    validate_text
);
string_newtype!(
    /// A tag of an image, such as `16-alpine`.
    TagName,
    validate_tag
);
string_newtype!(
    /// The content digest of a manifest, such as `sha256:ab12...`.
    Digest,
    validate_digest
);

crate::value::collection!(
    /// The tags a registry lists for a repository.
    TagNames,
    TagName
);

/// Why an image is not checked for updates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Unchecked {
    /// The reference holds a `${VARIABLE}` that only Compose resolves.
    #[error("the image reference uses a variable")]
    Interpolated,
    /// The reference pins a digest and names no tag, so there is nothing to compare.
    #[error("the image reference names a digest and no tag")]
    DigestOnly,
    /// The reference is not a valid image reference.
    #[error("the image reference is not valid")]
    Malformed,
}

/// Where an image lives: its registry and its repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageAddress {
    registry: RegistryHost,
    repository: Repository,
}

impl ImageAddress {
    /// The image `repository` of `registry`.
    #[must_use]
    pub const fn new(registry: RegistryHost, repository: Repository) -> Self {
        Self {
            registry,
            repository,
        }
    }

    /// The registry.
    #[must_use]
    pub const fn registry(&self) -> &RegistryHost {
        &self.registry
    }

    /// The repository.
    #[must_use]
    pub const fn repository(&self) -> &Repository {
        &self.repository
    }

    /// The address a name such as `postgres`, `grafana/grafana` or `ghcr.io/org/app` stands for.
    /// The first part is a registry when it holds a `.` or a `:` or is `localhost`; anything else
    /// is Docker Hub, where a name without a namespace lives under `library/`.
    fn from_name(name: &str) -> Result<Self, ValueError> {
        let hosted = name.split_once('/').filter(|(first, _)| is_registry(first));
        match hosted {
            Some((host, path)) => Self::at(host, path),
            None => Self::on_hub(name),
        }
    }

    fn at(host: &str, path: &str) -> Result<Self, ValueError> {
        match hub_name(host) {
            DOCKER_HUB => Self::on_hub(path),
            other => Ok(Self::new(RegistryHost::new(other)?, Repository::new(path)?)),
        }
    }

    fn on_hub(path: &str) -> Result<Self, ValueError> {
        let repository = Repository::new(hub_repository(path))?;
        Ok(Self::new(RegistryHost::new(DOCKER_HUB)?, repository))
    }
}

/// The registry a host name stands for: `docker.io` is the host Docker Hub answers on.
fn hub_name(host: &str) -> &str {
    match host {
        "docker.io" => DOCKER_HUB,
        other => other,
    }
}

/// The repository of a Docker Hub image: a name without a namespace lives under `library/`.
fn hub_repository(path: &str) -> String {
    if path.contains('/') {
        return path.to_owned();
    }
    format!("library/{path}")
}

/// The reference `reference` becomes when it moves to `tag`, pinning `digest` when one is given.
/// The registry and the repository stay as the person wrote them.
///
/// # Errors
///
/// Returns a [`ValueError`] when the new reference is not valid.
pub fn retarget(
    reference: &ImageRef,
    tag: &TagName,
    digest: Option<&Digest>,
) -> Result<ImageRef, ValueError> {
    let text = reference.as_str();
    let named = text.split_once('@').map_or(text, |(name, _)| name);
    let untagged = named
        .rsplit_once(':')
        .filter(|(_, last)| !last.contains('/'));
    let name = untagged.map_or(named, |(name, _)| name);
    let pin = digest.map_or_else(String::new, |found| format!("@{found}"));
    ImageRef::new(format!("{name}:{tag}{pin}"))
}

/// A reference that holds a variable is only resolved by Compose.
fn literal(text: &str) -> Result<(), Unchecked> {
    if text.contains('$') {
        return Err(Unchecked::Interpolated);
    }
    Ok(())
}

fn is_registry(first: &str) -> bool {
    first.contains('.') || first.contains(':') || first == "localhost"
}

/// An image as a service names it: where it is, its tag and the digest it pins, if any.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    address: ImageAddress,
    tag: TagName,
    digest: Option<Digest>,
}

impl Image {
    /// The image `reference` names. A name without a tag is `latest`.
    ///
    /// # Errors
    ///
    /// Returns [`Unchecked`] for a reference with a variable, one that pins a digest and names no
    /// tag, or one that is not a valid image reference.
    pub fn parse(reference: &ImageRef) -> Result<Self, Unchecked> {
        let text = reference.as_str();
        literal(text)?;
        let (named, pinned) = text
            .split_once('@')
            .map_or((text, None), |(name, digest)| (name, Some(digest)));
        let digest = pinned
            .map(Digest::new)
            .transpose()
            .map_err(|_| Unchecked::Malformed)?;
        Self::assemble(named, digest)
    }

    fn assemble(named: &str, digest: Option<Digest>) -> Result<Self, Unchecked> {
        let tagged = named.rsplit_once(':').filter(|(_, tag)| !tag.contains('/'));
        let (name, tag) = match (tagged, &digest) {
            (Some((name, tag)), _) => (name, tag),
            (None, Some(_)) => return Err(Unchecked::DigestOnly),
            (None, None) => (named, "latest"),
        };
        let address = ImageAddress::from_name(name).map_err(|_| Unchecked::Malformed)?;
        let tag = TagName::new(tag).map_err(|_| Unchecked::Malformed)?;
        Ok(Self {
            address,
            tag,
            digest,
        })
    }

    /// Where the image lives.
    #[must_use]
    pub const fn address(&self) -> &ImageAddress {
        &self.address
    }

    /// The tag.
    #[must_use]
    pub const fn tag(&self) -> &TagName {
        &self.tag
    }

    /// The digest the reference pins.
    #[must_use]
    pub const fn digest(&self) -> Option<&Digest> {
        self.digest.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn moved(text: &str, tag: &str, digest: Option<&str>) -> String {
        let digest = digest.map(|found| Digest::new(found).unwrap());
        let reference = ImageRef::new(text).unwrap();
        let tag = TagName::new(tag).unwrap();
        retarget(&reference, &tag, digest.as_ref())
            .unwrap()
            .to_string()
    }

    #[test]
    fn retargeting_replaces_the_tag_and_keeps_the_name_as_written() {
        assert_eq!(moved("postgres:16", "17", None), "postgres:17");
        let got = moved("localhost:5000/app:2", "3", None);
        assert_eq!(got, "localhost:5000/app:3");
        assert_eq!(moved("ghcr.io/o/a", "1", None), "ghcr.io/o/a:1");
    }

    #[test]
    fn retargeting_replaces_or_drops_the_pinned_digest() {
        let old = "postgres:16@sha256:aa";
        assert_eq!(moved(old, "17", Some("sha256:bb")), "postgres:17@sha256:bb");
        assert_eq!(moved(old, "17", None), "postgres:17");
    }

    fn parse(text: &str) -> Result<Image, Unchecked> {
        let reference = ImageRef::new(text).map_err(|_| Unchecked::Malformed)?;
        Image::parse(&reference)
    }

    #[test]
    fn a_bare_name_is_the_latest_library_image_of_docker_hub() {
        let image = parse("postgres").unwrap();
        assert_eq!(image.address().registry().as_str(), DOCKER_HUB);
        assert_eq!(image.address().repository().as_str(), "library/postgres");
        assert_eq!(image.tag().as_str(), "latest");
    }

    #[test]
    fn a_namespaced_name_stays_on_docker_hub() {
        let image = parse("grafana/grafana:11.2").unwrap();
        assert_eq!(image.address().repository().as_str(), "grafana/grafana");
        assert_eq!(image.tag().as_str(), "11.2");
    }

    #[test]
    fn a_dotted_first_part_is_a_registry() {
        let image = parse("ghcr.io/jaoppb/aegis-agent:1.2").unwrap();
        assert_eq!(image.address().registry().as_str(), "ghcr.io");
        assert_eq!(image.address().repository().as_str(), "jaoppb/aegis-agent");
    }

    #[test]
    fn a_registry_with_a_port_keeps_its_port() {
        let image = parse("localhost:5000/app:2").unwrap();
        assert_eq!(image.address().registry().as_str(), "localhost:5000");
        assert_eq!(image.tag().as_str(), "2");
    }

    #[test]
    fn docker_io_is_docker_hub() {
        let image = parse("docker.io/redis:7").unwrap();
        assert_eq!(image.address().registry().as_str(), DOCKER_HUB);
        assert_eq!(image.address().repository().as_str(), "library/redis");
    }

    #[test]
    fn a_tag_and_a_digest_are_both_kept() {
        let image = parse("nginx:1.27@sha256:abc123").unwrap();
        assert_eq!(image.tag().as_str(), "1.27");
        assert_eq!(image.digest().unwrap().as_str(), "sha256:abc123");
    }

    #[test]
    fn a_digest_without_a_tag_is_not_checked() {
        assert_eq!(parse("nginx@sha256:abc123"), Err(Unchecked::DigestOnly));
    }

    #[test]
    fn a_variable_is_not_checked() {
        assert_eq!(parse("nginx:${TAG}"), Err(Unchecked::Interpolated));
    }

    #[test]
    fn a_broken_reference_is_malformed() {
        assert_eq!(parse("nginx:a b"), Err(Unchecked::Malformed));
        assert_eq!(parse("nginx@nothex"), Err(Unchecked::Malformed));
    }
}

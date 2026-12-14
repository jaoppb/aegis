//! The ts.net certificate files a tailnet node exports to the services of its stack.
//!
//! A `certs-<hostname>` service runs `tailscale cert` through the sidecar's socket, at start and
//! every twelve hours (`tailscaled` only issues a new certificate when the one it holds is near
//! expiry), into the named volume `tailscale-certs-<hostname>`. Each listed service mounts the
//! volume read-only at [`MOUNT_DIRECTORY`]. The rendering is plain text and holds no key
//! material: the files exist only inside the volume, and nothing here reads or logs them.

use aegis_domain::{CertExport, CertOwner, NodeLabel, ServiceName};

use crate::sidecar::{
    SidecarImages, certs_service_of, certs_volume_name, socket_volume_name, tailscale_service_of,
};

/// Where the volume is mounted, in the certs service and in every service that reads it.
pub const MOUNT_DIRECTORY: &str = "/certs";

/// The certificate chain, a file of the volume.
pub const CERTIFICATE_FILE: &str = "fullchain.pem";

/// The private key, a file of the volume that only its owner may read.
pub const KEY_FILE: &str = "privkey.pem";

/// Seconds between two renewal attempts: twelve hours.
const RENEW_SECONDS: u32 = 43_200;

/// Seconds before a failed attempt is retried, such as before `tailscaled` is up.
const RETRY_SECONDS: u32 = 60;

/// Where the sidecar's socket is mounted in the certs service.
const SOCKET_FILE: &str = "/var/run/tailscale/tailscaled.sock";

/// The renewal loop of the certs service, as the lines of a script. `address` is the node's ts.net
/// name and `owner` the optional owner of both files.
fn script(address: &str, owner: Option<&CertOwner>) -> String {
    let certificate = format!("{MOUNT_DIRECTORY}/{CERTIFICATE_FILE}");
    let key = format!("{MOUNT_DIRECTORY}/{KEY_FILE}");
    let chown = owner.map_or_else(String::new, |owner| {
        format!("    chown {} {certificate} {key}\n", owner.as_str())
    });
    format!(
        "umask 077
while true; do
  if tailscale --socket={SOCKET_FILE} cert --cert-file={certificate} --key-file={key} {address}; then
    chmod 0644 {certificate}
    chmod 0600 {key}
{chown}    sleep {RENEW_SECONDS}
  else
    sleep {RETRY_SECONDS}
  fi
done
"
    )
}

/// The certs service of one node: the image that runs `tailscale cert` and the files it exports.
#[derive(Debug, Clone, Copy)]
pub struct Renewal<'node> {
    node: &'node NodeLabel,
    images: &'node SidecarImages,
    export: &'node CertExport,
}

/// `text` indented as the body of a block scalar of a service key.
fn indented(text: &str) -> String {
    text.lines().fold(String::new(), |mut body, line| {
        body.push_str("        ");
        body.push_str(line);
        body.push('\n');
        body
    })
}

impl<'node> Renewal<'node> {
    /// The renewal of the files `export` lists for `node`, run with the tailscale image of `images`.
    #[must_use]
    pub const fn new(
        node: &'node NodeLabel,
        images: &'node SidecarImages,
        export: &'node CertExport,
    ) -> Self {
        Self {
            node,
            images,
            export,
        }
    }

    /// The compose service for `address`, the node's ts.net name. It renews the files into the
    /// volume and is healthy once the key exists, so the services that read it start after it.
    #[must_use]
    pub fn service(&self, address: &str) -> String {
        let service = certs_service_of(self.node);
        let sidecar = tailscale_service_of(self.node);
        let image = self.images.tailscale();
        let body = indented(&script(address, self.export.owner()));
        format!(
            "  {service}:
    image: {image}
    restart: unless-stopped
    entrypoint: [\"/bin/sh\", \"-c\"]
    command:
      - |
{body}    depends_on:
      {sidecar}:
        condition: service_started
{}",
            self.mounts()
        )
    }

    fn mounts(&self) -> String {
        let socket = socket_volume_name(self.node);
        let volume = certs_volume_name(self.node);
        format!(
            "    healthcheck:
      test: [\"CMD\", \"test\", \"-s\", \"{MOUNT_DIRECTORY}/{KEY_FILE}\"]
      interval: 2s
      retries: 90
    volumes:
      - {socket}:/var/run/tailscale:ro
      - {volume}:{MOUNT_DIRECTORY}
"
        )
    }
}

/// The `volumes` lines that mount the certificate volume of `node` read-only in a service.
#[must_use]
pub fn mount(node: &NodeLabel) -> String {
    format!(
        "    volumes:\n      - {}:{MOUNT_DIRECTORY}:ro\n",
        certs_volume_name(node)
    )
}

/// The `depends_on` entry that holds a service back until the certificate files exist.
#[must_use]
pub fn dependency(node: &NodeLabel) -> String {
    format!(
        "      {}:\n        condition: service_healthy\n",
        certs_service_of(node)
    )
}

/// A service of the stack that reads the certificate files but is not in the node's `join`, so
/// the override only adds the mount and the dependency to it.
#[must_use]
pub fn reader(node: &NodeLabel, service: &ServiceName) -> String {
    format!(
        "  {service}:\n{}    depends_on:\n{}",
        mount(node),
        dependency(node)
    )
}

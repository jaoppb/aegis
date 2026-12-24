# Secrets with SOPS

Secrets live in the repository as [SOPS](https://github.com/getsops/sops) files encrypted with [age](https://age-encryption.org). Every agent holds its own age key and decrypts only what is encrypted to it, so the controller never sees plaintext and a host cannot read another host's secrets.

## What the agent decrypts

For each stack it deploys, the agent decrypts:

- every `env_file` entry of every service,
- every top-level `secrets` entry that reads a `file:` (an `environment:` one takes its value from the decrypted `.env`),
- the `.env` next to `compose.yaml`, which Compose itself reads for interpolation.

Validation already rejects a stack when any of these files is not SOPS-encrypted (a format check, no decryption). The check requires the `sops` metadata and an `ENC[...]` value for every entry: each dotenv line that is not a comment or `sops_*` metadata, each YAML or JSON scalar outside `sops` (numbers and booleans included), and each INI value outside `[sops]`. A plaintext value fails the stack, since it would otherwise reach git before the MAC check at decrypt time. The file's own metadata frees keys: `unencrypted_suffix` and `unencrypted_regex` leave a key (and its subtree) plaintext, and `encrypted_suffix` and `encrypted_regex` restrict the check to the keys they match (`sops_unencrypted_suffix=` and the like in dotenv, keys of `[sops]` in INI). An invalid regex there refuses the file. Empty values and comments stay allowed. At deploy time the agent decrypts each file, writes the plaintext to a private directory on **tmpfs**, and runs Compose with a generated override file that points `env_file` and `secrets` at those copies (the decrypted `.env` is passed with `--env-file`). Compose and Docker never see the encrypted files, and nothing is written to the repository or to persistent disk.

The plaintext of an `env_file` and of the `.env` is removed as soon as `docker compose up` returns, whether it succeeded or failed. A `file:` secret stays on tmpfs while its stack exists, because Docker bind-mounts it and needs it again to restart the container (see [File secrets](#file-secrets)). The agent also removes anything else a crashed run left behind when it starts. A stack without any such file creates no directory and decrypts nothing.

### File formats

`.json`, `.yaml`/`.yml` and `.ini` files are read in that format. Every other name, with or without an extension, is read by its
content: a file that is a JSON object of exactly `data` and `sops` is `binary`, `sops`' format for a whole file sealed as one
value (its default for an unknown name, such as `cert.pem`), and anything else, such as `.env` or `db.env`, is a dotenv file.

A `binary` secret is delivered byte for byte, so it suits a token or a private key. It must be UTF-8 text: a file that is not,
such as a DER certificate, fails its stack with "the content is not UTF-8 text". To encrypt one:

```sh
sops encrypt --input-type binary --output-type binary --in-place hosts/jao-server/proxy/cert.pem
```

Only **age** recipients are accepted, and the check is strict because the file's author controls it: any key group other than age (`kms`, `gcp_kms`, `azure_kv`, `hc_vault`, `hckms`, `pgp`, and any a newer `sops` adds) would make the real `sops` call out to addresses or programs the author chose, with the host's credentials. So the agent refuses everything it does not recognise as age metadata, before reading any key:

- **YAML, JSON and binary:** one document whose top-level `sops` key holds only the metadata keys `sops` writes for age (`age`, `mac`, `version`, `lastmodified`, the `*_suffix`, `*_regex` and `mac_only_encrypted` options, `shamir_threshold`, and `key_groups` made of `age` groups). Empty foreign lists (`kms: null`, `pgp: []`) are tolerated at the top level, as older `sops` wrote them, and inside a key group, where `sops` writes `hc_vault: []`; every group needs an `age` entry. Refused: an unknown metadata key (a differently cased name, or an escaped one that decodes to an unknown key or a non-empty group), several documents, duplicate keys, an unparseable file, any `!` character (YAML tags such as `!!binary`) or a line starting with `%` (YAML directives) anywhere in the file, and a top-level key that is a case variant of `sops`, a merge key (`<<`) or not ASCII.
- **Dotenv and INI:** every entry whose key starts with `sops_` (dotenv) or key of a `[sops]` section (INI, header in any case) must be age metadata, as above, with `key_groups__list_<n>__map_age__...` for groups, and written in lowercase as `sops` writes it (`key_groups__list_0__MAP_AGE` is refused, not lowercased). The `sops_` prefix is matched in any case, which is stricter than `sops`: a data variable must not start with `sops_` in any case (`SOPS_TOKEN` refuses the file). Any non-ASCII character anywhere in the file refuses it.

`sops` writes encrypted values and comments as `ENC[...]`, so its output passes. The parts it leaves in plaintext are the limit: for YAML and JSON, key names and values left unencrypted by an `unencrypted_*` option must avoid `!` and a line starting with `%`, and top-level keys must be ASCII; for dotenv and INI, the whole file must be ASCII. An INI file is also refused when a header is not exactly `[name]` (`[sops] ; c`), or when a line ends with `\` or holds `"""`, `'''` or a backtick, since the INI reader in `sops` joins such lines and could read a group the check did not see. A refused file fails its stack with "only age recipients are accepted".

The files must live inside the stack's own directory: the agent resolves every link first and refuses a file that leaves the directory (a committed `sub -> ../other-stack`) or is not a regular file.

## How Aegis reads SOPS files

Aegis implements the age-only subset of the SOPS format itself (`crates/sops`): no `sops` binary runs on a host, and there is no fallback to one. Operators keep writing secrets with their own `sops`. The MAC of every file is checked, `mac_only_encrypted` included, and a file with several `key_groups` needs `shamir_threshold` of them (all of them by default) to be opened by the host's keys. Values of the types `str`, `int`, `float`, `bool`, `bytes`, `time` and comments are read; any other `type:` refuses the file. The `unencrypted_comment_regex` and `encrypted_comment_regex` options are not supported and refuse the file.

A `binary` file is written back as the exact bytes that were encrypted. Dotenv and INI files are decrypted value by value and keep their shape, byte for byte what `sops decrypt` prints. YAML and JSON carry the same keys, key order, values and types, written in Aegis's own layout: indentation and quoting may differ from `sops`, and YAML comments are dropped.

## Failures

A file that is not encrypted to this host's key, a missing required file, or a missing or unreadable age key file fails **only that stack**: its status is `failed` and the others still deploy. The message names the file and a fixed reason (no key file, not encrypted to this key, a MAC mismatch, a malformed file, not enough key groups, or a key group other than age), never a key or a decrypted value. If Compose fails, the whole decrypted file and the value of each `NAME=value` line are removed from its message; a single value inside a JSON, YAML or INI secret file is not, so do not rely on the message to hide those.

The decrypted `.env` may not set `COMPOSE_*` or `DOCKER_*` variables, nor `PATH`, `HOME`, `XDG_RUNTIME_DIR` or `SSL_CERT_FILE`, which Compose or Docker read: the stack is refused with the variable name (never its value), so a secret cannot redirect Docker. It is read the way Compose reads it (`export NAME=`, `NAME: value`, a BOM, a bare `NAME` line), and a line that does not start with a plain name (`[A-Za-z0-9_.-]+`) refuses the stack, and a continuation line of a multi-line value usually fails this check, so keep multi-line values in a secret file instead. Variables in an `env_file` only reach the container, so they are not restricted.

## The agent's key

`aegis install` generates the key for you and prints its recipient ([docs/install.md](install.md)). On a host you set up by hand, create it with:

```sh
age-keygen -pq=false -o /var/lib/aegis/age/keys.txt
```

`-pq=false` asks for a classic key: Aegis does not read post-quantum (`AGE-SECRET-KEY-PQ-`) keys yet, and newer `age-keygen` releases may generate one by default. age older than 1.3 has no such flag and only makes classic keys, so leave it out there.

Then give the agent the path in `SOPS_AGE_KEY_FILE`; without it, the agent reads `$XDG_CONFIG_HOME/sops/age/keys.txt`, else `$HOME/.config/sops/age/keys.txt`. Only plain `AGE-SECRET-KEY-` lines are read (several are allowed and each is tried), with `#` comments and blank lines. `SOPS_AGE_KEY_CMD`, `SOPS_AGE_SSH_PRIVATE_KEY_FILE`, plugin and passphrase-protected identities are not supported, and `SOPS_AGE_KEY` is never read, because a key held in a variable is easy to leak.

### What stays in memory

Aegis wipes on drop the key file text, the Shamir shares, the data key, each decoded ciphertext and decrypted buffer, the MAC hasher state, the assembled dotenv or INI plaintext, the data key and plaintext working copies of an encryption, and the text of a new secret key until it is written. These are not wiped: the YAML or JSON value tree and the serializer's output buffer, the decrypted text while its deploy lasts (the domain `Secret`), the copies made to redact it from a Compose error, the plaintext files on tmpfs, and what `docker compose` and the kernel hold.

## File secrets

A container that mounts a `file:` secret can be restarted by `docker restart`, its restart policy or a Docker daemon restart, because the decrypted copy stays at `<store>/<project>/secret-<name>` (see [tmpfs](#tmpfs)):

- A successful deploy removes the copies the stack no longer declares. A failed deploy removes none, so the old containers can still restart, but the copies may already hold the new values.
- A removed stack (a tombstone, or a directory deleted from git) loses its copies once `docker compose down` succeeds. A stack that is only invalid or disabled keeps them.
- Every service that mounts a file secret carries the label `aegis.secrets`, a digest of the encrypted files it mounts, so a commit that changes one recreates that service. Re-encrypting a file, as `sops updatekeys` does, recreates it too. The first deploy of a version that keeps these files recreates such services once.
- A reboot empties tmpfs, and Docker does not retry a container it could not start. The agent reconciles when it starts, writes the copies again and starts those containers. While a stack fails (Docker, the network or the controller that enrols a sidecar may not be up yet) it tries again, after pauses that add up to five minutes.
- `aegis install` removes every decrypted file after its own `up`; the agent's first reconcile writes the copies.

A container that runs as a user other than the agent's cannot read a `0600` copy.

## tmpfs

The agent keeps plaintext under `$XDG_RUNTIME_DIR/aegis`, or `/dev/shm/aegis` when `XDG_RUNTIME_DIR` is unset. Before writing, it checks that the directory is on `tmpfs` or `ramfs` and refuses otherwise, failing the stack instead of writing plaintext to disk. The directory and every project directory must be real directories owned by the agent with mode `0700` (it creates them so); anything else, such as a link or a directory prepared by another user in the shared `/dev/shm`, is refused. Files are `0600`, written beside their name and renamed over it. Prefer a private `XDG_RUNTIME_DIR` over the `/dev/shm` fallback.

Docker bind-mounts `secrets` files from the host path, so the Docker daemon must see the same path. When the agent runs in a container, bind-mount a host tmpfs directory at the same path inside it, for example `-v /run/user/1000:/run/user/1000` with `XDG_RUNTIME_DIR=/run/user/1000`.

## `.sops.yaml`

Put a `.sops.yaml` at the repository root with one `creation_rules` entry per host, matching that host's directory, so a file under `hosts/<host>/` is encrypted to that host's key and nobody else's. Add a **backup recipient** to every rule: losing a host's age key makes its secrets unrecoverable unless another key can decrypt them. Keep the backup key offline, such as on a hardware token or in a password manager.

```yaml
creation_rules:
  - path_regex: ^hosts/jao-server/.*
    key_groups:
      - age:
          - age1hostjaoserver...   # jao-server's agent key
          - age1backupoffline...   # backup recipient, in every rule
  - path_regex: ^hosts/other-host/.*
    key_groups:
      - age:
          - age1hostotherhost...   # other-host's agent key
          - age1backupoffline...
```

`path_regex` is matched against the file path relative to where you run `sops`, so run it from the repository root. Then encrypt in place:

```sh
sops encrypt --in-place hosts/jao-server/vaultwarden/.env
sops encrypt --in-place --input-type dotenv --output-type dotenv hosts/jao-server/vaultwarden/db.secrets
```

The second form is for a name that is not `.env` or `*.env`, which `sops` would otherwise treat as `binary` (right for a whole-file secret, wrong for a list of variables). After adding or removing a recipient, re-encrypt the existing files with `sops updatekeys <file>`. To read a file yourself, use the backup key: `SOPS_AGE_KEY_FILE=backup.txt sops decrypt hosts/jao-server/vaultwarden/.env`.

# The `aegis` command line

`aegis` is the operator's interface. `validate` and `diff` read a checkout of the repository on your machine, `status`, `diff`, `sync` and `updates` call the controller, and `install` installs Aegis on a host ([install.md](install.md)) and `render` renders its base stacks again ([render.md](render.md)).

| Command | What it does |
|---------|--------------|
| `aegis version` (also `aegis --version`, `aegis -V`) | Prints `aegis <release>`, such as `aegis 0.1.0-rc.5`, the release this binary was built as. `aegis install` installs images of this same release unless told otherwise ([install.md](install.md#image-tag-and-the-version-of-aegis)). |
| `aegis render [flags]` | Renders `aegis/agent` and `aegis/controller` again for this release from the install record `install.toml` and the flags, with no root, OAuth credentials or host change ([render.md](render.md)). |
| `aegis validate [path] [--host-value NAME=VALUE]...` | Loads and validates the checkout at `path` (default: the current directory), offline. |
| `aegis status [--events <count>]` | Shows the commit the controller wants, what is wrong with it, what each host reported, what drifts from git and the recent reconcile events. |
| `aegis diff [path] [--host-value NAME=VALUE]...` | Compares the checkout at `path` with what the hosts last reported, and shows the override Aegis renders for each node of each stack. |
| `aegis sync [--host <name>] [--stack <name>]` | Fetches the repository and makes the agents converge now, instead of at the next poll. |
| `aegis restore --host <name> --stack <name> --volume <name> [--list] [--archive <time>] [--identity <file>] [--wait-timeout <s>] [--yes]` | Restores a volume from a backup archive, decrypted on this machine, and rolls back when the stack is not healthy on it; `--list` shows the archives ([backups.md](backups.md#restoring-with-aegis-restore)). |
| `aegis markers [--state <dir> \| --host <name>] [--clear <stack>]` | Lists the commits an agent rolled back and will not try again, or with `--clear` forgets the one of a stack: on the agent's host, or with `--host` through the controller ([agent.md](agent.md#rollback-markers)). |
| `aegis updates` | Shows the newer image tags and digests the controller found at its last look at the registries ([updates.md](updates.md)). |
| `aegis completions <bash\|zsh\|fish>` | Writes the completion script of that shell to the standard output. An unknown shell exits `2`. |
| `aegis man --dir <dir>` | Writes one man page per command into the existing directory `dir`: `aegis.1`, `aegis-sync.1`, and so on. |

The command line is declared once, in `crates/cli/src/args.rs`, and `clap` parses it, prints `--help` and the usage errors, and is what the completions and the man pages are generated from, so none of them is checked in and none can drift from the flags.

## Completions and man pages

The release archives and the flake's `aegis` package carry them in the standard `share/` layout, so a package copies the tree as it is:

| File | Install to |
|------|------------|
| `share/bash-completion/completions/aegis` | `/usr/share/bash-completion/completions/aegis` |
| `share/zsh/site-functions/_aegis` | `/usr/share/zsh/site-functions/_aegis` |
| `share/fish/vendor_completions.d/aegis.fish` | `/usr/share/fish/vendor_completions.d/aegis.fish` |
| `share/man/man1/aegis*.1.gz` | `/usr/share/man/man1/` |

A packager that builds `aegis` itself runs the built binary to write the same files:

```sh
aegis completions bash > aegis
aegis completions zsh > _aegis
aegis completions fish > aegis.fish
mkdir man1 && aegis man --dir man1
```

## Installing with cargo-binstall

Each release publishes static musl archives for amd64 and arm64, and the `aegis-gitops`, `aegis-gitops-controller` and `aegis-gitops-agent` crates carry `[package.metadata.binstall]` pointing at them, so `cargo binstall` downloads the binary instead of compiling it:

```sh
cargo binstall aegis-gitops
```

The package is `aegis-gitops` and installs the `aegis` binary (the plain `aegis` crate on crates.io is another project). Use `aegis-gitops-controller` or `aegis-gitops-agent` for those binaries, and `cargo install` takes the same names. Before the first crates.io release, name the repository: `cargo binstall --git https://github.com/jaoppb/aegis aegis-gitops`. The archive names are fixed by `scripts/package-binaries.sh`.

## Exit codes

Every command ends with one of three codes, so a script or a pre-push hook can tell a finding from a failure:

| Code | Meaning |
|------|---------|
| `0` | The command ran and found nothing. |
| `1` | The command ran and a check found something. |
| `2` | The command could not complete: a bad flag or path, a controller that cannot be reached or refuses the caller. |

What counts as a finding:

| Command | `1` when |
|---------|----------|
| `validate` | any stack is rejected. `2` when `path` is not a directory with a `hosts/` or `aegis/` directory. |
| `status` | no commit has loaded, the newest commit cannot be read, the remote cannot be fetched, a host has no agent address, has not confirmed the target commit or has a failing agent, a stack is rejected, `failed` or `invalid`, or a host or stack drifts from the target, a node advertises routes or an exit node the tailnet has not approved, or a host's agent holds a rolled-back commit (a marker). The recent events and the requests the controller refused are listed and never make it exit `1`. |
| `diff` | a stack of the checkout is not `running` on its host (or a tombstoned one is not `purged`), a host the checkout declares stacks for has not reported, a host is at another commit than the controller's target, the controller has no target commit yet, an override cannot be rendered, a stack is rejected in the checkout, or a stack still `running`, `failed` or `invalid` on a host is not in the checkout. |
| `sync` | a host could not be synced, a stack failed or is invalid after the sync, or the sync reached no host. |
| `updates` | a service or a sidecar pin has a newer tag, a pinned digest that moved, or an image the registry could not answer for, or a stack's bump did not reach git. A controller that has not looked yet, an unpinned image, a manual or built service, a manual or built-in sidecar pin are listed and never make it exit `1`. |

An `orphaned` or `purged` stack is the expected outcome of removing a stack ([agent.md](agent.md)), so it is listed by `status`, `diff` and `sync` and never makes them exit `1`.

## Logging

| Variable | Meaning |
|----------|---------|
| `AEGIS_LOG`, `AEGIS_LOG_FORMAT` | The log level (default `warn`) and format (`human` or `json`) on standard error, see [logging.md](logging.md). A value that is not valid exits `2`. |

## Reaching the controller

`status`, `diff` and `sync` call the controller at `--controller <url>`, or at `AEGIS_CONTROLLER` when the flag is absent, which must be `https` and name the controller's full `MagicDNS` name, such as `https://ctl.tailnet.ts.net:7480` ([controller.md](controller.md#https)); `http` is refused, except for a loopback host. There is no configuration file.

The controller recognises you by your Tailscale identity, not by a tag: a personal device that is tagged becomes a shared device, so an operator's laptop stays untagged. The controller lists the logins it accepts in `AEGIS_OPERATORS` ([controller.md](controller.md)), and only an untagged node of one of those people is an operator. An operator reads the whole fleet with `GET /v1/fleet` (an agent reads only its own host), and can call `GET /v1/health` and the sync routes; it cannot report as an agent or enrol a sidecar. The ACL must also let your device reach the controller ([tailscale-acl.md](tailscale-acl.md)). A controller without `AEGIS_OPERATORS` admits no operator, and the command exits `2` with `403`. The controller also checks that the `Host` of the call is its own name ([controller.md](controller.md#browser-requests)): dial its `MagicDNS` full or short name or a tailnet IPv4 or IPv6 address in `--controller`. A custom DNS name for the controller gets `421`, and the command exits `2` with a message that lists the accepted forms. Upgrading to 0.4.0: change a `--controller` or `AEGIS_CONTROLLER` that holds a custom name.

## `aegis validate [path]`

Runs the loader, the validation rules and the compose allowlist, as an agent does at sync time, without a network or a controller. Each rejected stack is listed with its violations:

```text
invalid hosts/jao-server/broken
  hosts/jao-server/broken/compose.yaml: ...
1 rejected, 7 valid
```

A clean checkout prints `ok: <n> stacks`.

A mount source that starts with `${AEGIS_HOST_HOME}`, `${AEGIS_HOST_DOCKER_SOCKET}` or another `AEGIS_HOST_*` variable ([agent.md](agent.md#host-specific-paths-and-ids)) is checked as the absolute host path it resolves to. Without a host, `validate` resolves them to stand-ins; `--host-value NAME=VALUE`, which may be repeated (and `diff` takes too), sets the real ones, such as `--host-value AEGIS_HOST_HOME=/home/jao`. A value that does not fit its variable (a uid that is no number, a relative path) exits `2`; a variable no host provides, such as `${AEGIS_HOST_HOM}`, rejects the stack.

`validate` also checks the committed `aegis/agent` and `aegis/controller` against the fleet and rejects them with the violations ([install.md](install.md#customising-the-reserved-stacks)): a `[backup]` destination the agent does not mount at the same path, a missing `AEGIS_BACKUP_IMAGE`, a partial `AEGIS_PUSH_URL`/`AEGIS_PUSH_WORKDIR`/`AEGIS_GITHUB_TOKEN_FILE` set, a `_FILE` path that is neither mounted nor a declared secret, and `AEGIS_WEBHOOK_LISTEN` without a secret. It reads the literal `AEGIS_HOST_*` of the `environment:` of `aegis/agent` as the host values; `--host-value` still wins, and a value there that does not fit its variable exits `2`.

Every error of an `aegis.toml` is printed as `<file>:<line>: <reason>`. The reason is `invalid aegis.toml: <key path>: <message>` for a parse or value error (the key path is left out when there is none) and `<key path>: <message>` for a rule checked against `compose.yaml` or another route. The line and the key path are left out when none is known. A stack reports the first parse error of its `aegis.toml`, since the file is read in one pass; the rules are checked afterwards and may add several:

```text
invalid hosts/jao-server/sharefile
  hosts/jao-server/sharefile/aegis.toml:6: nodes.sharefile.join[0]: service `nfs` is not defined in compose.yaml
  hosts/jao-server/sharefile/aegis.toml:9: nodes.sharefile.routes[1].service: service `api` is not defined in compose.yaml
invalid hosts/jao-server/monitoring
  hosts/jao-server/monitoring/aegis.toml:4: invalid aegis.toml: nodes.monitoring.routes[1].port: port must not be zero
```

| Error | Line | Key path |
|-------|------|----------|
| TOML syntax | the line of the syntax error | none |
| Unknown field | the field | the table that holds it, such as `nodes.monitoring`; none at the top level |
| Wrong type | the value | the path of the value, such as `nodes.monitoring.routes[0].port` |
| Renamed key | the old key | none: the message names the old and the new key |
| Invalid value (a hostname, tag, service, path or port) | the value | its path, such as `tags[1]` |
| A service missing from `compose.yaml` | the route for `routes`, the node's table for `join` | `nodes.<hostname>.routes[<n>].service` or `nodes.<hostname>.join[<n>]` |
| Two routes for one path | the later route | `nodes.<hostname>.routes[<n>].path` |
| Another rule on a node (for example no tags) | the node's table | none: the message names the node |

Array elements count from 0. `aegis status`, the controller's load and the agent's report carry the same text for a rejected stack.

## `aegis status`

```text
target 3fe0623
jao-server  agent mapped  confirmed
  at 3fe0623
  hosts/jao-server/pihole  running
  hosts/jao-server/old  orphaned
    volume aegis-old_data
```

Rejected stacks of the target, an unreadable newest commit and a failed fetch are listed above the hosts, followed by the requests for a node the controller refused (`refused jao-server vault: too many keys, 2 time(s), last 40s ago`), which are shown and never make `status` exit `1`. Each host line says whether the controller has an agent address for it and whether it confirmed the target commit (`confirmed`, `pending` or `failing: <reason>`).

After the hosts come the drift, one finding per host or stack whose last report differs from git, one finding per node whose advertised routes or exit node the tailnet has not approved (`approval gate (hosts/box/vpn on box): the exit node wait for the tailnet to approve them`; `approvals unknown: <reason>` when the tailnet could not be read, which is information), and the recent events of each host, newest first, which are information:

```text
drift hosts/jao-server/web on jao-server: is not running the target
drift hosts/jao-server/db on jao-server: differs from the target: service redis is stopped
drift vaultwarden (hosts/jao-server/vaultwarden on jao-server): carries tag:web, git says tag:web tag:vaultwarden: a tag is outside AEGIS_ENROLL_TAGS
events
  jao-server hosts/jao-server/web failed at 3fe0623 in 5200ms, 40s ago
  jao-server no report: unanswered, 100s ago
```

A node whose device has other tags than git declares, and that the controller could not retag, is one such line: it names the node, its stack and host, what the device carries, what git says and why (`a tag is outside AEGIS_ENROLL_TAGS`, or `tailscale did not apply the tags, retried every poll`), see [retagging](exposure.md#retagging).

After the events come the markers of each host with an agent, one finding per commit the agent rolled back and will not try again, so `status` exits `1` while one stands (clear it with `aegis markers --host <name> --clear <stack>`); a host whose agent cannot be asked is a line of information and never changes the exit code. Nothing is printed when no host holds a commit back:

```text
markers
  jao-server  aegis-web  rollback  3fe0623  the new containers were not healthy
  box: markers unavailable: the controller answered 502 Bad Gateway: the agent is unreachable
```

`--events <count>` sets how many events each host lists (default `5`, `0` for none, at most `100`). See [controller.md](controller.md#event-history-and-drift) for what is recorded and kept.

## `aegis diff [path]`

Compares the stacks the checkout declares with the last report of each host, stack by stack:

```text
controller target 3fe0623
host jao-server
  at 3fe0623
  hosts/jao-server/pihole  same
  hosts/jao-server/web  not deployed
  hosts/jao-server/old  orphaned on the host, not in this checkout
override of hosts/jao-server/web (the tailnet name is a placeholder):
  services:
    tailscale:
      ...
```

The comparison is against the last report of each agent, so it is as fresh as the last reconcile; run `aegis sync` first for a current answer. The override is what Aegis renders for each node of a stack ([exposure.md](exposure.md)): the auth key is the `${AEGIS_TS_AUTHKEY_<HOSTNAME>}` placeholder and the tailnet name is a placeholder, because only the controller knows the real ones. The dashboard reads the same comparison, with the compose texts of the target and of the commit the host reported, from `GET /v1/hosts/{host}/stacks/{stack}/diff` ([controller.md](controller.md#get-v1hostshoststacksstackdiff)).

## `aegis sync [--host <name>] [--stack <name>]`

Asks the controller to fetch the repository now and make the agents converge to the newest commit, then waits for them. Without `--host` it syncs every host that has an agent, at the same time. `--stack` limits the reconcile to that one stack of each host it reaches: the others are left alone, nothing is taken down, and the sync does not change whether the host counts as confirmed (its report covers one stack only, so the agent does not report it to the controller). A host that has not confirmed the target commit is still reconciled whole at the next poll.

```text
jao-server: at 3fe0623
  hosts/jao-server/pihole  running
```

It exits `2` when the controller has no commit to sync to (`409`) or cannot fetch the repository (`502`), and prints the reason the controller gave ([controller.md](controller.md#errors)). A host that is already reconciling is reported as not synced rather than queued.

## `aegis markers`

Without `--host` it runs on the host of an agent, with no controller: it reads the state directory of the agent (`--state`, default `/var/lib/aegis/state`) and prints one line per marker with the project, the mechanism, the commit and why it was rolled back. It exits `1` when there is a marker and `0` when none holds a commit back:

```text
aegis-controller  rollback  3fe0623  the new containers were not healthy
```

`--clear <stack>` deletes the marker of the stack, so the agent tries its commit again at the next reconcile. See [agent.md](agent.md#rollback-markers).

With `--host <name>` (and `--controller`, or `AEGIS_CONTROLLER`) it asks the controller for that host's agent instead, so an operator needs no shell on the host: the same lines, the same exit codes, and `--clear <stack>` clears through `DELETE /v1/hosts/{host}/markers/{project}` ([controller.md](controller.md#get-v1hostshostmarkers-and-delete-v1hostshostmarkersproject)). `--state` is for the local form alone.

## `aegis updates`

Reads what the controller found at its last look at the registries for newer images ([updates.md](updates.md)), one line per service with its image and what was found, and says how long ago the controller looked:

```text
looked at the registries 120s ago
jao-server/web/app  nginx:1.27.0  newer tag: 1.28.0
jao-server/web/db  postgres:16.1  no digest pinned, the tag is now: sha256:0f3c...
jao-server/web/job  (no image)  built here, not checked
jao-server/web  pull request open: https://github.com/me/stacks/pull/12
```

The sidecar image pins follow the services, one line per pin, marked as sidecar pins, with the file that holds it (`fleet` or `host/stack`), the sidecar, the image and its policy; the image Aegis ships with for a sidecar the fleet file leaves unpinned reads `built-in image, not bumped` ([updates.md](updates.md#what-the-controller-lists)):

```text
fleet  tailscale  tailscale/tailscale:v1.104.7  sidecar pin (minor): newer tag: v1.105.0
fleet  caddy  caddy:2.11.9  sidecar pin (manual): built-in image, not bumped
```

When the controller puts newer images into git ([updates.md](updates.md#committing-a-bump)), one line per stack follows the services with the pull request it opened (`pull request open`, `pull request open, merges itself when its checks pass` or `pull request merged`, with its address) or `newer images not put into git` and the reason.

It does not ask the registries itself and changes nothing; the controller looks every `AEGIS_UPDATE_CHECK_SECS` ([controller.md](controller.md)). It exits `1` for a newer tag, a moved digest, a registry that could not answer or a bump that did not reach git, and `2` when the controller refuses the caller (`403`).

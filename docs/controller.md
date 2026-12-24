# Running the controller

The controller polls the GitOps repository, loads and validates each new commit, tells every agent to converge to it, serves the status of the fleet and enrols the Tailscale sidecars of the nodes of stacks (`POST /v1/enrollments`, see [exposure.md](exposure.md)) and deletes the node of a purged stack (`DELETE /v1/nodes/{hostname}`, see [agent.md](agent.md)). One router serves `/v1/fleet`, `/v1/hosts/{host}/status`, `/v1/enrollments`, `/v1/nodes/{hostname}`, `/v1/updates` and the sync routes. Every route is behind the tag check that admits only `tag:aegis-agent` peers, and every agent route but `GET /v1/health` is bound to the host the caller serves ([Which host a caller is](#which-host-a-caller-is)), with two differences for operators (see `AEGIS_OPERATORS`): `GET /v1/fleet` and `GET /v1/health` also admit an operator, and `GET /v1/updates` and the sync routes admit operators only (an agent gets `403`). Its view of the fleet is derived, so a restart looks at the repository again and tells the agents again, and a reconcile is idempotent; the only thing it keeps on disk is the event history, and only when `AEGIS_STATE_DIR` is set. The [dashboard](#dashboard)'s static files, when `AEGIS_WEB_DIR` names them, are the one exception: they hold no data and any tailnet peer that reaches the controller gets them.

## Routes

The API is resource-oriented: resources are plural nouns, no path has a verb, and the HTTP method states the action. Every route behind the caller check is also answered `403` to a caller its role does not admit, `503` when the whois lookup fails (and, for a route that reads the desired state, before a commit has loaded), and `415` or `422` for a body that is not the JSON the route takes. Every error has the same body, a problem with a `kind` ([Errors](#errors)).

| Route | Caller |
|-------|--------|
| `GET /v1/health` | agent, operator |
| `GET /v1/fleet` | agent (its own host), operator |
| `GET /v1/fleet/changes` | operator |
| `PUT /v1/hosts/{host}/status` | the agent of `{host}` |
| `POST /v1/enrollments` | agent |
| `DELETE /v1/nodes/{hostname}` | agent |
| `GET /v1/updates` | operator |
| `POST /v1/webhooks` | signed (the webhook listener only) |
| `POST /v1/syncs` | operator |
| `POST /v1/hosts/{host}/syncs` | operator |
| `GET /v1/hosts/{host}/stacks/{stack}/diff` | operator |
| `GET /v1/hosts/{host}/stacks/{stack}/volumes/{volume}/archives` | operator |
| `GET /v1/hosts/{host}/stacks/{stack}/volumes/{volume}/archives/{archive}` | operator |
| `POST /v1/hosts/{host}/stacks/{stack}/volumes/{volume}/restorations` | operator |
| `GET /v1/hosts/{host}/markers` | operator |
| `DELETE /v1/hosts/{host}/markers/{project}` | operator |

The bodies, headers and status codes of every route are in the [OpenAPI document](openapi/controller-v1.json) (OpenAPI 3.1, `docs/openapi/controller-v1.json`), which is generated from the code with `just openapi` and is the one source for them: a test fails when the file is stale, and each route is tagged `operator`, `agent` or `webhook` after its caller. The agent's own API is not in it.

**Compatibility.** `/v1` changes only additively: new routes, new optional response fields and new `kind` values. A new response field is additive only towards clients at 0.4.0 or later (the 0.3.0 CLI and agents reject an unknown response field), and a new request field only towards a server at least as new as the client. A removal, a rename, a new value of a closed response enum, or any change `oasdiff` reports as an error is breaking and needs the `api-breaking` label on its pull request and a `Changed` changelog bullet marked breaking. The `OpenAPI Breaking` check compares the document with the one of the base branch, so it also applies to a route that no release has shipped yet.

The controller calls the agent's `POST /v1/reconciliations` ([agent.md](agent.md)).

## Errors

Every error the controller and the agent answer is an [RFC 9457](https://www.rfc-editor.org/rfc/rfc9457) problem, sent as `application/problem+json`. That covers what a route refuses, what the caller check refuses, a body or a path the route cannot read, a path no route has (`404`) and a method a route does not take (`405`):

```json
{"type": "about:blank", "title": "Conflict", "status": 409, "detail": "no commit has loaded yet", "kind": "not_ready"}
```

- `type` is always `about:blank` and `title` is the phrase of the status. The meaning is in `kind`.
- `kind` is a closed word, one per reason a client could act on differently, named for the cause and not for the status. Switch on it, never on `detail`.
- `detail` is for a person. It is a fixed text, or a message Aegis built from the names in the request; it never holds what `tailscale`, `docker` or `git` printed.
- A `429`, and the agent's `409` for `busy`, also carry `Retry-After`.
- A caller that no route admits gets `403` with `not_admitted` on every path, also one that no route has, so it learns nothing about the routes.

| `kind` | Status | Meaning |
|--------|--------|---------|
| `not_admitted` | `403` | The caller's role is not admitted on the route. |
| `identity_unavailable` | `503` | The whois lookup failed, so the caller could not be identified. |
| `misdirected` | `421` | An operator's `Host` is not the controller's own name or address ([Browser requests](#browser-requests)). |
| `foreign_origin` | `403` | An operator's `POST`, `PUT` or `DELETE` carries an `Origin` that is not the controller. |
| `own_name_unavailable` | `503` | The controller could not read its own names to check the `Host`; the next request reads again. |
| `wrong_host` | `403` | The caller is the agent of no host of `AEGIS_AGENTS`, or of another host than the path names. |
| `malformed_request` | `400`, `415`, `422` | The body, the path, a name in them or a header is not what the route takes. |
| `too_large` | `413` | The body is over the route's limit. |
| `no_such_route` | `404` | No route has that path. |
| `method_not_allowed` | `405` | The route does not take that method. |
| `internal` | `500` | A fault of the server. |
| `not_ready` | `409`, `503` | No commit has loaded yet. |
| `commit_unreadable` | `409` | The newest commit cannot be read. |
| `repository_unreachable` | `502` | The repository cannot be fetched. |
| `no_such_host` | `404` | The controller has no agent for the host. |
| `no_such_stack` | `404` | Neither the target commit nor the host's report has the stack. |
| `rate_limited` | `429` | Too many sidecar keys were minted in the window ([exposure.md](exposure.md)). |
| `not_placed` | `403` | The desired state does not place that node on the caller's host. |
| `wrong_tags` | `403` | The tags asked for are not the node's. |
| `tag_not_allowed` | `403` | A tag is reserved for Aegis or is not in `AEGIS_ENROLL_TAGS`. |
| `not_purged` | `403` | The desired state does not let the host delete that node. |
| `ambiguous_node` | `409` | Several tailnet nodes share the hostname, so none was deleted. |
| `tailnet_tag_denied` | `502` | The OAuth client may not put the tag on a node: its `tagOwners` entry does not name the client ([tailscale-acl.md](tailscale-acl.md#troubleshooting-a-failed-mint)). |
| `tailnet_scope_missing` | `502` | Tailscale refused the call (`403`) and the OAuth client lacks a scope it needs. |
| `tailnet_credentials_rejected` | `502` | Tailscale rejected the OAuth credentials of the controller, or they expired. |
| `tailnet_rate_limited` | `502` | Tailscale's own rate limit was reached; Aegis's key limit is `rate_limited`. |
| `tailnet_unavailable` | `502` | Tailscale could not be reached or answered with a server error. |
| `tailnet_failed` | `502` | Tailscale refused the call for a reason that fits none of the kinds above. |
| `agent_failed` | `502` | A call the controller relayed to an agent failed. |
| `signature_invalid` | `401` | The signature of a webhook is missing or wrong ([webhooks.md](webhooks.md)). |
| `checkout_failed` | `502` | The agent's checkout could not move to the commit ([agent.md](agent.md)). |
| `no_such_volume` | `404` | The stack does not declare that volume under `[backup]` ([backups.md](backups.md)). |
| `no_such_archive` | `404` | The volume has no such archive. |
| `no_such_marker` | `404` | The project has no marker to clear. |
| `other_host` | `404` | The agent serves another host than the path names. |
| `busy` | `409` | The agent is busy with a reconcile, a backup or a restore; `Retry-After` says when to ask again. |
| `safety_kept` | `409` | The safety volume of an earlier restore is still there. |
| `restore_failed` | `500` | The restore could not run. |

The `tailnet_*` kinds come from the mint of a sidecar key, the deletion of a node and the read of the approved routes. The kind is picked from the HTTP status of Tailscale's answer (and, for a `403`, from whether its message names a tag), and the `detail` is a fixed sentence: what Tailscale answered is not in the body, the log or the status. The controller logs each failure at `warn` with the host, stack, node and the cause. A mint Tailscale refused is not counted against `AEGIS_MINT_PER_STACK`, so the retry after the fix is not turned away.

The restore routes of the controller pass on the `kind` and the `detail` the agent answered for a `400`, `404` or `409`.

**Compatibility.** A later release may add a `kind` or a member to the body. A client ignores the members it does not know and treats a `kind` it does not know as an unknown refusal of that status; the Rust client reads it as `unknown`, which no server sends. In the same way the answers of the API (`GET /v1/updates`, the enrolment answer, the restore answers) may gain fields, which a client from 0.4.0 on ignores. A request body still rejects a field the server does not know.

**Upgrading from 0.3.x.** Errors used to be an empty body or a plain-text reason, and the released 0.3.x `aegis` and agents reject an answer field they do not know. Upgrade the CLI and the agents to 0.4.0 before, or together with, a controller newer than 0.4.0. In between:

- A 0.3.x `aegis` or agent that meets a 0.4.0 server prints the JSON of the problem as the reason of a failed restore, and reads every other refusal by its status as before.
- A 0.4.0 `aegis` or agent that meets a 0.3.x server reads its plain text as the `detail` of an `unknown` problem, and reads an empty body by its status.
- Deleting a node that is already gone answers `204` instead of a `404` that said `no such node`. An agent of either version reads both as done.

## Browser requests

A browser on an operator's device is an operator by its Tailscale identity alone, so a web page the operator visits could reach the controller through DNS rebinding or a cross-site request. For operator callers only (a tagged agent is never checked, whatever name it dials), the controller checks, in this order:

1. **`Host`.** It must be the controller's own `MagicDNS` full name, its first label, or one of its tailnet addresses (IPv6 in brackets), compared without the port, in lower case and without one trailing dot. The controller reads them from the `status` of the `tailscaled` [local API](#the-tailscaled-socket) when first needed, reuses them for a minute and reads again after a failure. An absent, unparsable or other `Host` is answered `421` (`misdirected`); a failed reading is `503` (`own_name_unavailable`). A node without a `MagicDNS` name is known by its addresses alone.
2. **`Origin`.** On `POST`, `PUT` and `DELETE`, and on `GET /v1/fleet/changes`, an `Origin` header must be `http://` or `https://` followed by that `Host`; any other, `Origin: null` included, is `403` (`foreign_origin`). A request without `Origin` passes, as the CLI sends none.

The `detail` of the three refusals is a fixed text: it never repeats the `Host` received or the names accepted. There is no override: an operator who dials a custom DNS name for the controller gets `421` and must dial the full or short `MagicDNS` name, or a tailnet address.

**Upgrading to 0.4.0.** An `aegis` or a browser that reaches the controller under a custom DNS name (a CNAME, a reverse proxy name) stops working: dial a name listed above, in `--controller` or `AEGIS_CONTROLLER`.

## Dashboard

The controller binary carries the dashboard, the static files of the web app, and serves it at `/` on the same port and origin as its API, with no setting. The app reads everything it shows from `/v1`, as an operator. A build without the `dashboard` cargo feature (`--no-default-features`) carries no files and serves none.

- **Who sees it.** The files hold no data, so they are served to any tailnet peer that reaches the controller, before the role and [`Host` checks](#browser-requests): a browser of someone who is not an operator, or that dials a name the controller does not answer to, still loads the app, which then shows why `/v1` refused it (`403`, `421`). `/v1` keeps every check, and a peer that cannot be identified still gets `503`.
- **Routes.** `/` and the client routes `/hosts`, `/events` and `/sync` (with any path below them) answer `index.html`, each top-level file of the build has its own route (`/favicon.ico`), and `/assets/...` answers the files under `assets/`. A path that names no file is a problem `404` (`no_such_route`) and a method other than `GET` or `HEAD` a problem `405`. There is no catch-all, so every `/v1` path keeps its answer.
- **What is embedded.** The top-level files and everything under `assets/`, never a dotfile. A top-level file whose name is not plain (`[A-Za-z0-9][A-Za-z0-9._-]*`) or is a path of its own (`v1`, `assets`, a client route) is not served, with a `warn` of kind `reserved_name`.
- **Headers.** Every answer of the controller, `/v1` included, carries `X-Content-Type-Options: nosniff`. The files also carry a `Content-Security-Policy` that lets a page load only its own scripts, styles and images (`default-src 'self'`, no framing, no forms), `Referrer-Policy: no-referrer`, and `Cache-Control: public, max-age=31536000, immutable` for the files under `assets/` (their names change with their content) or `no-cache` for the others.
- **Turning it off.** `AEGIS_DASHBOARD=off` serves no dashboard and `/` is a problem `404`. Unset, empty or `on` serves it, and any other value refuses to start.

**Upgrading to 0.5.0.** `AEGIS_WEB_DIR` is gone and nothing reads it. A controller that set no directory, or set `AEGIS_WEB_DIR=` (empty) to turn the dashboard off, now serves it to any tailnet peer that reaches the controller: set `AEGIS_DASHBOARD=off` to keep it off. A directory of your own is no longer served.

## Building the controller

The `dashboard` feature of `aegis-gitops-controller` is on by default, and its build takes the files from the first of: the directory `AEGIS_DASHBOARD_DIST` names (absolute, or relative to the crate), the crate's `dashboard/` directory (the package on crates.io carries it, so `cargo install` needs no node), or a `vite build` of `web/`, which needs node and pnpm (and network on a cold pnpm store). With none of them the build fails; `--no-default-features` builds a controller without a dashboard.

## HTTPS

The controller serves its API (`AEGIS_LISTEN`) over TLS with the node's own `ts.net` certificate; there is no plain `http` mode. The webhook listener (`AEGIS_WEBHOOK_LISTEN`) stays plain `http`: GitHub reaches it from outside the tailnet and signs every request ([webhooks.md](webhooks.md)).

- **Certificate.** At start the controller reads its full `MagicDNS` name from `tailscaled` and asks it for the certificate of that name (`GET /localapi/v0/cert/<name>?type=pair`), which answers the certificate and key together, so the key never touches the disk. HTTPS certificates must be enabled for the tailnet (the admin console, DNS page; see [tailscale-acl.md](tailscale-acl.md#https-certificates) for the error when they are not), the node needs a `MagicDNS` name, and the user the controller runs as must be allowed to ask `tailscaled` for certificates: only root and the Tailscale operator are. `aegis install` starts its sidecar with `--operator=aegis` (and the same user database as the controller, so `tailscaled` can name the user); the container units run as root; the native unit runs as the fixed user `aegis-controller`, which you make the operator once with `tailscale set --operator=aegis-controller` (the NixOS module does it when `services.tailscale` is enabled). Denied, the controller does not start and exits with `cannot serve over TLS: tailscaled denied the certificate: the user the controller or agent runs as must be root or the Tailscale operator (tailscale set --operator=<user>), see docs/controller.md and docs/agent.md`. Without a certificate the controller does not start: it writes one `Error:` line with a fixed message to stderr, exits 1 and never repeats what `tailscaled` answered. Every other start-up error is reported the same way.
- **Renewal.** Every twelve hours the controller asks again (`tailscaled` issues a new certificate only when the one it holds nears its end) and presents the new one from the next handshake on, with no restart. A failed renewal keeps serving the certificate it has, is retried every hour and is logged as `certificate_renewal_failed` only.
- **Redirect.** A connection to `AEGIS_LISTEN` that does not start with a TLS handshake is answered `308` with `Location: https://<full name>:<port><path>`, so a browser that types `http://` reaches the dashboard. The target is the node's own full name, never the `Host` the request carried, so it cannot lead anywhere else. A client that does not follow redirects (`aegis`, the agent) sees the `308` and fails.
- **Names.** The certificate is for the full `MagicDNS` name only, so a client must dial `https://<host>.<tailnet>.ts.net:7480`: the short name and the tailnet addresses still pass the [Host check](#browser-requests) but fail the certificate check. `aegis`, the agents and `aegis install` take an `https` controller URL and refuse `http` (only a loopback host such as `http://127.0.0.1:7480` is allowed, for a port forward).

**Upgrading to 0.4.0.** Upgrade the controller, the agents and `aegis` together, and point every client at the controller's `https` full-name URL: `--controller` or `AEGIS_CONTROLLER` for `aegis`, `AEGIS_CONTROLLER` for each agent (`aegis install --controller https://...`, then re-run `aegis install` on every host, which re-renders the compose files, now with the sidecar's `--operator=aegis` that lets the controller get its certificate, and recreates the sidecar). A host that runs the native unit gets the user `aegis-controller` in place of the former `DynamicUser` (Arch packages install it through `sysusers.d`; elsewhere create it): create it, run `tailscale set --operator=aegis-controller` and restart the unit. An agent or `aegis` still on `http://` is refused at start (the agent) or by the command (`aegis`), and a 0.3.x agent cannot reach a 0.4.0 controller. The controller's calls to the agents (`AEGIS_AGENTS`) need `https` full-name URLs, since the agents serve TLS too (a plain `http` entry is refused at start, except for a loopback host): re-run `aegis install` on every host, see [agent.md](agent.md#https).

## The tailscaled socket

The controller and the agent ask the node's `tailscaled` about their own name, the caller of each request and their certificate through its local API, over its unix socket. Neither needs the `tailscale` CLI. `AEGIS_TAILSCALE_SOCKET` names the socket, an absolute path; unset it is `/var/run/tailscale/tailscaled.sock`, the path the units, the NixOS modules and the stacks of `aegis install` mount. Any other value that is not an absolute path (an empty one included) stops the process at start. `tailscaled` decides by the caller's uid: names and callers are open to anyone who reaches the socket, and the certificate only to root and the Tailscale operator.

## Configuration

| Variable | Required | Meaning |
|----------|----------|---------|
| `AEGIS_LISTEN` | yes | The socket address to serve on, normally the tailnet address, such as `100.64.0.7:7480`. The port serves TLS with the node's `ts.net` certificate and answers a plain `http` request with a redirect ([HTTPS](#https)). |
| `AEGIS_REPO_URL` | yes | The repository to follow. A URL with credentials (`https://token@host/...`, or a password in any URL) is refused. |
| `AEGIS_DASHBOARD` | no | `on` (the default, also when unset or empty) or `off`: whether the controller serves its [dashboard](#dashboard) at `/`. Any other value refuses to start. |
| `AEGIS_STATE_DIR` | no | An absolute path, without `..`, for the controller's own state: the event history `events.db` (`SQLite`, see [Event history and drift](#event-history-and-drift)). It is created when missing, and the user the controller runs as must own it (a native unit gets `StateDirectory=aegis-controller`). Unset or empty keeps the history in memory, lost when the controller restarts. |
| `AEGIS_WORKDIR` | yes | An absolute path for the disposable checkout. It is rebuilt when missing or damaged (including a checkout a failed `git init` left half-made, because the marker is written before `git init`), and everything in it that the commit does not hold is deleted, so give it a directory of its own: a non-empty directory, or a git repository the controller did not create (it marks its own with `.git/aegis-managed`), is refused. Git refuses a repository whose top belongs to another user, so when the directory exists and another uid owns it (the root-owned `/var/lib/aegis/work` of the images), the controller uses its `repo` subdirectory instead; bootstrap sets `/var/lib/aegis/work/repo`. |
| `AEGIS_REPO_BRANCH` | no | The branch to follow. Default `main`. |
| `AEGIS_POLL_SECS` | no | Seconds between two looks at the repository. Default `60`, at least `5`. |
| `AEGIS_WEBHOOK_LISTEN` | with `AEGIS_WEBHOOK_SECRET` | The socket address of a second listener that serves only `POST /v1/webhooks` ([webhooks.md](webhooks.md)) and wakes the poll loop; set it with the secret, or neither. |
| `AEGIS_WEBHOOK_SECRET` (or `AEGIS_WEBHOOK_SECRET_FILE`) | with `AEGIS_WEBHOOK_LISTEN` | The shared secret of the HMAC-SHA256 signature of a webhook, in the variable or in the file its `_FILE` variable names; never both, never logged. |
| `AEGIS_UPDATE_CHECK_SECS` | no | Seconds between two looks at the registries for newer images ([updates.md](updates.md)). Default `21600` (six hours); `0` turns the look off; otherwise at least `60`. |
| `AEGIS_PUSH_URL` | no | A remote the controller may write, to put newer images into pull requests ([updates.md](updates.md#committing-a-bump)): a `github.com` repository (`git@github.com:owner/name.git` or `https://github.com/owner/name.git`), usually the same repository as `AEGIS_REPO_URL` with a deploy key that can write. Credentials in the URL are refused. Set it together with `AEGIS_PUSH_WORKDIR` and `AEGIS_GITHUB_TOKEN_FILE`, or none of them. |
| `AEGIS_PUSH_WORKDIR` | with `AEGIS_PUSH_URL` | An absolute path for the scratch clone the bump commits are made in, different from `AEGIS_WORKDIR`, for example `/var/lib/aegis/work/push` in the image. It is rebuilt when missing or damaged under the same rules as `AEGIS_WORKDIR`. |
| `AEGIS_GITHUB_TOKEN_FILE` | with `AEGIS_PUSH_URL` | An absolute path to a file that holds a GitHub token, read once at start (a trailing newline is ignored; [install.md](install.md#the-write-key-and-the-token) shows it as a SOPS secret): a fine-grained token limited to the repository of `AEGIS_PUSH_URL` with write access to contents and pull requests. It opens the pull requests and enables auto-merge; it is sent only over `https`, and is never logged or shown. |
| `AEGIS_TS_CLIENT_ID`, `AEGIS_TS_CLIENT_SECRET` (or `AEGIS_TS_CLIENT_ID_FILE`, `AEGIS_TS_CLIENT_SECRET_FILE`) | yes | The Tailscale OAuth client (each value either in its variable or in the file its `_FILE` variable names, such as a systemd credential, [systemd.md](systemd.md); never both) the controller mints sidecar keys with for `POST /v1/enrollments` ([exposure.md](exposure.md)). The controller does not start without them. |
| `AEGIS_ENROLL_TAGS` | yes | Comma-separated ACL tags a stack's node may carry, such as `tag:app` ([exposure.md](exposure.md)). The controller does not start without it. |
| `AEGIS_OPERATORS` | no | Comma-separated Tailscale logins, such as `ada@example.com`, of the people who may use `aegis status`, `diff` and `sync` ([cli.md](cli.md)). Only an untagged node owned by one of them is an operator; unset or empty admits nobody. Logins must be printable ASCII without spaces or commas (otherwise the controller does not start) and compare without regard to ASCII case. |
| `AEGIS_MINT_PER_STACK`, `AEGIS_MINT_PER_HOST`, `AEGIS_MINT_TOTAL` | no | How many sidecar keys the controller mints in the window, for one stack of one host (per node: the limit is multiplied by the number of nodes the stack declares), for one host and in total. Defaults `3`, `20` and `50`; a whole number of at least `1` ([exposure.md](exposure.md)). |
| `AEGIS_MINT_WINDOW_SECS` | no | The window the three limits count in, in seconds. Default `3600`, at least `60`. |
| `AEGIS_AGENTS` | no | The agents, as comma-separated `host=url` pairs such as `jao-server=https://jao-server-aegis-agent.tailnet.ts.net:7480`. An `https` URL with the agent's full `MagicDNS` name is required, since the agent serves TLS with its certificate (`http` is refused at start, except for a loopback host). A URL with credentials is refused. A host of the repository without an entry is never told to reconcile. The name of a host is also the name its agent's node has on the tailnet, or `<host>-aegis-agent`, the name `aegis install` gives it (the first label of its MagicDNS name): the controller serves the routes of an agent only to a tagged node whose name is a host listed here in one of those forms ([Which host a caller is](#which-host-a-caller-is)). |
| `AEGIS_TAILSCALE_SOCKET` | no | Absolute path of the socket of `tailscaled` ([the socket](#the-tailscaled-socket)). Default `/var/run/tailscale/tailscaled.sock`. |
| `AEGIS_LOG`, `AEGIS_LOG_FORMAT` | no | The log level (default `info`) and format (`human` or `json`), see [logging.md](logging.md). |

Git authenticates with what it inherits from the controller's environment: a deploy key through the SSH agent or `~/.ssh/config` (`aegis install --ssh-key-dir` mounts a key directory as the `.ssh` of `HOME`, see [install.md](install.md)), or a git credential helper. Aegis never reads, stores or logs a token for this read path. Only the `https`, `ssh` and `file` transports are allowed. Write access is not needed to follow the repository; it is only needed to put newer images into pull requests ([below](#committing-image-bumps)).

## Committing image bumps

With `AEGIS_PUSH_URL`, `AEGIS_PUSH_WORKDIR` and `AEGIS_GITHUB_TOKEN_FILE` set, the controller does more than detect after each look at the registries ([updates.md](updates.md#committing-a-bump)): for each stack that has a newer image it commits the rewritten `compose.yaml` to the branch `aegis/bump/<host>/<stack>` of the write remote with `git push --force` (from the scratch clone `AEGIS_PUSH_WORKDIR`, which is not the checkout it follows) and opens or updates a pull request through the GitHub API, which `[updates] commit = "merge"` also asks to merge itself. The read key and the write credentials are separate on purpose: scope the deploy key and the token to this repository alone, and protect the followed branch, because anything that reaches it is deployed. Without the three variables the controller never writes. Setting only some of them, a URL that is not on github.com, or an unreadable or empty token file stops the controller from starting.

## What it does

Every poll interval, or as soon as a signed webhook asks ([webhooks.md](webhooks.md)), the controller fetches the branch and loads the newest commit:

- A commit that loads becomes the target, even if some stacks in it are rejected: the rejected stacks are listed in the status, and the agents skip them and report them `invalid`.
- A commit whose tree cannot be read at all (the `hosts/` or `aegis/` directory is unreadable) is reported as `invalid` in the status, and the last good commit stays the target.
- A failed fetch is reported as `fetch_error` and changes nothing: the target and the running stacks stay as they are.

Every host with an agent that has not reported the target commit is told to converge with `POST /v1/reconciliations`, and told again every poll until it reports. A call to one agent runs on its own, so a slow deploy delays neither the other hosts nor the next poll. While a call is still running (it may take up to ten minutes), the host is not told about a newer commit.

Every poll also asks each agent that has confirmed the target for `GET /v1/health`. An agent that does not answer is no longer `confirmed`: the status says `failing: <reason>` and `aegis status` exits `1`. The host is told the target again on every poll until it answers, which confirms it again. A probe never waits for another host, and a host with a call still running is not probed. Hosts run in parallel with no cap, and the controller never has two calls to one host at the same time.

## Enrolling and removing hosts

The hosts of a fleet are the directories under `hosts/` and the agents of `AEGIS_AGENTS`; a change to `AEGIS_AGENTS` needs a restart of the controller.

- **Add a host.** Create `hosts/<host>/` with its stacks, run `aegis install` on the host (see [install.md](install.md)) and add `<host>=<url>` to `AEGIS_AGENTS`. Until the entry exists the host is listed `unmapped` and never told to reconcile; the other hosts are not affected.
- **Remove a host.** Delete `hosts/<host>/` from the repository first: its agent, still listed in `AEGIS_AGENTS`, takes every stack down (`orphaned`, data kept, nothing purged, see [agent.md](agent.md)). Then remove its entry from `AEGIS_AGENTS` and uninstall the agent.

## Which host a caller is

An agent is the node it joined the tailnet as, and the controller binds each request to the host that node serves. It takes the first label of the caller's MagicDNS name (`jao-server` for `jao-server.tail1234.ts.net`) from the `whois` answer of `tailscaled`, and the node is the agent of a host when that label is the host's name or `<host>-aegis-agent` (the name `aegis install` gives the node) and the host is listed in `AEGIS_AGENTS`. Tailscale keeps node names unique while the node exists, so another node cannot take the name, but a node can rename itself with `tailscale set --hostname`: the binding is only as strong as the tailnet's control of who may join with `tag:aegis-agent`. A node tagged `tag:aegis-agent` that is the agent of no host of `AEGIS_AGENTS` gets `403` on every route bound to a host: `PUT /v1/hosts/{host}/status`, `GET /v1/fleet`, `POST /v1/enrollments` and `DELETE /v1/nodes/{hostname}`. `GET /v1/health` and the operator routes are not bound to a host.

## `/v1/fleet` and `/v1/hosts/{host}/status`

`PUT /v1/hosts/{host}/status` is callable only by a node tagged `tag:aegis-agent` (see [tailscale-acl.md](tailscale-acl.md)) that is the agent of a host, and `GET /v1/fleet` by such a node or by an operator. An agent reports for its own host alone and reads only its own host; an operator reads the whole fleet.

`PUT /v1/hosts/{host}/status` replaces the status report of one host with the report of its agent (see [agent.md](agent.md)); agents send it after each reconcile. It answers `204`, `403` when the path names a host other than the caller's, and `400` when the commit in the body is malformed or the body names another host than the path. The body is limited to 1 MiB.

The report confirms the host only when it is for the target commit. The statuses are in the [OpenAPI document](openapi/controller-v1.json).

`GET /v1/fleet` answers the commit the hosts should be at and what each host reported. Absent values are `null`:

```json
{
  "target": {"commit": "3fe0623", "rejected": [{"directory": "hosts/jao-server/broken", "state": "invalid", "details": ["..."]}]},
  "invalid": null,
  "fetch_error": null,
  "refusals": [{"host": "jao-server", "stack": "vault", "reason": "rate_limited", "times": {"count": 2, "seconds_ago": 40}}],
  "hosts": [
    {"host": "jao-server", "agent": "mapped", "confirmation": "confirmed", "report": {"host": "jao-server", "commit": "3fe0623", "stacks": []}}
  ]
}
```

- `target` is the last good commit with its rejected stacks. It stays in force while `invalid` names a newer commit that cannot be read, or `fetch_error` says why the remote cannot be reached.
- `agent` is `mapped` or `unmapped` (the repository declares the host, but `AEGIS_AGENTS` has no address for it).
- `confirmation` is `"confirmed"` (the host reported the target commit), `"pending"`, or `{"failing": "<reason>"}` (the last call to its agent failed).
- `report` is the last report of the host, for any commit.
- `drift` lists what differs from git, see [Event history and drift](#event-history-and-drift); `events` lists the newest recorded events, newest first within each host. A status without either field (from an older controller) reads as having none.
- `refusals` lists the requests for a node the controller refused, one entry per host, stack and `reason` with how many times (`count`) and how long ago the last one was (`seconds_ago`), at most 10 per host and 50 in all, forgotten when the controller restarts. `stack` is `null` for `not_purged`, and for a request that named a stack the host does not have. A `reason` is `rate_limited` (too many keys, Aegis's own limit and not Tailscale's, see [exposure.md](exposure.md)), `not_placed` (the desired state does not place that stack, or a node of that hostname, on the host), `wrong_tags` (the tags are not the node's effective tags: its own `tags`, else the stack's) or `not_purged` (a node delete the desired state does not allow: no purged stack of the host declares a node of that hostname, or another stack, a reserved `aegis/` stack or a rejected stack still holds the name). A status without the field (from an older controller) reads as having none.
- `pending_approvals` lists the nodes of the repository that advertise subnet routes (`routes`) or an exit node (`exit_node`) the tailnet has not approved (`host`, `stack`, `node`, `kind`); `approvals_unread` says why the tailnet could not be read (`null` otherwise). The controller reads them from the Tailscale API with its OAuth client when `GET /v1/fleet` is served and after each look at the repository, reuses a reading for a minute and logs a `warn` event when a node starts to wait ([tailscale-acl.md](tailscale-acl.md#exit-nodes-and-subnet-routes)). An agent sees only its own host's. A status without either field (from an older controller) reads as having none.
- `served` lists the web pages the stacks serve, for the dashboard's links: one entry for each route of each node of an active stack the target commit declares and does not reject, with `host`, `stack` (its directory), `node` (the declared hostname), `service`, `path` and `url` (`https://<node>.<tailnet><path>`). A node without `routes` has no entry. The tailnet name is the one the diff route reads from the Tailscale API; the controller tries to learn it at each look at git, so `served` is empty while it is unknown, and `GET /v1/fleet` makes no call for it. A device Tailscale renamed on a hostname collision is not followed. Only an operator gets entries, and a status without the field (from an older controller) reads as having none.

`GET /v1/fleet?events=<n>` sets how many recent events each host lists (default `5`, at most `100`, `0` for none).

`GET /v1/events` pages the whole event history, for an operator (an agent is refused with `403` `not_admitted`). It answers `{"events": [...], "next_cursor": "<cursor>" | null}`: the events are the ones of `events` above, newest first across every host, and `next_cursor` is `null` on the last page. Pass it as `?cursor=` to read the next page; a cursor stays valid while new events arrive and old ones are pruned, and it is opaque. The query takes:

| Parameter | Meaning |
|-----------|---------|
| `limit` | How many events a page holds, `1` to `200` (default `50`). |
| `cursor` | The `next_cursor` of the page before. |
| `host` | Keep the events of this host. A host with no events (or an unknown one) gives an empty page. |
| `result` | Keep the events with this result: `running`, `failed`, `invalid`, `orphaned`, `purged` or `unanswered`. |

`host` and `result` combine. A `limit` out of range, a `cursor` the route did not give, a `host` that is no host name, a `result` that is no result and a parameter the route does not take are each `400` `malformed_request`. A history that cannot be read answers an empty last page and is logged, as in `GET /v1/fleet`.

An agent reads a smaller `GET /v1/fleet`: the target with only the rejected stacks of its own host, its own host and its own refusals. It never sees `invalid` or `fetch_error` (they are `null`), the other hosts or their refusals.

## Event history and drift

The controller records what the agents did. Every reconcile of a whole host that an agent answers adds one event per stack of its report (host, stack directory, commit, result, when, and how long the agent's reconcile took in milliseconds, `took_ms`, which an older agent does not send), and every call that gave no report (the agent unreachable, timed out or answered wrongly) adds one `unanswered` event with no stack or commit. A `result` is `running`, `failed`, `invalid`, `orphaned`, `purged` or `unanswered`; the reason of a failure is not recorded, because the agent's text can carry anything. A reconcile of one stack and a skipped call (no agent, or a call still running) record nothing.

```json
"events": [{"host": "jao-server", "commit": "3fe0623", "stack": "hosts/jao-server/web", "result": "failed", "seconds_ago": 40, "took_ms": 5200}]
```

The history is a `SQLite` database: `events.db` in `AEGIS_STATE_DIR`, or memory when it is unset (lost when the controller restarts, nothing else is). Each host keeps its newest 1000 events, and older ones are deleted as new ones come in. It is the only state the controller keeps: the view of the fleet stays derived from git and the agents' reports, so there is nothing to back up for recovery. A history that cannot be opened stops the controller at start when `AEGIS_STATE_DIR` is set; one that fails later is logged and shows no events.

`drift` is derived from the last report of each host, so it also tells what the controller knows and no more: a host whose last report is for another commit than the target is `behind`, and a stack of a host that reports the target commit but is `failed` or `invalid` is `not_running`. The stacks the target rejects are listed on their own and are not drift. A stack the agent's [drift probe](agent.md#drift-probe) found different from what the commit declares (a service `missing`, `stopped`, `extra` or `changed`) is `diverged`, with the `services` that differ; the probe runs between reconciles, so a change made to Docker by hand shows within `AEGIS_DRIFT_INTERVAL` (a minute by default), and a host whose agent is older than 0.4.0 or has the probe off shows it only when the next reconcile reports it. `aegis status` lists drift as a finding and the events as information ([cli.md](cli.md#aegis-status)).

```json
"drift": [
  {"host": "jao-server", "stack": "hosts/jao-server/web", "reason": "not_running"},
  {"host": "jao-server", "stack": "hosts/jao-server/vault", "reason": "tags_not_allowed", "node": "vaultwarden", "declared": ["tag:web", "tag:vault"], "actual": ["tag:web"]},
  {"host": "jao-server", "stack": "hosts/jao-server/db", "reason": "diverged", "services": [{"service": "redis", "kind": "stopped"}]}
]
```

Tags are the one drift the controller reads from the tailnet itself ([retagging](exposure.md#retagging)). After each look at git it sets the tags of the devices that differ, and lists a node it left as they were, with its `node` hostname, the `declared` tags of git and the `actual` tags of the device (the other reasons leave these three out): `tags_not_allowed` when the device or git has a tag outside `AEGIS_ENROLL_TAGS`, and `tags_not_applied` when Tailscale refused or could not be reached. `GET /v1/fleet` never writes. When the device list cannot be read, the entries of the last pass that could read it stay. The controller logs an `info` event when it sets a node's tags, a `warn` event when a node starts to be left with other tags, and a `warn` event when the device list cannot be read (again only when the cause changes) ([logging.md](logging.md#events)). An agent sees only its own host's entries.

**Upgrading to 0.5.0.** The two tag reasons are new values of a closed enum: an `aegis` older than 0.5.0 cannot read a status that holds one. Upgrade `aegis` before, or together with, the controller. The agents do not read `GET /v1/fleet`, so their order does not matter for this, and the dashboard ships with the controller.

## `GET /v1/fleet/changes`

The stream the dashboard follows: `text/event-stream` (server-sent events), for an operator (an agent is refused with `403` `not_admitted`, and a foreign `Origin` with `403` `foreign_origin`, see [Browser requests](#browser-requests)). Each event's data is one JSON message with a `kind`. It takes `?events=<n>` like `GET /v1/fleet`.

| `kind` | Holds | Sent |
|--------|-------|------|
| `snapshot` | `fleet`: the operator's answer of `GET /v1/fleet` | first, on every connection, and when the target or what is wrong with it changes |
| `host` | `status` and `drift` of one host | its report, confirmation, failure or tag drift changes |
| `events` | `host` and its newest `events` | an event of that host is stored |
| `refusals` | `refusals` | a request is refused |
| `approvals` | `pending_approvals`, `approvals_unread` | the reading of the tailnet's approvals changes |
| `served` | `served` | the tailnet's name is learned |

Every message after the snapshot replaces one part of the fleet with the controller's current value. At most one batch goes out a second: what changes in between folds together. A comment is sent every 15 s, so a reader can tell an idle stream from a broken one, and nothing else is sent while nothing changes: an age (`seconds_ago`) that grows is not a change. A reconnect starts with a new snapshot, so there are no sequence numbers. A change of approvals reaches the stream up to one poll interval plus a minute late, because the controller reads them after each look at the repository and reuses a reading for a minute. The controller serves HTTP/1.1, where a browser allows six connections to it, so the dashboard closes its stream while its tab is hidden.

## `GET /v1/updates`

`GET /v1/updates` is callable by an operator only. It answers what the last look at the registries found ([updates.md](updates.md)); before the first look (no commit has loaded yet, or the first look has not ended), `seconds_ago` is `null` and `services` is empty:

```json
{
  "seconds_ago": 120,
  "services": [
    {
      "site": { "host": "jao-server", "stack": "web", "service": "app" },
      "image": "nginx:1.27.0",
      "outcome": { "kind": "newer_tag", "detail": "1.28.0" }
    }
  ]
}
```

`kind` is `newer_tag`, `digest_changed`, `unpinned`, `up_to_date`, `manual`, `built`, `built_in`, `skipped` or `failed`; `detail` is the tag, the digest or the reason, and `null` when the kind has none. The services come in host, stack and service order.

`pins` lists the sidecar images ([updates.md](updates.md#what-the-controller-lists)), the fleet file first, then host and stack order, and is empty or absent from a controller that does not know them. `home` is `"fleet"` or `{"stack": {"host": "jao-server", "stack": "web"}}`, `sidecar` is `tailscale` or `caddy`, `policy` is `manual`, `patch`, `minor`, `major` or `range <range>`, and `outcome` is a service's, whose `detail` is the newest candidate. `built_in` is the image Aegis ships with, which no file pins: it is never checked and never bumpable:

```json
"pins": [
  {
    "site": { "home": "fleet", "sidecar": "tailscale" },
    "image": "tailscale/tailscale:v1.104.7",
    "policy": "minor",
    "outcome": { "kind": "newer_tag", "detail": "v1.105.0" }
  },
  {
    "site": { "home": "fleet", "sidecar": "caddy" },
    "image": "caddy:2.11.9",
    "policy": "manual",
    "outcome": { "kind": "built_in", "detail": null }
  }
]
``` The result lives in the controller's memory and is replaced by each look.

## `POST /v1/syncs` and `POST /v1/hosts/{host}/syncs`

Callable only by an operator ([cli.md](cli.md)); an agent gets `403`. A sync fetches the repository now, tells the agent of each host to converge to the newest commit whether or not the host already confirmed it, and answers when they have all answered. The first route syncs every host that has an agent, the second one host. The body is a JSON object that may name one stack, which limits the reconcile to that stack:

```sh
curl -X POST -H 'content-type: application/json' -d '{"stack":"web"}' \
  https://ctl.tailnet.ts.net:7480/v1/hosts/jao-server/syncs
```

```json
{"hosts": [{"host": "jao-server", "report": {"host": "jao-server", "commit": "3fe0623", "stacks": []}, "failure": null}]}
```

A host that could not be synced has `"report": null` and a `failure` (the agent is unreachable, answered an error, or is already reconciling). A whole-host sync is recorded like a poll reconcile and confirms the host; a sync of one stack is not, because its report covers one stack.

The statuses are in the [OpenAPI document](openapi/controller-v1.json): `404` when the host has no entry in `AEGIS_AGENTS` (`/v1/hosts/{host}/syncs` only), `409` before a commit has loaded or when the newest commit cannot be read, `502` when the repository cannot be fetched.

## `GET /v1/hosts/{host}/stacks/{stack}/diff`

Callable only by an operator; an agent gets `403`. It answers, for one stack of one host, what the target commit declares against what the host last reported, from the controller's own view: nothing is asked of the agent, so it is as fresh as the last reconcile (`POST /v1/hosts/{host}/syncs` first for a current answer). It is the same comparison as `aegis diff` ([cli.md](cli.md#aegis-diff-path)) with the compose texts added.

| Member | What it holds |
|--------|---------------|
| `commits` | `target` (the commit every host should be at) and `reported` (the commit the host last reported, `null` before its first report) |
| `difference` | `kind`: `same`, `not_deployed`, `purge_pending`, `unexpected` (the host reports another state, in `reported`), `undeclared` (on the host, not in the target), `rejected` (the target rejected the stack, `details` say why) or `no_report`; and the `details` lines of the agent |
| `contents.composes` | `desired` (the `compose.yaml` of the target) and `running` (the `compose.yaml` of the commit the host last reported, read from the controller's git store: what git says the host applied, not what Docker holds). Each is `{"text": ..., "missing": ...}`: the text, or why there is none |
| `contents.overrides` | `tailnet`, its `source` (`tailscale` or `placeholder`), and a `nodes` list: per tailnet node of an active stack, the override `compose` Aegis renders and its `caddyfile` |

**What is never in the answer.** Every value of an `environment` entry (map and list form) and of a `build.args` entry in a compose text is replaced by `<redacted>`, except a bare reference to a variable (`${NAME}`, `$NAME`); the text is written out again from the parsed YAML, so comments and layout are lost, and a file that is not YAML is not shown. The override carries the `${AEGIS_TS_AUTHKEY_<NODE>}` placeholder, never a minted key, and nothing is read from the host, so no decrypted value is ever in reach. The tailnet name is the real one when the controller can read it with its Tailscale credentials (`source` is `tailscale`); otherwise the override is rendered with the placeholder `tailnet.ts.net` and `source` is `placeholder`, and the route does not fail over it.

The statuses are in the [OpenAPI document](openapi/controller-v1.json): `200` for a stack the target declares, rejects or the host reported (an orphaned stack included), `404` with `no_such_host` or `no_such_stack`, `409` with `not_ready` before a commit has loaded.

## `GET /v1/hosts/{host}/markers` and `DELETE /v1/hosts/{host}/markers/{project}`

Callable only by an operator ([cli.md](cli.md#aegis-markers)). The controller carries the call to the agent of `{host}` and relays the answer, keeping nothing ([agent.md](agent.md#markers-api)). `GET` answers `200` with the commits the agent rolled back and will not try again, by project:

```json
{"markers": [{"project": "aegis-web", "commit": "3fe0623", "kind": "rollback", "cause": "unhealthy"}]}
```

`kind` is `rollback` or `handoff` and `cause` is `unhealthy`, `deploy_failed`, `restore_failed` or `unspecified`; neither holds error text. `DELETE` forgets the marker of `{project}` (an Aegis project name such as `aegis-web`) and answers `204`, so the agent tries its commit again at the next reconcile. Statuses: `400` for a name that is not a host or an Aegis project, `404` when the controller has no agent for the host (`no_such_host`) or the project has no marker (`no_such_marker`), `502` when the agent cannot be reached or fails (`agent_failed`); the full list is in the [OpenAPI document](openapi/controller-v1.json). `aegis status` reads the list of every host with an agent.

## Sidecar restarts

The controller shares the network namespace of its tailscale sidecar. It looks every 5 seconds for the `tailscale0` interface (once it has seen it) and exits when it is gone, so its restart policy starts it again on the sidecar's new namespace; see [install.md](install.md#limits).

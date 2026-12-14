# Running the controller

The controller polls the GitOps repository, loads and validates each new commit, tells every agent to converge to it, serves the status of the fleet and enrols the Tailscale sidecars of the nodes of stacks (`POST /v1/enrollments`, see [exposure.md](exposure.md)) and deletes the node of a purged stack (`DELETE /v1/nodes/{hostname}`, see [agent.md](agent.md)). One router serves `/v1/fleet`, `/v1/hosts/{host}/status`, `/v1/enrollments`, `/v1/nodes/{hostname}`, `/v1/updates` and the sync routes. Every route is behind the tag check that admits only `tag:aegis-agent` peers, and every agent route but `GET /v1/health` is bound to the host the caller serves ([Which host a caller is](#which-host-a-caller-is)), with two differences for operators (see `AEGIS_OPERATORS`): `GET /v1/fleet` and `GET /v1/health` also admit an operator, and `GET /v1/updates` and the sync routes admit operators only (an agent gets `403`). Its view of the fleet is derived, so a restart looks at the repository again and tells the agents again, and a reconcile is idempotent; the only thing it keeps on disk is the event history, and only when `AEGIS_STATE_DIR` is set.

## Routes

The API is resource-oriented: resources are plural nouns, no path has a verb, and the HTTP method states the action. Every route is also answered `403` to a caller its role does not admit, `503` when the whois lookup fails (and, for a route that reads the desired state, before a commit has loaded), and the framework's `415` or `422` for a body that is not the JSON the route takes.

| Route | Caller | Statuses |
|-------|--------|----------|
| `GET /v1/health` | agent, operator | `200` |
| `GET /v1/fleet` | agent (its own host), operator | `200` |
| `PUT /v1/hosts/{host}/status` | the agent of `{host}` | `204`, `400`, `403`, `413` |
| `POST /v1/enrollments` | agent | `200`, `400`, `403`, `429`, `502` |
| `DELETE /v1/nodes/{hostname}` | agent | `204`, `400`, `403`, `404`, `409`, `502` |
| `GET /v1/updates` | operator | `200` |
| `POST /v1/webhooks` | signed (the webhook listener only) | `200`, `202`, `400`, `401`, `413` |
| `POST /v1/syncs` | operator | `200`, `400`, `409`, `502` |
| `POST /v1/hosts/{host}/syncs` | operator | `200`, `400`, `404`, `409`, `502` |

The controller calls the agent's `POST /v1/reconciliations` ([agent.md](agent.md)).

## Configuration

| Variable | Required | Meaning |
|----------|----------|---------|
| `AEGIS_LISTEN` | yes | The socket address to serve on, normally the tailnet address, such as `100.64.0.7:7480`. |
| `AEGIS_REPO_URL` | yes | The repository to follow. A URL with credentials (`https://token@host/...`, or a password in any URL) is refused. |
| `AEGIS_STATE_DIR` | no | An absolute path, without `..`, for the controller's own state: the event history `events.db` (`SQLite`, see [Event history and drift](#event-history-and-drift)). It is created when missing, and the user the controller runs as must own it (a native unit gets `StateDirectory=aegis-controller`). Unset or empty keeps the history in memory, lost when the controller restarts. |
| `AEGIS_WORKDIR` | yes | An absolute path for the disposable checkout. It is rebuilt when missing or damaged (including a checkout a failed `git init` left half-made, because the marker is written before `git init`), and everything in it that the commit does not hold is deleted, so give it a directory of its own: a non-empty directory, or a git repository the controller did not create (it marks its own with `.git/aegis-managed`), is refused. Git refuses a repository whose top belongs to another user, so when the directory exists and another uid owns it (the root-owned `/var/lib/aegis/work` of the images), the controller uses its `repo` subdirectory instead; bootstrap sets `/var/lib/aegis/work/repo`. |
| `AEGIS_REPO_BRANCH` | no | The branch to follow. Default `main`. |
| `AEGIS_POLL_SECS` | no | Seconds between two looks at the repository. Default `60`, at least `5`. |
| `AEGIS_WEBHOOK_LISTEN` | with `AEGIS_WEBHOOK_SECRET` | The socket address of a second listener that serves only `POST /v1/webhooks` ([webhooks.md](webhooks.md)) and wakes the poll loop; set it with the secret, or neither. |
| `AEGIS_WEBHOOK_SECRET` (or `AEGIS_WEBHOOK_SECRET_FILE`) | with `AEGIS_WEBHOOK_LISTEN` | The shared secret of the HMAC-SHA256 signature of a webhook, in the variable or in the file its `_FILE` variable names; never both, never logged. |
| `AEGIS_UPDATE_CHECK_SECS` | no | Seconds between two looks at the registries for newer images ([updates.md](updates.md)). Default `21600` (six hours); `0` turns the look off; otherwise at least `60`. |
| `AEGIS_PUSH_URL` | no | A remote the controller may write, to put newer images into pull requests ([updates.md](updates.md#committing-a-bump)): a `github.com` repository (`git@github.com:owner/name.git` or `https://github.com/owner/name.git`), usually the same repository as `AEGIS_REPO_URL` with a deploy key that can write. Credentials in the URL are refused. Set it together with `AEGIS_PUSH_WORKDIR` and `AEGIS_GITHUB_TOKEN_FILE`, or none of them. |
| `AEGIS_PUSH_WORKDIR` | with `AEGIS_PUSH_URL` | An absolute path for the scratch clone the bump commits are made in, different from `AEGIS_WORKDIR`, for example `/var/lib/aegis/work/push` in the image. It is rebuilt when missing or damaged under the same rules as `AEGIS_WORKDIR`. |
| `AEGIS_GITHUB_TOKEN_FILE` | with `AEGIS_PUSH_URL` | An absolute path to a file that holds a GitHub token, read once at start: a fine-grained token limited to the repository of `AEGIS_PUSH_URL` with write access to contents and pull requests. It opens the pull requests and enables auto-merge; it is sent only over `https`, and is never logged or shown. |
| `AEGIS_TS_CLIENT_ID`, `AEGIS_TS_CLIENT_SECRET` (or `AEGIS_TS_CLIENT_ID_FILE`, `AEGIS_TS_CLIENT_SECRET_FILE`) | yes | The Tailscale OAuth client (each value either in its variable or in the file its `_FILE` variable names, such as a systemd credential, [systemd.md](systemd.md); never both) the controller mints sidecar keys with for `POST /v1/enrollments` ([exposure.md](exposure.md)). The controller does not start without them. |
| `AEGIS_ENROLL_TAGS` | yes | Comma-separated ACL tags a stack's node may carry, such as `tag:app` ([exposure.md](exposure.md)). The controller does not start without it. |
| `AEGIS_OPERATORS` | no | Comma-separated Tailscale logins, such as `ada@example.com`, of the people who may use `aegis status`, `diff` and `sync` ([cli.md](cli.md)). Only an untagged node owned by one of them is an operator; unset or empty admits nobody. Logins must be printable ASCII without spaces or commas (otherwise the controller does not start) and compare without regard to ASCII case. |
| `AEGIS_MINT_PER_STACK`, `AEGIS_MINT_PER_HOST`, `AEGIS_MINT_TOTAL` | no | How many sidecar keys the controller mints in the window, for one stack of one host (per node: the limit is multiplied by the number of nodes the stack declares), for one host and in total. Defaults `3`, `20` and `50`; a whole number of at least `1` ([exposure.md](exposure.md)). |
| `AEGIS_MINT_WINDOW_SECS` | no | The window the three limits count in, in seconds. Default `3600`, at least `60`. |
| `AEGIS_AGENTS` | no | The agents, as comma-separated `host=url` pairs such as `jao-server=http://100.64.0.7:7480`. A URL with credentials is refused. A host of the repository without an entry is never told to reconcile. The name of a host is also the name its agent's node has on the tailnet, or `<host>-aegis-agent`, the name `aegis install` gives it (the first label of its MagicDNS name): the controller serves the routes of an agent only to a tagged node whose name is a host listed here in one of those forms ([Which host a caller is](#which-host-a-caller-is)). |
| `AEGIS_LOG`, `AEGIS_LOG_FORMAT` | no | The log level (default `info`) and format (`human` or `json`), see [logging.md](logging.md). |

Git authenticates with what it inherits from the controller's environment: a deploy key through the SSH agent or `~/.ssh/config` (`aegis install --ssh-key-dir` mounts a key directory as the `.ssh` of `HOME`, see [bootstrap.md](bootstrap.md)), or a git credential helper. Aegis never reads, stores or logs a token for this read path. Only the `https`, `ssh` and `file` transports are allowed. Write access is not needed to follow the repository; it is only needed to put newer images into pull requests ([below](#committing-image-bumps)).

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

- **Add a host.** Create `hosts/<host>/` with its stacks, run `aegis install` on the host (see [bootstrap.md](bootstrap.md)) and add `<host>=<url>` to `AEGIS_AGENTS`. Until the entry exists the host is listed `unmapped` and never told to reconcile; the other hosts are not affected.
- **Remove a host.** Delete `hosts/<host>/` from the repository first: its agent, still listed in `AEGIS_AGENTS`, takes every stack down (`orphaned`, data kept, nothing purged, see [agent.md](agent.md)). Then remove its entry from `AEGIS_AGENTS` and uninstall the agent.

## Which host a caller is

An agent is the node it joined the tailnet as, and the controller binds each request to the host that node serves. It takes the first label of the caller's MagicDNS name (`jao-server` for `jao-server.tail1234.ts.net`) from the `tailscale whois` reply, and the node is the agent of a host when that label is the host's name or `<host>-aegis-agent` (the name `aegis install` gives the node) and the host is listed in `AEGIS_AGENTS`. Tailscale keeps node names unique while the node exists, so another node cannot take the name, but a node can rename itself with `tailscale set --hostname`: the binding is only as strong as the tailnet's control of who may join with `tag:aegis-agent`. A node tagged `tag:aegis-agent` that is the agent of no host of `AEGIS_AGENTS` gets `403` on every route bound to a host: `PUT /v1/hosts/{host}/status`, `GET /v1/fleet`, `POST /v1/enrollments` and `DELETE /v1/nodes/{hostname}`. `GET /v1/health` and the operator routes are not bound to a host.

## `/v1/fleet` and `/v1/hosts/{host}/status`

`PUT /v1/hosts/{host}/status` is callable only by a node tagged `tag:aegis-agent` (see [tailscale-acl.md](tailscale-acl.md)) that is the agent of a host, and `GET /v1/fleet` by such a node or by an operator. An agent reports for its own host alone and reads only its own host; an operator reads the whole fleet.

`PUT /v1/hosts/{host}/status` replaces the status report of one host with the report of its agent (see [agent.md](agent.md)); agents send it after each reconcile. It answers `204`, `403` when the path names a host other than the caller's, and `400` when the commit in the body is malformed or the body names another host than the path. The body is limited to 1 MiB.

| Status | Meaning |
|--------|---------|
| `204` | The report was kept. It confirms the host only when it is for the target commit. |
| `400` | The commit in the body is malformed, or the body names another host than the path. |
| `403` | The caller is not tagged `tag:aegis-agent`, is no agent of a host of `AEGIS_AGENTS`, or the path names another host than the caller's. |
| `413` | The body is larger than 1 MiB. |
| `503` | The whois lookup failed. |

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
- `refusals` lists the requests for a node the controller refused, one entry per host, stack and `reason` with how many times (`count`) and how long ago the last one was (`seconds_ago`), at most 10 per host and 50 in all, forgotten when the controller restarts. `stack` is `null` for `not_purged`, and for a request that named a stack the host does not have. A `reason` is `rate_limited` (too many keys, see [exposure.md](exposure.md)), `not_placed` (the desired state does not place that stack, or a node of that hostname, on the host), `wrong_tags` (the tags are not the node's effective tags: its own `tags`, else the stack's) or `not_purged` (a node delete the desired state does not allow: no purged stack of the host declares a node of that hostname, or another stack, a reserved `aegis/` stack or a rejected stack still holds the name). A status without the field (from an older controller) reads as having none.
- `pending_approvals` lists the nodes of the repository that advertise subnet routes (`routes`) or an exit node (`exit_node`) the tailnet has not approved (`host`, `stack`, `node`, `kind`); `approvals_unread` says why the tailnet could not be read (`null` otherwise). The controller reads them from the Tailscale API with its OAuth client when `GET /v1/fleet` is served, reuses a reading for a minute and logs a `warn` event when a node starts to wait ([tailscale-acl.md](tailscale-acl.md#exit-nodes-and-subnet-routes)). An agent sees only its own host's. A status without either field (from an older controller) reads as having none.

`GET /v1/fleet?events=<n>` sets how many recent events each host lists (default `5`, at most `100`, `0` for none).

An agent reads a smaller `GET /v1/fleet`: the target with only the rejected stacks of its own host, its own host and its own refusals. It never sees `invalid` or `fetch_error` (they are `null`), the other hosts or their refusals.

## Event history and drift

The controller records what the agents did. Every reconcile of a whole host that an agent answers adds one event per stack of its report (host, stack directory, commit, result, when, and how long the agent's reconcile took in milliseconds, `took_ms`, which an older agent does not send), and every call that gave no report (the agent unreachable, timed out or answered wrongly) adds one `unanswered` event with no stack or commit. A `result` is `running`, `failed`, `invalid`, `orphaned`, `purged` or `unanswered`; the reason of a failure is not recorded, because the agent's text can carry anything. A reconcile of one stack and a skipped call (no agent, or a call still running) record nothing.

```json
"events": [{"host": "jao-server", "commit": "3fe0623", "stack": "hosts/jao-server/web", "result": "failed", "seconds_ago": 40, "took_ms": 5200}]
```

The history is a `SQLite` database: `events.db` in `AEGIS_STATE_DIR`, or memory when it is unset (lost when the controller restarts, nothing else is). Each host keeps its newest 1000 events, and older ones are deleted as new ones come in. It is the only state the controller keeps: the view of the fleet stays derived from git and the agents' reports, so there is nothing to back up for recovery. A history that cannot be opened stops the controller at start when `AEGIS_STATE_DIR` is set; one that fails later is logged and shows no events.

`drift` is derived from the last report of each host, so it also tells what the controller knows and no more: a host whose last report is for another commit than the target is `behind`, and a stack of a host that reports the target commit but is `failed` or `invalid` is `not_running`. The stacks the target rejects are listed on their own and are not drift. A change made to Docker by hand shows up only when the next reconcile reports it. `aegis status` lists drift as a finding and the events as information ([cli.md](cli.md#aegis-status)).

```json
"drift": [{"host": "jao-server", "stack": "hosts/jao-server/web", "reason": "not_running"}]
```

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
  http://100.64.0.2:7480/v1/hosts/jao-server/syncs
```

```json
{"hosts": [{"host": "jao-server", "report": {"host": "jao-server", "commit": "3fe0623", "stacks": []}, "failure": null}]}
```

A host that could not be synced has `"report": null` and a `failure` (the agent is unreachable, answered an error, or is already reconciling). A whole-host sync is recorded like a poll reconcile and confirms the host; a sync of one stack is not, because its report covers one stack.

| Status | Meaning |
|--------|---------|
| `200` | The syncs ran; each host's result is in the body. |
| `400` | The host or the stack name is malformed. |
| `403` | The caller is not an operator. |
| `404` | The host has no entry in `AEGIS_AGENTS` (`/v1/hosts/{host}/syncs` only). |
| `409` | No commit has loaded yet, or the newest commit cannot be read. |
| `502` | The repository cannot be fetched. |
| `503` | The whois lookup failed. |

## Sidecar restarts

The controller shares the network namespace of its tailscale sidecar. It looks every 5 seconds for the `tailscale0` interface (once it has seen it) and exits when it is gone, so its restart policy starts it again on the sidecar's new namespace; see [bootstrap.md](bootstrap.md#limits).

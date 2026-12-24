# Tailscale ACL for the controller-agent API

The controller and the agents talk over the tailnet, and the tailnet is the perimeter. Every request is checked twice: the ACL below decides which nodes can reach each other at all, and each server then resolves the caller with the `whois` of the `tailscaled` local API and accepts it only when it carries the expected tag.

| Server | Accepts requests from | Listens on |
|--------|-----------------------|------------|
| Agent | nodes tagged `tag:aegis-controller` | `AEGIS_LISTEN` |
| Controller | nodes tagged `tag:aegis-agent` for every route except the sync routes, each but `GET /v1/health` bound to the host the node serves (its node name must be `<host>` or `<host>-aegis-agent` for a host of `AEGIS_AGENTS`, see [controller.md](controller.md)); an operator's untagged node for `GET /v1/fleet` and `GET /v1/health`; operators alone for the sync routes | `AEGIS_LISTEN` |

An untagged node, a node with another tag (including an agent calling another agent), an address that is not a tailnet node, or a failed whois lookup is refused, except an operator's untagged node on the controller routes open to operators (see Operators). The first three get `403`; a failed lookup gets `503`. The API is served under `/v1`.

## Operators

A person who runs `aegis status`, `diff` or `sync` ([cli.md](cli.md)) does it from a personal device, which stays untagged: tagging it would turn it into a shared device. The controller instead resolves the caller's login (`UserProfile.LoginName` of the `whois` answer) and accepts an untagged node whose owner is listed in the controller's `AEGIS_OPERATORS`. A tagged node never counts as an operator, whatever login it reports. Operators reach only `GET /v1/fleet`, `GET /v1/health` and the sync routes; every other route stays for `tag:aegis-agent`, and the sync routes are for operators alone (an agent gets `403`). Logins are ASCII and compare without regard to case. Without `AEGIS_OPERATORS` no operator is admitted.

The ACL has to let the device reach the controller as well. Add a rule for the operators' own devices to the snippet below, for example `{"action": "accept", "src": ["ada@example.com"], "dst": ["tag:aegis-controller:7480"]}`.

## Policy snippet

Add this to the tailnet policy file (Access controls in the admin console). The ACL only restricts when no broader rule matches, so remove or narrow any allow-all rule such as `{"src": ["*"], "dst": ["*:*"]}`. Adjust the port to the one you set in `AEGIS_LISTEN`; `7480` is only an example.

```json
{
  "tagOwners": {
    "tag:aegis-controller": ["autogroup:admin", "tag:aegis-controller"],
    "tag:aegis-agent": ["autogroup:admin", "tag:aegis-controller"]
  },
  "acls": [
    {
      "action": "accept",
      "src": ["tag:aegis-controller"],
      "dst": ["tag:aegis-agent:7480"]
    },
    {
      "action": "accept",
      "src": ["tag:aegis-agent"],
      "dst": ["tag:aegis-controller:7480"]
    }
  ]
}
```

Nodes get their tag from the auth key they join with. `aegis install` ([docs/install.md](install.md)) mints those keys, so create its OAuth client with the `auth_keys` (write) scope and select both `tag:aegis-controller` and `tag:aegis-agent` as its tags (with `--with-controller`, also the `devices:core` scope). For a node you join by hand, use `tailscale up --advertise-tags=tag:aegis-agent`. In the containers bootstrap installs, each daemon shares its Tailscale sidecar's network and listens on `0.0.0.0:7480`. With kernel networking that port is also reachable on the Docker network of the stack, so what refuses a caller that is not a tagged tailnet node is the whois check above, not the listen address.

## HTTPS certificates

The controller and the agents serve their API over TLS with the node's `ts.net` certificate ([controller.md](controller.md#https)), so **HTTPS Certificates** must be turned on for the tailnet: the DNS page of the Tailscale admin console. With it off, a node that holds no certificate yet does not start, and its service restarts until it is turned on. The last line it writes to stderr is:

```text
Error: cannot serve over TLS: tailscaled cannot get the certificate: HTTPS certificates are not enabled for the tailnet: turn on HTTPS Certificates on the DNS page of the Tailscale admin console, see docs/tailscale-acl.md
```

## Who owns the tags

Tailscale lets an OAuth client mint a key for the tags selected on it and for every tag whose `tagOwners` lists a tag the client holds (see [OAuth clients](https://tailscale.com/docs/features/oauth-clients), "tag ownership"). `autogroup:admin` lets a person own a tag; it does not let the OAuth client mint it. That is why the snippet lists `tag:aegis-controller` as an owner of both role tags. On a live tailnet, with only `autogroup:admin` as owner, minting the role tags failed with `400` `requested tags [tag:aegis-controller] are invalid or not permitted`, and it worked once `tag:aegis-controller` owned both. Keep `autogroup:admin` beside it so an admin can still tag a node by hand.

The same rule covers the stack tags of `AEGIS_ENROLL_TAGS` (for example `tag:container`, [exposure.md](exposure.md)). Each needs a `tagOwners` entry and must be either selected on the OAuth client or owned by `tag:aegis-controller`. Prefer ownership, so the client keeps only the two role tags and a new stack tag needs only a policy edit. Whoever holds the OAuth client or the controller node can then mint or advertise those tags whatever `AEGIS_ENROLL_TAGS` says (it limits only what the controller accepts), so let `tag:aegis-controller` own only stack tags that carry no privileged grant, and never let a stack tag own a role tag:

```json
"tag:container": ["autogroup:admin", "tag:aegis-controller"]
```

Tailscale does not state in its documentation whether a tag must own itself to be minted when it is selected on the client; the self-ownership above is what was verified.

The controller also sets the tags of a node's device when they differ from git ([retagging](exposure.md#retagging)), with the `devices:core` scope. The same ownership rule applies: a tag the client does not own leaves the node `tags_not_applied` on every look, until the policy gives it an owner.

## Exit nodes and subnet routes

A tailnet node of a stack that sets `exit_node = true` or `advertise_routes` ([exposure.md](exposure.md#exit-nodes-and-subnet-routes)) only asks the tailnet to use it: Tailscale routes traffic through it after the policy or an admin approves what it advertises. Approve it automatically with `autoApprovers` for the node's tags, for a node tagged `tag:proxy` that advertises `192.168.1.0/24` and is an exit node:

```json
"autoApprovers": {
  "exitNode": ["tag:proxy"],
  "routes": {
    "192.168.1.0/24": ["tag:proxy"]
  }
}
```

The tag that approves must be one of the node's effective tags. Without `autoApprovers`, approve the exit node and each route by hand in the admin console (Machines, then Edit route settings); until then the node shows the advertised routes as pending and carries no traffic. Aegis does not read the tailnet policy, but it reports a pending approval: the controller reads each device's advertised and approved routes from the Tailscale API with its OAuth client (the `devices:core` scope, at most once a minute) and `aegis status` lists every node of the repository whose advertised routes or exit node are not approved yet (`approval gate (hosts/box/vpn on box): the exit node wait for the tailnet to approve them`), which makes `status` exit `1`; the controller also logs a `warn` event when a node starts to wait. A node with no device yet, or whose device is ambiguous, is not reported, and a node that has not advertised yet (the stack was just redeployed) is not reported either. When the API cannot be read, `status` says `approvals unknown` and keeps going. Tailscale also needs an ACL rule that lets clients reach what the route covers, for example `{"action": "accept", "src": ["autogroup:member"], "dst": ["192.168.1.0/24:*"]}`, and a client that uses the exit node needs `autogroup:internet` as the destination. An approver of routes can steer traffic for those networks, so let only tags you trust advertise a network.

## Running a server

Both binaries read `AEGIS_LISTEN` and fail at start-up when it is missing or is not a socket address. The agent needs more variables, listed in [agent.md](agent.md), and the controller needs the repository, work directory and Tailscale variables listed in [controller.md](controller.md) (it fails at start-up without them):

```sh
AEGIS_LISTEN=100.64.0.7:7480 aegis-agent
```

Bind to the node's tailnet address, not `0.0.0.0` (the containers `aegis install` installs are the exception described above; whois still guards them); nothing checks the address, so a wildcard or LAN address exposes the plain-HTTP port beyond the tailnet. The transport is plain HTTP inside the WireGuard tunnel, and a peer outside the tailnet is not a tailnet node, so whois finds no match and it gets `403`. Do not share an Aegis node with another tailnet. The Tailscale daemon must be running on the host; Aegis talks to its [socket](controller.md#the-tailscaled-socket) and needs no `tailscale` CLI.

## Troubleshooting a failed mint

When the controller cannot mint a sidecar key, `aegis sync` shows the cause in the failure text, the controller logs it at `warn` (`tailscale refused to mint a key`, with `host`, `stack`, `node` and `cause`), and the refusal carries one of these kinds. Tailscale's own answer is never shown or logged.

| Kind (`cause`) | What it means | What to do |
|----------------|---------------|------------|
| `tailnet_tag_denied` (`TagDenied`) | The OAuth client may not put the tag on a node. | In the ACL, make the tag's `tagOwners` entry name the owner the client uses (for example `tag:aegis-controller`), and check the tag is in `AEGIS_ENROLL_TAGS`. |
| `tailnet_scope_missing` (`ScopeMissing`) | Tailscale answered `403` for something other than a tag. | Give the OAuth client the `auth_keys` scope (and `devices:core` for node deletion, retagging and the approval read). |
| `tailnet_credentials_rejected` (`CredentialsRejected`) | The client id or secret is wrong, revoked or expired. | Create a new OAuth client and update `AEGIS_TS_CLIENT_ID` and `AEGIS_TS_CLIENT_SECRET`. |
| `tailnet_rate_limited` (`RateLimited`) | Tailscale's own limit. | Wait and retry. Aegis's own limit is `rate_limited` (`429`, `Retry-After`). |
| `tailnet_unavailable` (`Unavailable`) | Tailscale could not be reached or failed. | Check the controller's network and Tailscale's status, then retry. |
| `tailnet_failed` (`Other`) | A refusal that fits none of the above. | Check the controller's configuration; none of Tailscale's text is kept. |

A mint that Tailscale refuses does not use up the stack's allowance (`AEGIS_MINT_PER_STACK`), so the retry after the fix is not answered with `429`. The same kinds answer a failed node deletion, a failed read of the approved routes is logged with its cause and shown in `aegis status`, and a refused retag is logged with its cause (`tailscale did not set the tags`).

## Checking it

`GET /v1/health` answers `{"version":"v1","role":"agent"}` (or `controller`) to an allowed caller. Run the check from a node that carries the other side's tag (the controller node for an agent); an untagged machine gets `403` (on a controller, an operator's untagged node is answered too), and `503` means the whois lookup failed (the daemon or its socket is not reachable):

```sh
curl https://jao-server-aegis-agent.tailnet.ts.net:7480/v1/health
```

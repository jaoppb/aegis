# Exposing a stack on the tailnet

A stack gets one or more tailnet nodes from its `aegis.toml`. A node is a hostname with a tailscale sidecar, and it serves HTTPS routes (Caddy), raw TCP and UDP services, or both. The stack's `compose.yaml` describes only the app.

```toml
tags = ["tag:app"]

[nodes.vaultwarden]
routes = [{ service = "vaultwarden", port = 80 }]
```

serves `https://vaultwarden.<tailnet>.ts.net`, proxied to the `vaultwarden` service on port 80.

The dashboard links each running stack to the pages its nodes' `routes` serve, from the `served` list of `GET /v1/fleet` ([controller.md](controller.md#v1fleet-and-v1hostshoststatus)).

## The `nodes` table

Each key of `[nodes]` is a node's hostname, a DNS label (lower-case letters, digits and inner `-`), served at `<hostname>.<tailnet>.ts.net`. The hostname does not have to be a service name. A node has these optional keys, and at least one must be set (`via` alone counts):

| Key | Meaning |
|-----|---------|
| `routes` | HTTPS paths on the node, each proxied by Caddy to a service of the stack. |
| `join` | Services that join the node's network namespace, to serve raw TCP and UDP (NFS, SMB, DNS). |
| `exit_node` | `true` offers the node as a Tailscale exit node (default `false`); see [Exit nodes and subnet routes](#exit-nodes-and-subnet-routes). |
| `advertise_routes` | Networks the node advertises as subnet routes, such as `["192.168.1.0/24"]`. |
| `userspace` | `true` runs the sidecar with tailscale userspace networking: no TUN device and no `NET_ADMIN` (default `false`, kernel networking); see [Userspace networking](#userspace-networking). |
| `firewall` | The firewall backend `tailscaled` uses in a kernel sidecar: `"auto"` (default, it detects one), `"nftables"` or `"iptables"`; see [The firewall backend](#the-firewall-backend). Rejected with `userspace = true`. |
| `via` | A service of the stack, a VPN container, whose network namespace the node's sidecar joins, so the node's traffic leaves through the VPN; see [A node behind a VPN service](#a-node-behind-a-vpn-service). |

A route has these keys:

| Key | Default | Meaning |
|-----|---------|---------|
| `service` | required | The compose service to proxy to. |
| `port` | required | The port the service listens on. |
| `path` | `"/"` | The URL path prefix the route serves. |
| `strip_prefix` | `false` | Remove the prefix before proxying. |

`tags` at the top level is the default for every node of the stack. A node may set its own `tags`, which **replace** the stack's for that node and are never merged with them, so a stack can give a public web node and an internal admin node different ACL treatment:

```toml
tags = ["tag:app"]               # the default, used by `admin`

[nodes.web]
tags = ["tag:web"]               # replaces the default: `web` carries only tag:web
routes = [{ service = "web", port = 8080 }]

[nodes.admin]                    # no `tags`: carries tag:app
routes = [{ service = "admin", port = 9000 }]
```

An empty `tags = []` on a node is an error, not "inherit": remove the key to inherit. Two optional tables hold the rest of the file:

```toml
[lifecycle]
state = "purged"   # "active" (the default) or "purged", the tombstone

[updates]
policy = "manual"  # "manual" (the default), "patch", "minor" or "major"; see updates.md
# commit = "pr"    # "pr" (the default) or "merge": how a bump reaches git; see updates.md
```

A file may start with `version = 1`, the version of this format (only at the top level: inside a table it is an unknown key). The key is optional and a missing one means `1`; any other value (`0`, `2`, `"1"`) is an error that names the supported versions, so a later breaking change fails loudly on an older binary instead of being misread:

```toml
version = 1        # optional, absent means 1
tags = ["tag:app"]
```

An empty or missing file means no nodes, `state = "active"` and `policy = "manual"`; an empty `[lifecycle]` or `[updates]` table means the defaults. The `[updates]` keys (`policy`, `range`, `tag_pattern`, `commit` and the `[updates.services.<name>]` tables) are in [updates.md](updates.md), and the `[backup]` table in [backups.md](backups.md). Unknown keys are an error at any level, including inside a route, and are reported with their line. The keys of earlier builds are rejected with a hint that names the new one:

| Before | Now |
|--------|-----|
| `tailnet_tags = [...]` | `tags = [...]`; a stack with no node deletes it instead (see below) |
| `[nodes.<hostname>] services = [...]` | `[nodes.<hostname>] join = [...]` |
| `state = "..."` | `[lifecycle]` with the same `state` (`"active"` is the default, so it can be dropped) |
| `update = "manual"` | `[updates]` with `policy = "manual"` |

A stack that lists `tailnet_tags` but no node, such as one that only holds a tombstone or a placeholder, deletes the key instead of renaming it: `tags` without a node is rejected. The hints go away in v0.2.0. Old binaries reject the new keys and new binaries reject the old ones, so roll out the controller, then the agents, then rename the keys of every `aegis.toml` (tombstones too: an old-format file is an invalid stack, and an invalid stack blocks every purge's node delete).

### Several paths on one hostname

```toml
tags = ["tag:app"]

[nodes.monitoring]
routes = [
  { path = "/grafana", service = "grafana", port = 3000 },
  { path = "/prometheus", service = "prometheus", port = 9090, strip_prefix = true },
]
```

A `path` is a literal prefix that starts with `/`: `/grafana` serves `/grafana` and everything below it, but not `/grafanax`. It has no wildcard or regular expression, no trailing `/` (but `/` itself is allowed), no `//`, `.` or `..` segment and only letters, digits and `-_.~/`. Two routes of a node may not have the same path. The most specific prefix wins, so `/api/v2` is tried before `/api`. A route for `/` is the catch-all for every path no other route took; without one, those paths get `404`. By default the service sees the whole path (Grafana with `serve_from_sub_path` wants `/grafana/...`); with `strip_prefix = true` it sees the path without the prefix (Prometheus with `--web.route-prefix=/`). On the `/` route `strip_prefix` changes nothing.

### Several hostnames in one stack

```toml
tags = ["tag:app"]

[nodes.grafana]
routes = [{ service = "grafana", port = 3000 }]

[nodes.prometheus]
routes = [{ service = "prometheus", port = 9090 }]
```

Each node has its own sidecar, state volume, key and enrollment.

### Raw TCP and UDP: several services on one node

```toml
tags = ["tag:container", "tag:samba"]

[nodes.sharefile]
join = ["nfs", "timemachine"]
```

Every service listed in `join` is put in the node's network namespace with `network_mode: service:tailscale-<hostname>` and `depends_on` the sidecar. They share the node's tailnet address and are reachable on it at any TCP or UDP port they listen on, such as 2049 or 445. Aegis declares and opens no port: which peers may reach which ports is the tailnet ACL's decision. A service may be `privileged` or run kernel services such as nfsd in the shared namespace, as the allowlist already allows `privileged`. A node may have both `routes` and `join`.

### Exit nodes and subnet routes

```toml
tags = ["tag:container", "tag:proxy"]

[nodes.proxy]
exit_node = true
advertise_routes = ["192.168.1.0/24", "fd00:1::/64"]
```

`exit_node = true` makes the node's sidecar advertise `0.0.0.0/0` and `::/0` (`TS_EXTRA_ARGS: "--advertise-exit-node"`), and `advertise_routes` advertises each listed network (`TS_ROUTES`, comma-separated). A node that advertises is also given the `net.ipv4.ip_forward=1` and `net.ipv6.conf.all.forwarding=1` sysctls in its namespace, which the sidecar needs to forward packets between `tailscale0` and its other interfaces; a node that advertises nothing gets no sysctls. The sidecar runs kernel networking with a TUN device unless the node sets `userspace = true`. A node that only advertises, with no `routes` and no `join`, is valid: its sidecar runs on its own.

`aegis validate` rejects an `advertise_routes` entry that is not an IPv4 or IPv6 network with a prefix length and no host bits (`10.0.0.1/24` is wrong, `10.0.0.0/24` is right), a network listed twice and a default route (`0.0.0.0/0`, `::/0`): offer those with `exit_node`. Every node already needs tags, and the tags decide what the tailnet policy approves.

Advertising is not enough: Tailscale uses a route or exit node only after the tailnet approves it. Add `autoApprovers` for the node's tags to the policy, or approve the node's routes by hand in the admin console ([tailscale-acl.md](tailscale-acl.md)). Aegis does not read the policy, but `aegis status` lists a node whose advertised routes or exit node are not approved yet ([tailscale-acl.md](tailscale-acl.md#exit-nodes-and-subnet-routes)). Changing `exit_node` or `advertise_routes` redeploys the stack and the sidecar re-advertises on start.

### A node behind a VPN service

```toml
tags = ["tag:container", "tag:proxy"]

[nodes.proxy]
via = "gluetun"
exit_node = true
```

```yaml
services:
  gluetun:
    image: qmcgaw/gluetun:v3.40.0
    cap_add:
      - NET_ADMIN
    devices:
      - /dev/net/tun:/dev/net/tun
    environment:
      VPN_SERVICE_PROVIDER: mullvad
```

`via` names a service of the stack that runs a VPN client. The node's sidecar joins that service's network namespace (`network_mode: service:gluetun`, `depends_on` it with `restart: true`) instead of having one of its own, so the sidecar's `tailscale0` and everything the node forwards share the namespace the VPN routes through: an exit node whose traffic leaves through the VPN. The sidecar has no `hostname` of its own there (Compose refuses one beside `network_mode`), while `TS_HOSTNAME` is still the node's hostname. The rest of the node behaves as any other: the key is minted only for an empty state volume, the hostname is kept and a purge deletes the node. `exit_node` and `advertise_routes` combine with `via` as usual; the VPN service's own firewall decides what may leave (Aegis does not edit a service it does not own), and a VPN that routes everything into its tunnel needs the one extra rule of [Replies to the tailnet behind gluetun](#replies-to-the-tailnet-behind-gluetun), or a client that picks the exit node gets no traffic. A host whose kernel has nftables but not the `iptables` modules (the sidecar then reports `running iptables -t filter -N ts-input: Table does not exist` as a health error, and a client that picks the exit node does not leave through the VPN) needs `firewall = "nftables"` on the node ([The firewall backend](#the-firewall-backend)).

### Replies to the tailnet behind gluetun

A kernel-mode exit node behind gluetun forwards with no VPN-side firewall rule: `tailscaled` sets the `FORWARD` accept (`ts-forward`, through gluetun's `DROP` policy) and the masquerade onto `tun0` itself, and gluetun routes the forwarded packets into the tunnel. What fails is the way back. gluetun adds `not from all fwmark 0xca6c lookup 51820` (a default route through `tun0`) at priority 101, ahead of tailscale's table 52 at 5270, so a reply from the internet to a tailnet address is routed back out `tun0` and dropped: the client times out and `FORWARD` counts packets that match neither `tailscale0` direction. The fix is one policy rule in the shared namespace that sends traffic to the tailnet's addresses to table 52, before gluetun's:

```sh
ip rule add to 100.64.0.0/10 lookup 52 pref 90
ip -6 rule add to fd7a:115c:a1e0::/48 lookup 52 pref 90
```

The rules live as long as the namespace, so a small service of the stack sets them each time gluetun starts. It joins gluetun's namespace, needs `NET_ADMIN` (declared for it, [migrating-from-compose.md](migrating-from-compose.md#devices-and-capabilities)) and nothing else:

```yaml
services:
  vpn-routes:
    image: alpine:3.22
    network_mode: service:gluetun
    depends_on:
      gluetun:
        condition: service_started
        restart: true
    cap_add:
      - NET_ADMIN
    command:
      - sh
      - -c
      - |
        ip rule del to 100.64.0.0/10 lookup 52 pref 90 2>/dev/null
        ip rule add to 100.64.0.0/10 lookup 52 pref 90 || exit 1
        ip -6 rule del to fd7a:115c:a1e0::/48 lookup 52 pref 90 2>/dev/null
        ip -6 rule add to fd7a:115c:a1e0::/48 lookup 52 pref 90 || exit 1
        exec sleep infinity
```

Each rule is deleted before it is added, so the service is idempotent: a restart of it (or of anything that reruns it) in a namespace that still holds the rules does not fail with `RTNETLINK answers: File exists` and crash-loop. A missing rule on the first run is ignored; a failing `add` still fails the container.

A VPN service that restarts outside Compose (`docker restart <gluetun container>`) gets a new namespace: the rules are set again by `vpn-routes` (through `restart: true`), but the tailscale sidecar stays in the old, dead namespace until the next deploy restarts it or you restart it by hand (`docker restart <sidecar container>`).

```toml
[privileges.vpn-routes]
cap_add = ["NET_ADMIN"]
```

The other way is `userspace = true` ([Userspace networking](#userspace-networking)), where exit-node traffic leaves as ordinary sockets through `tun0` and no rule is needed, at the cost of speed. This recipe is for gluetun (`qmcgaw/gluetun`, checked with v3.40.0); another VPN image needs the same three things: a `FORWARD` accept from `tailscale0`, a masquerade onto its tunnel (both set by `tailscaled`), and no earlier route that sends tailnet addresses into the tunnel. `crates/adapters/tests/vpn_forwarding_live.rs` is an ignored test that builds such a namespace on a real kernel and checks a client reaches a VPN-side address only with the rule.

To look at the rules, neither image has `nft`, and gluetun's `iptables` cannot read what `tailscaled` wrote in nftables mode (`meta sreg is not an immediate`). Join the namespace from a throwaway container instead, which changes nothing:

```sh
docker run --rm --net=container:<gluetun container> --cap-add NET_ADMIN alpine \
  sh -c 'apk add -q nftables iproute2 && ip rule && nft list ruleset'
```

### The firewall backend

`tailscaled` in a kernel sidecar sets up the forwarding and masquerade rules of an exit node or subnet router with `iptables` or `nftables`, and detects which one on its own. The image has no `nft` binary, so a host whose kernel lacks the `iptables` modules fails that detection: the rules are never set and nothing is forwarded. `firewall = "nftables"` renders `TS_DEBUG_FIREWALL_MODE: "nftables"` in the sidecar, which makes `tailscaled` drive nftables over netlink; `"iptables"` forces the other backend and `"auto"` (the default) renders nothing. It needs no privilege beyond the TUN device and `NET_ADMIN` of every kernel sidecar (no `NET_RAW`, [why](#why-the-sidecar-has-the-tun-device-and-net_admin)), and a userspace node, which has no firewall, is rejected when it sets it. `crates/adapters/tests/firewall_live.rs` is an ignored test that starts such a sidecar on a real kernel.

A hand-written VPN service needs the TUN device and `NET_ADMIN`, both granted to a `via` service without a declaration. The service a node's `via` names gets a grant of exactly that and nothing wider:

- `devices` may only be `/dev/net/tun:/dev/net/tun`, as for every service, and the service may add the `NET_ADMIN` capability and no other: `privileged` and any other `cap_add` entry are rejected for a service that is a node's `via`. Other services need a `[privileges.<service>]` declaration for any device or capability, and `privileged` is rejected ([migrating-from-compose.md](migrating-from-compose.md#devices-and-capabilities)); the `via` service needs none for the TUN device and `NET_ADMIN`.
- It owns the namespace, so it sets no `network_mode`. It may set `ports`, `networks` and `hostname`.
- It is the `via` of one node, is not in any node's `join` and is not a route's upstream. A node with `via` cannot have `routes` or `join`.
- The service must exist in `compose.yaml`.

A VPN container that restarts outside Compose leaves the sidecar on a dead namespace, so after each deploy the agent restarts the sidecar when it started before the VPN service's latest start, as it does for the services of a node ([A sidecar that restarts outside Compose](#a-sidecar-that-restarts-outside-compose)). The sidecar keeps its own TUN device and `NET_ADMIN` ([why](#why-the-sidecar-has-the-tun-device-and-net_admin)), because `tailscaled` opens the device in its own container. Declaring devices and capabilities for other services is a separate design (#178); the sidecar can drop its own with [userspace networking](#userspace-networking).

### Moving from `expose` and `node`

The `expose` and `node` keys are gone; `aegis validate` rejects them with a hint that points back to this section.

| Before | Now |
|--------|-----|
| `expose = { service = "vaultwarden", port = 80 }` | `[nodes.vaultwarden]` with `routes = [{ service = "vaultwarden", port = 80 }]` |
| `node = { service = "sharefile" }` | `[nodes.sharefile]` with `join = ["sharefile"]` |

The hostname used to be the service's name; it is now the key, so write the old service name as the key to keep the hostname. The names of what Aegis injects changed too: they carry the hostname, so a stack that runs under the old names finds an empty state volume and mints a new node on its next deploy, and the agent does not remove the old `tailscale` and `caddy` containers, which keep the old node online (the new one would join as `<hostname>-1`). Migrate in this order:

1. Stop and remove the old containers of the stack, for example `docker compose -p aegis-<stack> rm -sf tailscale caddy`.
2. Delete the old node in the Tailscale admin console and check the name is free.
3. Merge the change right after steps 1 and 2 and let Aegis deploy; it mints the new node. Check that no old `tailscale` or `caddy` container came back (a reconcile between the steps would start them), and repeat step 1 if one did.
4. Remove the old volume `aegis-<stack>_tailscale-state` once you no longer need it.

## What the agent adds

For each node the agent adds a compose override (merged after the stack's own `compose.yaml`, one file per node) with:

- a `tailscale-<hostname>` service: `TS_HOSTNAME` is the node's hostname, while the container's own hostname is the service name `tailscale-<hostname>`, so a node named like a service of the stack (`vaultwarden` routing to `vaultwarden`) never shadows it for Caddy and the joined services, which share the sidecar's hostname. The node identity lives in the named volume `tailscale-state-<hostname>` (`aegis-<stack>_tailscale-state-<hostname>`). It runs kernel networking (`TS_USERSPACE: "false"`, unless the node sets `userspace = true`), so the namespace it shares with Caddy and the joined services has a `tailscale0` interface; that needs `/dev/net/tun` and `NET_ADMIN`; see [Why the sidecar has the TUN device and `NET_ADMIN`](#why-the-sidecar-has-the-tun-device-and-net_admin).
- for a node with `routes`, a `caddy-<hostname>` service with `network_mode: service:tailscale-<hostname>`, the socket volume `tailscale-socket-<hostname>` shared read-only with it and a generated Caddyfile (an inline compose `config` named `aegis-caddyfile-<hostname>`, which needs Docker Compose 2.24.4 or later, as for the rest of the generated overrides). Caddy fetches the ts.net certificate through the socket. For `monitoring` above it is:

  ```text
  monitoring.<tailnet>.ts.net {
    @route0 path /prometheus /prometheus/*
    handle @route0 {
      uri strip_prefix /prometheus
      reverse_proxy prometheus:9090
    }
    @route1 path /grafana /grafana/*
    handle @route1 {
      reverse_proxy grafana:3000
    }
    handle {
      respond 404
    }
  }
  ```

- for each service of `join`, `network_mode: service:tailscale-<hostname>` and `depends_on` the sidecar with `restart: true`, so Compose restarts the service when it restarts the sidecar (Caddy has the same); `restart` under `depends_on` needs Docker Compose 2.17 or later.

### Exporting certificates

An app that terminates TLS itself needs the ts.net certificate as files. `certs = ["<service>", ...]` on a node exports them, replacing a hand-written `certificate.sh`:

```toml
[nodes.clip]
join = ["clip-cascade"]
certs = ["clip-cascade"]
cert_owner = "1000:1000" # optional
```

- A `certs-<hostname>` service (the sidecar's tailscale image, no network of its own) runs `tailscale cert` through the sidecar's socket volume at start and every 12 hours, and retries a failed attempt after a minute. `tailscaled` only issues a new certificate when the current one is near expiry, so the files are renewed in time without a schedule of their own. The tailnet needs HTTPS certificates enabled (the admin console's DNS page).
- The files live in the named volume `tailscale-certs-<hostname>` (`aegis-<stack>_tailscale-certs-<hostname>`): `fullchain.pem` (mode 0644) and `privkey.pem` (mode 0600). Each service in `certs` mounts the volume read-only at `/certs` and starts after the key exists (the certs service is healthy once it does). A listed service may be one of `join`, a route's upstream or any other service of the stack, and must exist in `compose.yaml`.
- The files belong to root. `cert_owner = "<uid>:<gid>"` makes both belong to that user and group, so an app that runs as a non-root user can read the key; it is rejected without `certs`. An app reads the files on start, so it needs to reload them (or be restarted) after a renewal.
- Kernel and userspace nodes behave alike: the sidecar shares its socket volume with the certs service in both modes. The certs service has no device, capability or host path, which `sidecar_guard` checks like the rest of the override. Aegis never logs or reads the files; the names `certs-<hostname>` and `tailscale-certs-<hostname>` are reserved like the other sidecar names.

### The sidecar images

The sidecars run `tailscale/tailscale` and `caddy`, which track their own upstream releases and security fixes, so Aegis does not tie them to its own release: an operator pins them in git with an `[images]` table and bumps them with a commit. Each key is optional and takes a tagged image reference (a digest may follow the tag, as in `caddy:2.11.9@sha256:...`); a bare name and the `latest` tag are refused, because an image that moves is no pin.

```toml
[images]
tailscale = "tailscale/tailscale:v1.104.7"
caddy = "caddy:2.11.9"
```

The table has two homes, and the first that pins an image wins:

1. a stack's own `aegis.toml`, for that stack only;
2. the fleet file `aegis/aegis.toml` of the repository, for every stack (the reserved `aegis/` directory holds Aegis's own stacks in subdirectories, and this file beside them holds nothing but `[images]`);
3. the image Aegis ships with (`tailscale/tailscale:v1.104.7` and `caddy:2.11.9` in this release), when nothing pins one.

An image is a pin of the stack, of the fleet or the built-in one, one at a time: pinning `caddy` in a stack leaves its `tailscale` at the fleet's. The pins reach the override the agent renders (and `aegis diff` shows), the throw-away container of the state check and the one that deletes a purged stack's paths, so a host that mirrors the images pulls nothing else. The rendered `aegis/agent` and `aegis/controller` stacks of `aegis install` take them from the fleet file too ([install.md](install.md#sidecar-images)).

A pin that cannot be read is an error, never a silent fall back to the built-in image: a stack file with a bad `[images]` is rejected like any other invalid `aegis.toml`, and a broken fleet file (reported against the `aegis` directory by `aegis validate` and the controller) rejects every stack that runs a sidecar until it is fixed, so no sidecar is recreated on an image nobody chose. Changing a pin recreates the sidecar on the next reconcile, as a changed image always does; the tailnet node and its state volume stay.

A pin stays as it is until you change it, unless the file that holds it has an `[images.updates]` rule: then the controller detects newer tags and digests and commits the bump back through a pull request ([updates.md](updates.md#sidecar-images)). To bump a pin by hand, edit the file and merge the commit, and check that the tag exists first, for example with `docker manifest inspect tailscale/tailscale:v1.104.7`. `just images-check` does the same for the images Aegis ships with, which are never bumped by the rule.

### A sidecar that restarts outside Compose

A container that shares a sidecar's network namespace keeps the namespace the sidecar had when it started. When the sidecar restarts outside Compose (a crash that its `restart: unless-stopped` policy recovers, or a `docker restart`), it gets a new namespace and the containers that joined the old one stay "running" with no `tailscale0` and no listeners. `restart: true` does not cover this, and a later `docker compose up -d` leaves those containers alone. So after every deploy of a stack with nodes, the agent finds the running containers of the stack's project whose network mode names the running sidecar (`container:<sidecar id>`) and that started before the sidecar's latest start, and restarts only those. It never touches a container that does not join an Aegis sidecar of that project, and a repair that fails fails the stack's deploy with the node's name. The repair runs on each reconcile, so a recovery takes at most one poll interval. A sidecar that keeps crashing makes the agent restart its services on every reconcile.

`aegis diff` shows the override of every node.

## Rules

Every node needs at least one effective tag, its own `tags` or else the stack's, because Tailscale OAuth clients mint only tagged keys, and none of them may be `tag:aegis-controller` or `tag:aegis-agent`, which are reserved for Aegis itself. The rules apply to each node's effective tags (a reserved tag in a stack default that every node replaces is not reported), and a node that sets `tags = []` is rejected. A stack that breaks this is rejected as invalid, by `aegis validate` and by the controller's load, instead of failing at enrollment, and every message names the node. A stack with no node needs no tags, and `tags` without a node is rejected too: configuration that does nothing is a typo waiting to happen (this holds for a tombstone as well). Validation also rejects:

- a service named in `routes` or `join` that `compose.yaml` does not define;
- a node with none of `routes`, `join`, `via`, `exit_node` and `advertise_routes`, and two routes of a node with the same path;
- a service in `join` of more than one node (it has one network namespace), and a service that is both a route's upstream and in some node's `join` (Caddy reaches an upstream by its compose name, which a joined service does not have);
- a service in `join` that sets `network_mode`, `networks`, `ports` or `hostname`, because it shares the sidecar's namespace and Compose refuses those options there. Other services keep their own networks;
- a service named `tailscale-<hostname>` or `caddy-<hostname>`, or a volume named `tailscale-state-<hostname>` or `tailscale-socket-<hostname>`, for a declared node (`tailscale` and `caddy` alone are free);
- a hostname that another active stack also declares ([one hostname, one stack](#one-hostname-one-stack));
- a node's `via` that breaks the rules of [A node behind a VPN service](#a-node-behind-a-vpn-service);
- a hand-written `devices:` entry other than `/dev/net/tun:/dev/net/tun`: a raw host device such as `/dev/sda` is host access the mount rules cannot see (see below).

### One hostname, one stack

Node names are shared by the whole tailnet, so only one device can have a hostname: a second one joins as `<hostname>-1`. A hostname that two or more active stacks declare, on one host or on several, is therefore rejected whatever the tags. Every stack that declares it is rejected, and each violation names the others. A rejected stack is not deployed or updated (its containers keep running), and while any stack is rejected no node is deleted by a purge.

- Purged stacks do not count, so a hostname can move from a purged stack to another one.
- A stack of `aegis/` is not rejected for a clash with a stack under `hosts/`: only the stack under `hosts/` is. Two stacks of `aegis/` that share a hostname are both rejected.

To fix it, rename the node in all but one stack, or set `[lifecycle] state = "purged"` on the stacks that should not have it (a renamed node is a new node, with a new key and state). Before upgrading to 0.5.0, run `aegis validate` of the new release on your repository, and upgrade the controller and the agents together.

## Userspace networking

`userspace = true` on a node runs its sidecar with `TS_USERSPACE: "true"`: no `/dev/net/tun`, no `cap_add`, no forwarding `sysctls`. **Kernel networking stays the default, and is the faster mode**: userspace runs the whole network stack inside `tailscaled` and adds one more hop for HTTPS, so use it where a host cannot grant the TUN device and `NET_ADMIN`, and for testing.

```toml
[nodes.vaultwarden]
userspace = true
routes = [{ service = "vaultwarden", port = 80 }]
```

There is no `tailscale0` in that namespace, so Caddy cannot bind on the tailnet address. The sidecar gets a `tailscale serve` configuration instead (`TS_SERVE_CONFIG`, an inline compose config `aegis-serve-<hostname>` mounted at `/config/serve.json`):

- `tailscaled` terminates TLS on port 443 with the certificate of `<hostname>.<tailnet>.ts.net` and adds the `Tailscale-User-Login` identity headers to the proxied request, so ts.net certificates and the caller's identity work as in kernel mode.
- A node with exactly one route, at `/` with `strip_prefix` off, is proxied straight to `http://<service>:<port>` and runs no Caddy.
- Any other node proxies to a Caddy on the sidecar's loopback (`http://127.0.0.1:8080`, `auto_https off`, bound to `127.0.0.1`), which routes by path as usual. That Caddy needs no tailscale socket, so there is no socket volume.
- It combines with `exit_node`, `advertise_routes` and `via`: tailscale forwards in userspace, so no sysctl is set, and a `via` sidecar joins the VPN service's namespace without any privilege (the VPN service keeps its own TUN grant).
- `aegis validate` rejects `join` on a userspace node: the joined services bind in the sidecar's namespace, which receives no tailnet packets without `tailscale0`, and serve cannot carry UDP.

The override check (`sidecar_guard`) pins a userspace sidecar to no `devices`, `cap_add` or `sysctls` at all. The `aegis install` sidecars of the controller and the agent stay in kernel mode, because they bind on and watch `tailscale0`.

## Why the sidecar has the TUN device and `NET_ADMIN`

The sidecar runs kernel networking (`TS_USERSPACE: "false"`) unless its node opts into [userspace networking](#userspace-networking), so it needs `/dev/net/tun` and `cap_add: [NET_ADMIN]`, and nothing else of the privileged kind. Kernel mode is the default and the one to use: it is faster, and it gives the namespace a `tailscale0` interface that Caddy and the joined services bind on, and that the agent and controller watch for (see [install.md](install.md#limits)). Userspace mode needs neither privilege but is slower and meant for hosts that cannot grant them, and for testing.

The privileges come from one place, `sidecar_privileges()` in `crates/application/src/sidecar.rs` (`devices: [/dev/net/tun:/dev/net/tun]`, `cap_add: [NET_ADMIN]`), for the override of a node and for the `aegis install` sidecar of the agent and the controller. The rules that keep them narrow, next to the compose allowlist rules above:

- The generated override is not read by the compose allowlist. It is checked right before it is placed, against an allowlist of its own (`sidecar_guard`): only the service `tailscale-<hostname>` has `devices` (exactly `/dev/net/tun:/dev/net/tun`) and `cap_add` (exactly `NET_ADMIN`); no service has `privileged`, `security_opt`, `device_cgroup_rules`, `pid`, `ipc`, `uts`, `userns_mode`, `cgroup`, `cgroup_parent` or `sysctls`; no service mounts a host path; and the document has only `services`, `volumes` and `configs`. A userspace sidecar has none of them. A violation fails the stack's deploy, naming the service and key, so a renderer bug cannot widen them.
- The compose allowlist (hand-written stacks, and the bootstrap stacks the agent deploys) accepts `devices` only when every entry is exactly `/dev/net/tun:/dev/net/tun`; any other device is rejected with its path.

## How a node is enrolled

For each node of each stack, one after the other, the agent looks into the node's state volume with `docker run` (a throw-away container of the sidecar image, no network, volume read-only) and calls the controller's `POST /v1/enrollments` with the stack, the node's hostname, the node's effective tags and whether the volume is `empty` or `populated`. The controller answers with the tailnet's MagicDNS name (discovered through the Tailscale API, never configured) and, only when the volume is empty, a freshly minted single-use key. The agent hands each key to Compose in an environment variable of its own, `AEGIS_TS_AUTHKEY_<HOSTNAME>` (the hostname upper-cased, `-` as `_`, such as `AEGIS_TS_AUTHKEY_SHAREFILE`), and never writes it to a file, so a redeploy keeps the same nodes and hostnames and mints nothing. A stack with several nodes asks once per node, and a node that already has state mints nothing while a new one of the same stack does. The override is written to the tmpfs workspace and removed after `docker compose up`. If the state check, the controller or the render fails for any node, only that stack fails.

## Controller settings

| Variable | Meaning |
|----------|---------|
| `AEGIS_TS_CLIENT_ID`, `AEGIS_TS_CLIENT_SECRET` | The Tailscale OAuth client, with the `auth_keys` and `devices:core` scopes. The secret comes decrypted from the deployment that runs the controller. |
| `AEGIS_ENROLL_TAGS` | Comma-separated ACL tags a stack's node may carry, such as `tag:app`. The controller refuses any other tag, and always refuses `tag:aegis-controller` and `tag:aegis-agent`. Each needs a `tagOwners` entry and must be selected on the OAuth client or owned by `tag:aegis-controller` ([tailscale-acl.md](tailscale-acl.md)). |

`POST /v1/enrollments` takes `{"stack":"vault","hostname":"vaultwarden","tags":["tag:app"],"state":"empty"}` and answers `{"tailnet":"taildfab0.ts.net","key":"tskey-..."}` (`key` is `null` when none was minted). It is served to `tag:aegis-agent` peers only, and only to the agent of a host of `AEGIS_AGENTS` ([controller.md](controller.md)). It answers `200` (nothing is stored, so there is no `201`), `400` for a malformed request, `403` for a caller that is no agent of the host or a request the desired state or the tag ceiling refuses, `429` with `Retry-After` over a key limit, `502` when Tailscale cannot be reached or refuses, and `503` before a commit has loaded.

The controller mints only for a stack the desired state places on the calling host: the stack must exist under `hosts/<host>/`, not be `purged` and declare a node whose key is the hostname, and the tags must be exactly that node's effective tags: its own `tags`, else the stack's (an extra or a missing tag is refused, and the two lists are never merged). `AEGIS_ENROLL_TAGS` stays a ceiling on top. Until a commit has loaded, the controller answers `503`: it cannot tell yet, and that is not a refusal.

Changing the effective tags of a node that already has state mints nothing and never enrolls the node again: the controller sets the device's tags through the Tailscale API instead ([retagging](#retagging)).

Keys are limited: per stack of a host, `AEGIS_MINT_PER_STACK` (3) times the number of nodes it declares, shared by those nodes, so a first deploy can mint every node, 20 per host and 50 in total over one hour, counted once a request that would mint (`"state":"empty"`) passes the desired-state check, even if the tag ceiling or Tailscale then refuses it. Change them with `AEGIS_MINT_PER_STACK`, `AEGIS_MINT_PER_HOST`, `AEGIS_MINT_TOTAL` and `AEGIS_MINT_WINDOW_SECS` ([controller.md](controller.md)). The counts live in memory and start again when the controller restarts. A refusal for the desired state or for the key limit shows in `GET /v1/fleet` as `refusals`.

| Status | Meaning |
|--------|---------|
| `200` | The answer above. |
| `400` | An invalid stack, hostname or tag. |
| `403` | Another peer (`not_admitted`), a caller that is no agent of a host (`wrong_host`), a stack or hostname the desired state does not give the host (`not_placed`), tags that are not the node's (`wrong_tags`), or a tag that is not allowed (`tag_not_allowed`). |
| `429` | Aegis's own key limit is reached (not Tailscale's; a mint Tailscale refused does not count); `Retry-After` says how many seconds until the oldest counted key leaves the window. |
| `502` | Tailscale fails: `tailnet_tag_denied`, `tailnet_scope_missing`, `tailnet_credentials_rejected`, `tailnet_rate_limited`, `tailnet_unavailable` or `tailnet_failed` ([controller.md](controller.md)). What Tailscale answered is not in the body. |
| `503` | The whois lookup failed, or no commit has loaded yet. |

A body that is not this JSON, or has no `stack`, gets `415` or `422`; an empty `stack` is a `400`. Every error is a problem body with a `kind` that holds no secret ([controller.md](controller.md#errors)). An agent older than the controller sends no `stack` and is refused (`422`), and an agent newer than the controller is refused by the old controller for the extra field (`422`): upgrade the controller and the agents together.

### Retagging

After each look at git (`AEGIS_POLL_SECS`) the controller reads the tagged devices of the tailnet once and gives every node whose device differs the tags the loaded commit declares. It replaces the device's tags with the node's effective tags, so a tag added by hand in the admin console is removed on the next look: git is the truth. The order of tags does not matter.

- Only nodes of active stacks under `hosts/` are retagged: not purged stacks and not the stacks of Aegis itself. A node's device is the one tagged device with its hostname that carries no Aegis role tag; with no such device, or several, the node is not joined yet and nothing is done or reported.
- `AEGIS_ENROLL_TAGS` is the ceiling on both sides: the controller writes only when every tag the device carries now and every effective tag are in it.
- A node left with other tags is listed in the `drift` of `GET /v1/fleet` ([controller.md](controller.md#event-history-and-drift)), by `aegis status` and on the dashboard, as `tags_not_allowed` (the operator must act) or `tags_not_applied` (Tailscale refused or could not be reached; retried on the next look). `aegis diff` does not show it.
- The OAuth client must own every tag it sets, as for minting ([tailscale-acl.md](tailscale-acl.md#who-owns-the-tags)).

A commit therefore changes the ACL identity of running devices within one poll interval: a wrong tag in git can cut live connections. There is no switch to turn retagging off.

## Things to know

- The state check starts a throw-away container that mounts the volume, so Docker creates it without Compose's labels and Compose prints a warning about it on the first deploy. It is harmless.
- A deploy that fails before the node joins leaves the volume empty, so the next deploy mints another key; the unused single-use key expires after an hour.
- The auth key stays in the sidecar container's environment (`docker inspect`) until the container is recreated; it is single-use, so it cannot enrol a second node.
- The built-in sidecar and Caddy images are pinned by tag, not by digest, and an `[images]` pin may be either ([The sidecar images](#the-sidecar-images)). `just images-check` (in `just check` and CI) fails when a built-in tag does not resolve on its registry; it does not look at the pins of your repository.
- A stack with nodes may not declare the volumes `tailscale-state-<hostname>` or `tailscale-socket-<hostname>` of a node, which Compose would merge into the injected ones.

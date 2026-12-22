# Design: the `aegis.toml` format for v0.1.0

Status: proposal for #96, accepted by the person on the #96 thread (and the `docs:` PR) before the follow-up issues are filed. After v0.1.0 every change to this file becomes a migration in users' repositories, so this is the last cheap moment to change it.

## Why

The format grew one key at a time: `expose` (#19), `tailnet_tags`, `state` (#20), `update`, `node` (#93), `nodes` (#91) and the tag rules (#94). Three keys are flat at the top level (`tailnet_tags`, `state`, `update`), one is a table of tables (`nodes`), and tags cannot be set per node (#98). The unknown-key check is a hand-written walk over a `toml::Table` (the divergence in `AGENTS.md` section 5). Collapsing `expose` and `node` into one table was already done by #91 (`[nodes.<hostname>]`); this proposal builds on it.

## Decisions

| #96 question | Decision | Why |
|--------------|----------|-----|
| Keys and nesting | Keep `[nodes.<hostname>]`. `tags` is a top-level default and a per-node override. `[lifecycle]` and `[updates]` are tables. | One hostname per table key keeps multi-node tags and routes unambiguous; a flat array would repeat the hostname per route. |
| Naming | `tailnet_tags` -> `tags`; `services` -> `join`; `state` -> `[lifecycle] state`; `update` -> `[updates] policy`. | `tags` is shorter and the file is already about the tailnet. `join` names what listing a service does (it joins the node's network namespace) and no longer collides with compose `services`, while `routes` stays a noun for what Caddy serves. `[updates]` is a table for per-service overrides in v0.2.0 (see Deferred); `[lifecycle]` is one for symmetry and for further states (such as a paused stack) without another top-level key. |
| Required keys | Every node needs at least one effective tag (its own, else the stack's), none reserved (#94). A top-level `tags` in a stack with no node is an error, whatever `lifecycle.state` is. | Dead configuration is a typo waiting to happen. |
| Per-node `tags` | Replaces the stack default; never merges. An empty `tags = []` on a node is an error (no effective tag), not "inherit". | Merging makes it impossible to drop a tag; an empty list that silently inherits hides a mistake. |
| Empty or missing file | Both mean no nodes, `lifecycle.state = "active"`, `updates.policy = "manual"`. A file that holds only `tags` is an error (see above): a file may say nothing, but not say something dead. | A stack with no node yet is valid. |
| Unknown keys | Parse into `serde` structs with `deny_unknown_fields`. The raw structs are adapter wire structs that map to domain types inside the adapter, as `AGENTS.md` section 5 requires. | Closes the `AGENTS.md` divergence; one list of keys, not two. |
| Versioning | Optional `version = 1`, absent means 1. Any other value is an error naming the supported versions. | A hatch for a future breaking change that fails loudly on an old binary instead of misreading the file. |
| Errors | `<path>/aegis.toml:<line>: <key path>: <reason>`; the `:<line>` is omitted when none is known. | See Errors. |
| Larger IaC move (Terraform or similar) | Out of scope; see Deferred. | A product decision for `PRODUCT.md`. |

## The target format

```toml
version = 1                      # optional, absent means 1
tags = ["tag:app"]               # default for every node of the stack

[nodes.<hostname>]               # DNS label, served at <hostname>.<tailnet>.ts.net
tags = ["tag:web"]               # optional, replaces the stack default (#98)
routes = [
  { service = "grafana", port = 3000, path = "/grafana", strip_prefix = false },
]
join = ["nfs", "timemachine"]    # services that share the node's network namespace

[lifecycle]
state = "active"                 # or "purged": the tombstone

[updates]
policy = "manual"                # the only accepted value in v0.1.0
```

A node has `routes`, `join` or both, and at least one of them (unchanged from #91). A route keeps its keys and defaults (`path = "/"`, `strip_prefix = false`). `[lifecycle]` and `[updates]` accept an empty table, which means the defaults.

### Rules

- Every node needs at least one effective tag, none of them `tag:aegis-controller` or `tag:aegis-agent`. This applies to a purged tombstone as well as to a live stack.
- A top-level `tags` with no node is rejected. Consequence: removing a stack's last node and leaving `tags` behind makes the stack invalid, and while any stack of the repository is invalid, every purge's node delete is skipped ([agent.md](../agent.md)). `aegis validate` reports it, but only when the validator is the new version: homelab pins `aegis` through its flake input, so its PR bumps `flake.lock` first, and a homelab CI job running `aegis validate` is worth its own issue there.
- Enrollment mints with the node's effective tags, and the controller and placement compare the request with that node's effective tags (#98). Changing the effective tags of a node that already has state mints nothing; the controller sets the device's tags through the Tailscale API within `AEGIS_ENROLL_TAGS`, and reports the node when it cannot (#367, [exposure.md](../exposure.md#retagging)). If `AEGIS_ENROLL_TAGS` drops the device's old tag, the node is reported `tags_not_allowed` and a purge's node delete fails (the controller deletes only a device whose tags are all allowed).
- The other validations of `docs/exposure.md` are unchanged.
- An unknown key is rejected at any level, including inside a route.
- `updates.policy` accepts only `manual`. Other values are rejected with a clear error until v0.2.0 defines them.

### Errors

Every parse and validation error names the stack's file and, when one is known, the line and, for most errors, the key path (the table below says which error carries what):

```text
hosts/jao-server/sharefile/aegis.toml:4: nodes.sharefile.join[0]: service `nfs` is not defined in compose.yaml
hosts/jao-server/monitoring/aegis.toml:1: invalid aegis.toml: `tailnet_tags` is renamed to `tags`
hosts/jao-server/monitoring/aegis.toml:3: invalid aegis.toml: unclosed array, expected `]`
hosts/jao-server/monitoring/aegis.toml:5: invalid aegis.toml: nodes.monitoring: unknown field `servics`, expected one of `tags`, `routes`, `join`, `via`
hosts/jao-server/monitoring/aegis.toml:5: invalid aegis.toml: nodes.Monitoring: name must be lower-case DNS labels
```

Mechanism, in one parse and two steps, so the raw structs stay within the four-field limit of `AGENTS.md` (`struct-fields` counts adapter wire structs, and `#[serde(flatten)]` cannot be combined with `deny_unknown_fields`):

1. The text is parsed once into a span-carrying `toml::de::DeTable` (public in `toml` 1.2.3; its `Deserializer` accepts a `Spanned<DeTable>`). The adapter looks up the legacy keys (`tailnet_tags`, top-level `state` and `update`, node-level `services`, and the long-gone `expose` and `node`) and reads `version`, then removes them from the table. A legacy key becomes `ParseError::Renamed { old, new, line }`, whose message names the new key; for `expose` and `node` it names `[nodes.<hostname>]` and points at the ordered steps in [exposure.md](../exposure.md#moving-from-expose-and-node), because a naive edit of those mints a duplicate node. Follow-up 1 keeps that heading (and so its anchor) and changes the table row there to `join`.
2. What is left is deserialized through that table into strict structs with `deny_unknown_fields`: `RawPolicy` has four fields (`tags`, `nodes`, `lifecycle`, `updates`), `RawNode` and `RawRoute` at most four. Every validated field is a `toml::Spanned<_>`, and the reader keeps the start of each node's key, so a `ValueError` raised afterwards (`NodeLabel`, `RoutePath`, `ServiceName`, `TailnetTag`) still has a line. For a value inside an array (a bad tag in `tags = [...]`) the line is the element's. A serde error such as an unknown field carries its line in its span, and `serde_path_to_error` gives it the key path of the value (of the holding table for an unknown field).

What each error carries:

| Error | File | Line | Key path |
|-------|------|------|----------|
| TOML syntax | yes | yes | no |
| Unknown field | yes | yes | the table that holds it |
| Wrong type (serde) | yes | yes | the path of the value |
| Renamed key | yes | yes | no: the message names the old and the new key |
| Invalid value (`ValueError`) | yes | yes | yes, built from the structure (`nodes.sharefile.join[0]`) |
| Cross-file (a service missing from `compose.yaml`, a duplicate route path) | yes | the route's line (`routes`) or the node's table (`join`), kept as a domain `Place` (the domain cannot depend on `toml::Spanned`) | yes |

A parse error prints after `invalid aegis.toml:`; a cross-file error does not.

Places are kept on `TailnetNode` and `Route` only (a collection struct cannot hold a sibling field). Both already had four fields, so a route's service and port group into a `Target` value object and a node's routes and join into `Serves`. A `Place` is excluded from equality by a hand-written `PartialEq` and `Eq` (derive cannot skip a field), so tests need not build matching lines. `Line::of`'s first-match guess is retired for the policy file. `serde_path_to_error` adds the key path to serde errors (already in the lock through `axum`). The hints live until v0.2.0, so a stack written against an unreleased build gets one fix message in v0.1.0; v0.2.0 drops them.

## Differences from today

| Today | Target |
|-------|--------|
| `tailnet_tags = [...]` | `tags = [...]` and `[nodes.x] tags = [...]` |
| `[nodes.x] services = [...]` | `[nodes.x] join = [...]` |
| `state = "purged"` | `[lifecycle]` with `state = "purged"` |
| `update = "manual"` | `[updates]` with `policy = "manual"` |
| no version | optional `version = 1` |
| `tailnet_tags` with no node ignored | rejected |

## Non-goals

- No compatibility shim and no migration tool: the old keys are rejected, with a hint.
- No change to hostname rules, route keys, route defaults or the `[nodes]` model.
- No per-route tags and no tag merging.
- `aegis.toml` stays TOML.
- No change to the HTTP wire of `POST /v1/enrollments` (its `tags` field now carries the node's effective tags).

## Migration of existing stacks

Two different changes hide under "migration". Renaming keys inside a `[nodes]` file changes no node. Moving a stack from `[expose]` or `[node]` (which main already rejects since #91) to `[nodes.<hostname>]` renames the injected sidecar containers and the state volume, so it always mints a new node. The ordered steps in [exposure.md](../exposure.md#moving-from-expose-and-node) keep that node on the old hostname instead of `<hostname>-1`.

| Stack | Before | After | Re-mint? |
|-------|--------|-------|----------|
| vaultwarden (homelab#2) | PR format: `tailnet_tags = ["tag:container", "tag:web"]`, `[expose] service = "vaultwarden", port = 80` | `tags = ["tag:container", "tag:web"]`, `[nodes.vaultwarden]` with `routes = [{ service = "vaultwarden", port = 80 }]` | yes, as the cutover (never deployed through Aegis; its `CUTOVER.md` deletes the hand-made node) |
| ai-memory (homelab#10) | PR format: `tailnet_tags = ["tag:app"]`, `[expose] service = "ai-memory", port = 49374` | `tags = ["tag:app"]`, `[nodes.ai-memory]` with `routes = [{ service = "ai-memory", port = 49374 }]` | yes, as the cutover (same) |
| monitoring (homelab#6) | PR format: `tailnet_tags = ["tag:container", "tag:web"]`, `[expose] service = "monitoring", port = 80` over a proxy service | `tags = ["tag:container", "tag:web"]`, `[nodes.monitoring]` with two `routes` (`/grafana`, `/prometheus` with `strip_prefix`); the proxy service goes | yes, as the cutover (same) |
| sharefile (#86) | today's format: `tailnet_tags = ["tag:container", "tag:samba"]`, `[nodes.sharefile] services = ["nfs", "timemachine"]` | `tags = ["tag:container", "tag:samba"]`, `[nodes.sharefile] join = ["nfs", "timemachine"]` | no: a rename inside `[nodes]`; the hand-made node it replaces is its own cutover |
| Repository fixtures | `tests/fixtures/**/aegis.toml`, among them `pihole`, which has `tailnet_tags` and no node | renamed; the `pihole` fixture loses its dead `tags` | n/a |

Nothing is deployed through Aegis yet (homelab `main` holds no `aegis.toml`), so step 2 of the rollout has nothing to rename today. The homelab `CUTOVER.md` files, its README and the stacks' volume names are rewritten with the stacks.

### Rollout order

Old binaries reject the new keys and new binaries reject the old ones, so the change is lockstep:

1. Deploy the new controller, then the agents (two commits that bump the image tags under `aegis/`, see [install.md](../install.md)), and bump homelab's pinned `aegis` CLI, before any repository change that uses `tags` or `join`.
2. Merge the homelab rename in the same window, which should be short: while the new controller rejects an old-format stack its nodes get `403` and the stack reports `failed`, though running containers stay up. Rename for every `aegis.toml`, tombstones included: an old-format file is an invalid stack, an invalid stack blocks every purge's node delete, and an old-format tombstone does nothing.
3. Add per-node `tags` overrides to stacks only after the controller, the agents and homelab's pinned `aegis` all carry #98. Before that the stack is rejected as invalid (an unknown key), which also blocks every node delete.

The sharefile worker keeps today's format until step 1 is done, then renames two keys.

## Follow-up implementation issues

All in v0.1.0 (3 may slip, see its entry). Each issue also updates `docs/exposure.md`, `PRODUCT.md` (the sidecar, removal and operating-context bullets; follow-up 4 also replaces the sentence that every node shares the stack's tags), `docs/migrating-from-compose.md`, the `CHANGELOG.md` entry with a migration note and the repository fixtures it touches.

1. **Parse `aegis.toml` with `serde` and the new keys** (`type:refactor`, `area:domain`, `area:docs`; no blockers). One `DeTable` parse (legacy-key and `version` lookup with the `Renamed` line), then strict four-field structs with `deny_unknown_fields`; `tailnet_tags` -> `tags`, `services` -> `join`, `[lifecycle]`, `[updates]`; `ParseError::Renamed` hints; rejects `tags` with no node and `updates.policy` other than `manual`; removes the divergence note from `AGENTS.md`; updates every `tests/fixtures` directory (`invalid`, `jao-server`, `legacy-jao-server`, `reconcile`, `validation`; `pihole` has `tailnet_tags` and no node). Done when each old key fails with its hint, the new keys parse, a node-less `tags` fails `aegis validate`, `version` is not yet read (an unknown field until follow-up 2), and `just check` passes.
2. **Optional `version` key** (`type:feat`, `area:domain`; blocked by 1; may fold into 1). Done when absence and `version = 1` parse, and `version = 0`, `version = 2` and `version = "1"` fail naming the supported versions. Done in #102: the adapter reads `version` from the `DeTable`, and `ParseError::UnsupportedVersion` carries the value as written, the supported versions and the key's line.
3. **Errors in `aegis.toml` terms** (`type:feat`, `area:domain`, `area:cli`; blocked by 1; polish that may slip to v0.2.0 without blocking the release). `Spanned` on validated fields (the span work of issue 1 covers only the legacy keys), a `Line` on `TailnetNode` and on `Route` (with the `Target` regrouping, outside equality), the error table above in `aegis validate` and the controller's load, `Line::of` retired for the policy file. Done when a golden test covers each row of the table. Done in #103: `Place` (a line outside equality) on `TailnetNode` and `Route`, `Route` regrouped around a private `Target`, `TailnetNode` around a private `Serves`, a domain `KeyPath`, and `serde_path_to_error` (already in the lock through `axum`) for the key path of serde errors; `Line::of` now serves only `compose.yaml`.
4. **Per-node tags** (#98, edited in place, not re-filed; `type:feat`, `area:domain`, `area:controller`, `area:agent`; blocked by 1). Done when a node override replaces the stack default, `tags = []` and a reserved tag on a node are rejected, enrollment mints with the effective tags (`Exposure::each`), the controller returns `403` for tags that differ from the node's effective tags, placement matches them, a test shows that changing a populated node's tags mints nothing, and the `wrong_tags` text in `controller.md` and `exposure.md` is updated.

## Deferred

- A Terraform-style IaC for Aegis. It would replace git-as-state and the reconcile loop, so it is a product question (`PRODUCT.md`), not a format one.
- The update policy's granularity (per stack or per service, semver ranges). `[updates]` is the extension point: per-service overrides (such as `[updates.services.<name>]`) can be added later without breaking a v0.1.0 file, which holds only `policy = "manual"`.

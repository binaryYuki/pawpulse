# PawPulse

English | [简体中文](README.md)

PawPulse is a lightweight monitoring agent that runs on every Kubernetes node (written in Rust, a single static binary). Install it directly on the nodes under systemd, or deploy it as a DaemonSet. It decides, locally on each node, whether the Services you picked are healthy, and reports the result as heartbeats to [Better Stack](https://betterstack.com), [Pulsetic](https://pulsetic.com) or a self-hosted [Gatus](https://github.com/TwiN/gatus).

The problem it solves: external uptime checks only see your ingress. They can't tell you that a Service has no usable backend on a particular node. PawPulse looks from inside the cluster, and you don't need to run a Prometheus stack for it.

> **Status**: In Production

## How it works

```
pawpulse discover                        pawpulse run (one per node)
┌────────────────────────────┐          ┌───────────────────────────────────────┐
│ reads Services             │          │ watches Service / EndpointSlice / Pod │
│ you tick what to monitor   │  ──────▶ │ every 15s: count ready local backends │
│ writes a targets ConfigMap │  gitops  │ Up → heartbeat   Down → /fail+reason  │
└────────────────────────────┘          │ metrics → Better Stack                │
                                        └───────────────────────────────────────┘
```

1. **Discover**: run `pawpulse discover`. It lists Services using a kubeconfig, you tick the ones to monitor, and it writes a targets file. It only reads the cluster and only writes a local file.
2. **Run**: `pawpulse run` on each node reads those targets (from a local file or a ConfigMap) and evaluates only the ones that have backend Pods on its own node.
3. **Report**: on every state change immediately, then once every 60 seconds.

## Health rules

- **Count ready backends on this node.** Ready means the Pod's `Ready` condition is True and the Pod is not terminating, so PawPulse reuses the kubelet's readinessProbe result directly. One ready backend is enough for Up.
- **Tolerance is a duration, not a count.** The ready count must stay at zero for `down_after` (90 seconds by default) before the target goes Down. Recovery is immediate.
- **Probing is optional and by default runs only when something is wrong.** When the ready count is zero, PawPulse sends an HTTP or TCP probe to the Pods and puts the result into the failure reason (for example `connection refused in 0.01s; ready 0/2; restarts 7; oom_killed`).
- **Backends must have a readinessProbe.** For a Service without one, `discover` refuses to add it and the running agent reports it Down. Without a readinessProbe, `Ready` only means the container started.
- **No backend Pods is a failure by default, except KEDA idle scale-down.** When a Service has no backend Pods anywhere in the cluster, PawPulse reports Down after `down_after`. If the cluster runs KEDA with the HTTP Add-on, PawPulse recognises the Services it scales: one that is idle and scaled to zero keeps reporting Up (you can change that per Service), but it is still reported Down when KEDA wants Pods and none exist, or when the scaling objects themselves are unhealthy. See [KEDA scale to zero](#keda-scale-to-zero).
- **Nothing is reported before the first sync**, nor by a node when all of the Service's Pods run on other nodes.

## Install

The release page has binaries for Linux (amd64 / arm64, statically linked) and macOS (Apple Silicon). The install script downloads the right one, verifies its SHA-256, and puts it in `/usr/local/bin`:

```sh
curl -fsSL https://github.com/binaryYuki/pawpulse/releases/latest/download/install.sh | sh
```

The interface is in English by default. For Chinese, add `--lang cn` (`... | sh -s -- --lang cn`), or switch at any time:

```sh
sudo pawpulse set language cn    # switch to Chinese; en switches back
pawpulse set language            # show the current language
```

The language applies to the command line, the home screen, the logs, and the web panel. With `sudo` the setting is machine-wide (`/etc/pawpulse/lang`) and the daemon and the panel read it too (running ones switch after a restart); without `sudo` it applies to your user only (`~/.config/pawpulse/lang`). The `PAWPULSE_LANG` environment variable takes precedence over both. The panel also has its own switch in the top bar, which affects only the current browser. Failure reasons sent to the monitoring platforms and metric names are always in English.

Or build from source (Rust 1.94+): `cargo build --release`.

## Quick start

### On the cluster nodes (systemd)

Run this on **every** node you want monitored:

```sh
# Download the binary, then install and start the systemd service
curl -fsSL https://github.com/binaryYuki/pawpulse/releases/latest/download/install.sh \
  | sh -s -- --cluster my-cluster

# Tick the Services to monitor; writes the file the daemon reads (picked up within 10s)
sudo pawpulse discover -o /etc/pawpulse/targets.yaml

# Fill in the heartbeat URLs (picked up within 60s)
sudo vi /etc/pawpulse/heartbeats.yaml

# Preflight: is the config complete, is the node name right, is the cluster reachable
sudo pawpulse check
```

The full walkthrough (read-only kubeconfig, distributing config to several nodes, upgrades, uninstall) is in the **[host deployment guide](docs/host.en.md)**.

If you would rather not SSH in for every config change, turn on the **[web panel](docs/panel.en.md)**: `sudo pawpulse tunnel`.

### As a DaemonSet

You build and push the image yourself; manifests are in `deploy/`. See the **[DaemonSet deployment guide](docs/deploy.en.md)**.

## Commands

| Command | What it does |
|---|---|
| `pawpulse` | With no subcommand: opens the home screen showing the daemon's state, whether the config is complete, and how ready each Service is |
| `pawpulse discover` | Lists the cluster's Services and writes a targets file from the ones you tick |
| `pawpulse check` | Preflight: targets and heartbeats files agree, the node name matches the cluster, the cluster is reachable. Exits non-zero on any failure |
| `pawpulse target list` / `set` | Show or change the settings of a monitored Service, for example `pawpulse target set <ns/name> --scaled-to-zero down` |
| `pawpulse service install` | Installs and starts the systemd service (safe to rerun, which is how you upgrade; existing config is kept) |
| `pawpulse upgrade` | Upgrades to the latest release: downloads the package for this platform, verifies its SHA-256, replaces the binary, and restarts the daemon and the panel if they are running. `--check` only checks; `--version v0.3.1` installs a specific version (downgrades allowed); `--no-restart` skips the restart. The "升级版本" button on the panel's daemon page does the same thing |
| `pawpulse set language <en\|cn>` | Switches the interface language (English by default). Without a value, prints the current one |
| `pawpulse service status` / `logs` / `start` / `stop` / `restart` / `uninstall` | Day-to-day management of the daemon |
| `pawpulse run` | Runs the agent in the foreground; this is what the daemon and the DaemonSet execute |
| `pawpulse tunnel` | Put the web panel on the internet through a Cloudflare Tunnel (wizard); manage it with `on` / `off` / `status` / `token` / `logs` |
| `pawpulse panel` | Run the web panel (loopback only; normally started by the systemd unit that `tunnel` sets up) |

Common `discover` invocations:

```sh
pawpulse discover --dry-run                       # look only, write nothing
pawpulse discover -o targets.yaml                 # pick interactively
pawpulse discover -o targets.yaml \
  --select mx-space/mx-server,yugabyte/yb-tserver --sinks betterstack,pulsetic
pawpulse discover --check --existing targets.yaml # CI: does every monitored Service have a readinessProbe
```

A DaemonSet deployment has no systemd, so on the home screen `s` and `l` show the DaemonSet status and the agent logs from every node instead: through the Kubernetes API inside a Pod, through `kubectl` outside one. `d` inside a Pod runs `pawpulse discover --dry-run` (lists Services only). The result, success or failure, appears in a panel at the bottom of the home screen: `PgUp`/`PgDn` scroll, `Esc` closes it. To open it: `kubectl -n pawpulse exec -it ds/pawpulse -- /pawpulse`.

When stdout is not a terminal (pipes, scripts) the home screen falls back to printing help. Colours respect `NO_COLOR`. The interface, prompts and most log messages are currently in Chinese.

## Configuration

### Targets (`/etc/pawpulse/targets.yaml`, or ConfigMap `pawpulse-targets`, key `targets.yaml`)

```yaml
targets:
  # Most common: the probe explains the failure when one happens
  - service: mx-space/mx-server
    probe: { type: http, port: 2333, path: /api/v3/ping }
    sinks: [betterstack, pulsetic]

  # Also keep checking that the port is reachable
  - service: example/db
    probe: { type: tcp, port: 5432, mode: always, interval: 30s, timeout: 5s }
    down_after: 2m
    sinks: [betterstack]

  # Ready-backend count only
  - service: example/worker
    sinks: [betterstack]

  # A Service scaled by KEDA where you still want an alert when it is idle and scaled to zero
  - service: example/gateway
    scaled_to_zero: down
    sinks: [betterstack]
```

| Field | Default | Meaning |
|---|---|---|
| `service` | required | `namespace/name` |
| `sinks` | required | `betterstack`, `pulsetic`, `gatus`; at least one |
| `down_after` | `90s` | How long the target must stay unhealthy before it goes Down. `0s` is allowed |
| `scaled_to_zero` | `up` | What to report when KEDA has scaled the idle Service to zero. `up`: healthy. `down`: unhealthy, reported Down after `down_after`. Only applies to Services scaled by KEDA; see [KEDA scale to zero](#keda-scale-to-zero) |
| `probe` | none | Optional. Without it, only the ready-backend count is used |
| `probe.type` | required | `http` or `tcp` |
| `probe.port` | required | The **Pod port** (targetPort), not the Service port |
| `probe.path` | — | `http` only, required |
| `probe.scheme` | `http` | `http` or `https` (certificates are not verified) |
| `probe.mode` | `on_failure` | `on_failure`: runs only when the ready count is zero and never decides health. `always`: runs every interval, decides health, and produces latency metrics |
| `probe.interval` | `30s` | The evaluation interval, in `always` mode only |
| `probe.timeout` | `5s` | Must be shorter than `interval` |

Unknown fields are rejected. Changes to the ConfigMap are picked up automatically; if the new content is invalid, the previous configuration stays in effect and an error is logged.

You don't have to edit the file to change `scaled_to_zero`; the command line and the panel can both set it:

```sh
pawpulse target list                                             # current settings of every Service
sudo pawpulse target set example/gateway --scaled-to-zero down   # report Down when KEDA scales it to zero
sudo pawpulse target set example/gateway --scaled-to-zero up     # back to the default: report Up
```

By default this edits the file the daemon reads, and takes effect within 10 seconds. Use `-f` to edit another file (for example a ConfigMap manifest, which you then `kubectl apply` yourself). The panel has the same switch in the Services table on the Overview page.

### Heartbeat URLs (`/etc/pawpulse/heartbeats.yaml`, or Secret `pawpulse-heartbeats`, key `heartbeats.yaml`)

```yaml
heartbeats:
  mx-space/mx-server:
    betterstack: https://incidents.betterstack.com/api/v1/heartbeat/<TOKEN>
    pulsetic: <PULSETIC_HEARTBEAT_URL>
    gatus: https://<GATUS>/api/v1/endpoints/<KEY>/external
metrics:                # optional: push metrics
  betterstack:
    host: <INGESTING_HOST>
    token: <SOURCE_TOKEN>
gatus:                  # required when the gatus sink is used
  token: <TOKEN>
```

Keys must match `service` in the targets (`pawpulse check` verifies this). The file is checked every 60 seconds and reloaded when it changes.

A `gatus` URL is the push address of an [external endpoint](https://github.com/TwiN/gatus#external-endpoints) in Gatus. `<KEY>` is its `group` and `name` joined by `_`, with `/`, spaces and the like turned into `-`: group `pawpulse` and name `mx-space/mx-server` give `pawpulse_mx-space-mx-server`. `gatus.token` is those endpoints' `token`, one for all Services, sent as `Authorization: Bearer`. Give the endpoints a `heartbeat.interval` in Gatus (say `5m`) so that an agent or node gone silent alerts too.

### Environment variables for `pawpulse run`

Under systemd these live in `/etc/pawpulse/pawpulse.env`; run `sudo pawpulse service restart` after editing.

| Variable | Default | Meaning |
|---|---|---|
| `NODE_NAME` | lower-cased hostname | This node's name; must match `kubectl get nodes`. The DaemonSet injects `spec.nodeName` |
| `CLUSTER` | required | Cluster name, used as a metric tag |
| `KUBECONFIG` | — | kubeconfig used to reach the cluster; when unset, the in-cluster ServiceAccount |
| `TARGETS_FILE` | — | Read targets from a local file. When unset, watch the ConfigMap below |
| `NODE_IP` | — | Node IP |
| `POD_NAMESPACE` | `pawpulse` | Namespace of the targets ConfigMap (when `TARGETS_FILE` is unset) |
| `TARGETS_CONFIGMAP` | `pawpulse-targets` | ConfigMap name |
| `HEARTBEATS_FILE` | `/etc/pawpulse/secret/heartbeats.yaml` | Path of the heartbeats file |
| `LOG_FORMAT` | `json` | `json` or `text` |

## What gets reported

| State | Better Stack | Pulsetic | Gatus |
|---|---|---|---|
| Up | `GET <heartbeat URL>` | `GET <heartbeat URL>` | `POST <URL>?success=true` |
| Down | `<heartbeat URL>/fail` with the failure reason | Heartbeats stop; Pulsetic alerts on the missed heartbeat | `POST <URL>?success=false&error=<failure reason>` |
| No backend Pods, not scaled by KEDA (or KEDA not detected) | same as Down after `down_after`, with the reason `no backend pods: service is not scaled to zero by KEDA` | same as Down | same as Down |
| Scaled to zero by KEDA while idle, `scaled_to_zero: up` (default) | same as Up | same as Up | same as Up |
| Scaled to zero by KEDA while idle, `scaled_to_zero: down` | same as Down after `down_after`, with the reason `scaled to zero: service has no backend pods` | same as Down | same as Down |
| No backend Pods, and KEDA's status says there should be some | same as Down after `down_after`, with the reason `no backend pods: <KEDA's explanation>` | same as Down | same as Down |
| Unknown / all Pods are on other nodes | nothing | nothing | nothing |

No node "owns" a Service that has no Pods, so in that case the agent on every node reports.

### KEDA scale to zero

KEDA support is a built-in optional module that needs no configuration. At startup, and every minute after that, the agent checks whether the cluster has the KEDA and HTTP Add-on CRDs; the module turns on only when they exist and the agent may read them. Otherwise it stays out of the way and a Service with no backend Pods is always treated as a failure. `pawpulse check` tells you whether it is on.

A Service counts as scaled by KEDA when both are true: an `InterceptorRoute` (`http.keda.sh/v1beta1`) names it in `spec.target.service`, and a `ScaledObject` in the same namespace has a trigger whose `metadata.interceptorRoute` names that route.

When such a Service has no backend Pods:

| KEDA status | Verdict |
|---|---|
| Idle or cooling down (`Active=False`), or paused by a person (`Paused=True`) | Idle scale-down; reported according to `scaled_to_zero`, healthy by default |
| `Active=True`: there are requests and KEDA wants Pods, but none exist (Pods blocked by a quota or an admission policy, or the wake-up failed) | Failure |
| The `ScaledObject` has `Ready=False` (for example its target workload was deleted) | Failure |
| The `InterceptorRoute` has `Ready=False` | Failure |
| The HTTP Add-on's interceptor has no ready Pod anywhere in the cluster (requests cannot arrive, the Service will not be woken, and KEDA still shows it as idle) | Failure |
| The configuration does not allow zero (`minReplicaCount` above 0 without `idleReplicaCount: 0`) | Failure |

A failure still has to last `down_after` before Down is reported, which covers cold starts: as soon as a Pod exists, PawPulse goes back to judging by ready backends.

The only extra access is list and watch on `scaledobjects` in `keda.sh` and `interceptorroutes` in `http.keda.sh`; both RBAC manifests already include it. **After upgrading from an older version, apply the RBAC manifest again.** Without it KEDA support stays off and idle Services scaled to zero are reported Down.

PawPulse does not send `/fail` when it exits: restarting or upgrading the agent should not report your workloads as failing.

## Metrics

Pushed to Better Stack when `metrics.betterstack` is set (this needs a Prometheus-type source). Tags: `cluster`, `node`, `namespace`, `service`. Pod names and IPs are never used as tags.

| Metric | Meaning |
|---|---|
| `pawpulse_target_health` | 1 = Up, 0 = Down; not emitted while unknown |
| `pawpulse_target_ready_pods` / `pawpulse_target_desired_pods` | Ready / all backend Pods on this node |
| `pawpulse_target_restarts_total` | Sum of backend container restarts |
| `pawpulse_target_readiness_probe` | 1 = backends have a readinessProbe, 0 = they don't |
| `pawpulse_probe_up` / `pawpulse_probe_duration_seconds` / `pawpulse_probe_http_status` | Probe results; emitted only when a probe ran |
| `pawpulse_node_load` / `pawpulse_node_pressure_avg10` / `pawpulse_node_memory_bytes` | Node load, PSI pressure, memory |

## Security

- Read-only access: the ClusterRole can only list and watch `services`, `pods`, and `endpointslices`, plus KEDA's `scaledobjects` and `interceptorroutes` (those two rules do nothing without KEDA); the Role can only read the one ConfigMap `pawpulse-targets`, plus DaemonSets and Pod logs in the `pawpulse` namespace (for `s` and `l` on the home screen). PawPulse cannot read any Secret through the API, and does not read KEDA's `TriggerAuthentication` (heartbeat URLs arrive as a mounted volume or a local file).
- DaemonSet: the container runs as non-root (UID 65532) with a read-only root filesystem, all capabilities dropped, no hostNetwork, and no listening port.
- systemd: runs as root (node kubeconfigs are usually readable by root only) but with every capability dropped, a read-only filesystem, and no listening port; `systemd-analyze security` rates it 3.5 (OK). Use `deploy/host/rbac.yaml` to give it a read-only kubeconfig instead of the admin one.
- Heartbeat URLs and tokens never appear in logs.
- Web panel (optional): listens on loopback only and is reached through a Cloudflare Tunnel or SSH forwarding; login uses a one-time token issued on the command line. It is a separate systemd unit and does not weaken the monitoring daemon. See the [panel guide](docs/panel.en.md#security).

## Development

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

Tests need no cluster and no network access. To release, set the version in `Cargo.toml` to `X.Y.Z`, merge to `main`, and tag that commit `vX.Y.Z`. `release.yml` confirms the tag is on `main`, matches the version, and reruns the full CI; then it builds the binaries for each platform and publishes them to a GitHub Release together with `SHA256SUMS` and `install.sh`. No secrets are needed. The container image is optional: it is built and pushed only when the repository variable `IMAGE_REPOSITORY` (plus registry credentials) is set.

The panel frontend lives in `web/` (React + TanStack Router / Query). Its build output `web/dist` is committed and compiled into the binary, so `cargo build` and everyday CI never need Node; you only need it when changing `web/`:

```sh
cd web && npm ci
npm run dev:mock   # no backend, fake data
npm run build      # rebuild and commit dist after any change; web.yml checks they match
```

```
src/
  cli/home.rs        the home screen (full-screen UI when run without a subcommand)
  cli/discover.rs    the discover subcommand
  cli/check.rs       the check subcommand
  cli/service.rs     the service subcommand (systemd)
  cli/tunnel.rs      tunnel subcommand (systemd units for cloudflared and the panel)
  panel/             web panel: HTTP API, login and sessions
  host.rs            conventional paths and env file for host deployment
  discovery/         watches the cluster, builds a per-node view of each Service
  collect/           HTTP/TCP probing, node metrics
  state.rs           health state machine (pure functions)
  sink/              Better Stack, Pulsetic, Gatus, metrics push
  runtime.rs         scheduling: one evaluation loop per target
  config.rs          parsing and hot reload of targets / heartbeats
deploy/              kustomize manifests, read-only RBAC for host deployment, NetworkPolicy snippets, admission policy
scripts/             install script, read-only kubeconfig generator
.agents/             design docs, decision log, task cards (Chinese)
```

## Known limitations

- No latency metrics in the default mode: probes normally don't run, so only `mode: always` targets produce `pawpulse_probe_*`.
- The default mode cannot see "Pod is Ready but the app is broken". If a Service's readinessProbe is too shallow, switch that target to `mode: always` by hand.
- There is no per-target exemption from the readinessProbe requirement. A Service that truly cannot have one can't be monitored for now.
- KEDA support recognises only the HTTP Add-on's `InterceptorRoute` (v1beta1). The older `HTTPScaledObject`, and `ScaledObject`s that do not go through the HTTP Add-on (cron, queue and similar triggers scaling to zero), are not recognised; those Services are reported Down when they have no Pods.
- The interceptor's health is checked automatically, so you do not have to add it as a target, but it only counts while a Service is scaled to zero. It is recognised by the labels the HTTP Add-on chart puts on the interceptor's `ScaledObject`; installs that turn off interceptor autoscaling are not recognised. A broken external scaler is still invisible: requests arrive, KEDA gets no metrics, and the Service keeps being reported healthy. To get a separate alert for the interceptor, add the interceptor Service in the `keda` namespace as a target.
- Every agent watches Pods across the whole cluster. Memory use on large clusters has not been measured.

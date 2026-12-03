# PawPulse

English | [简体中文](README.md)

PawPulse is a lightweight monitoring agent that runs on every Kubernetes node (written in Rust, deployed as a DaemonSet). It decides, locally on each node, whether the Services you picked are healthy, and reports the result as heartbeats to [Better Stack](https://betterstack.com) and [Pulsetic](https://pulsetic.com).

The problem it solves: external uptime checks only see your ingress. They can't tell you that a Service has no usable backend on a particular node. PawPulse looks from inside the cluster, and you don't need to run a Prometheus stack for it.

> **Status**: all unit and end-to-end tests (with a fake prober and fake sinks) pass, but PawPulse has not yet run on a real cluster and has not sent a real request to Better Stack or Pulsetic. Go through the verification steps in the [deployment guide](docs/deploy.en.md) before relying on it.

## How it works

```
pawpulse discover (your machine)         pawpulse run (one Pod per node)
┌──────────────────────────┐          ┌─────────────────────────────────────┐
│ reads Services            │          │ watches Service / EndpointSlice / Pod│
│ you tick what to monitor  │  ──────▶ │ every 15s: count ready local backends│
│ writes a targets ConfigMap│  gitops  │ Up → heartbeat   Down → /fail+reason │
└──────────────────────────┘          │ metrics → Better Stack               │
                                      └─────────────────────────────────────┘
```

1. **Discover**: run `pawpulse discover` on your machine. It lists Services using your kubeconfig, you tick the ones to monitor, and it writes a ConfigMap manifest. It only reads the cluster and only writes a local file.
2. **Run**: `pawpulse run` in the DaemonSet reads that ConfigMap and evaluates only the targets that have backend Pods on its own node.
3. **Report**: on every state change immediately, then once every 60 seconds.

## Health rules

- **Count ready backends on this node.** Ready means the Pod's `Ready` condition is True and the Pod is not terminating, so PawPulse reuses the kubelet's readinessProbe result directly. One ready backend is enough for Up.
- **Tolerance is a duration, not a count.** The ready count must stay at zero for `down_after` (90 seconds by default) before the target goes Down. Recovery is immediate.
- **Probing is optional and by default runs only when something is wrong.** When the ready count is zero, PawPulse sends an HTTP or TCP probe to the Pods and puts the result into the failure reason (for example `connection refused in 0.01s; ready 0/2; restarts 7; oom_killed`).
- **Backends must have a readinessProbe.** For a Service without one, `discover` refuses to add it and the running agent reports it Down. Without a readinessProbe, `Ready` only means the container started.
- **Nothing is reported before the first sync**, nor for a Service with no Pods on this node.

## Quick start

You need Rust 1.94 or newer and a kubeconfig that can reach the cluster.

```sh
cargo build --release

# See what is in the cluster (read-only, writes nothing)
./target/release/pawpulse discover --dry-run

# Pick interactively and write targets.yaml (a ConfigMap manifest)
./target/release/pawpulse discover -o targets.yaml

# Non-interactive
./target/release/pawpulse discover -o targets.yaml \
  --select mx-space/mx-server,yugabyte/yb-tserver --sinks betterstack,pulsetic

# In CI: fail if any monitored Service lacks a readinessProbe
./target/release/pawpulse discover --check --existing targets.yaml
```

The interactive prompts and most log messages are currently in Chinese.

For the full rollout, see the **[deployment guide](docs/deploy.en.md)**.

## Configuration

### Targets (ConfigMap `pawpulse-targets`, key `targets.yaml`)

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
```

| Field | Default | Meaning |
|---|---|---|
| `service` | required | `namespace/name` |
| `sinks` | required | `betterstack`, `pulsetic`; at least one |
| `down_after` | `90s` | How long the target must stay unhealthy before it goes Down. `0s` is allowed |
| `probe` | none | Optional. Without it, only the ready-backend count is used |
| `probe.type` | required | `http` or `tcp` |
| `probe.port` | required | The **Pod port** (targetPort), not the Service port |
| `probe.path` | — | `http` only, required |
| `probe.scheme` | `http` | `http` or `https` (certificates are not verified) |
| `probe.mode` | `on_failure` | `on_failure`: runs only when the ready count is zero and never decides health. `always`: runs every interval, decides health, and produces latency metrics |
| `probe.interval` | `30s` | The evaluation interval, in `always` mode only |
| `probe.timeout` | `5s` | Must be shorter than `interval` |

Unknown fields are rejected. Changes to the ConfigMap are picked up automatically; if the new content is invalid, the previous configuration stays in effect and an error is logged.

### Heartbeat URLs (Secret `pawpulse-heartbeats`, key `heartbeats.yaml`)

```yaml
heartbeats:
  mx-space/mx-server:
    betterstack: https://incidents.betterstack.com/api/v1/heartbeat/<TOKEN>
    pulsetic: <PULSETIC_HEARTBEAT_URL>
metrics:                # optional: push metrics
  betterstack:
    host: <INGESTING_HOST>
    token: <SOURCE_TOKEN>
```

Keys must match `service` in the targets. The file is checked every 60 seconds and reloaded when it changes. See `deploy/base/secret.example.yaml` for a template.

### Environment variables for `pawpulse run`

| Variable | Default | Meaning |
|---|---|---|
| `NODE_NAME` | required | This node's name; the DaemonSet injects `spec.nodeName` |
| `CLUSTER` | required | Cluster name, used as a metric tag |
| `NODE_IP` | — | Node IP |
| `POD_NAMESPACE` | `pawpulse` | Namespace of the targets ConfigMap |
| `TARGETS_CONFIGMAP` | `pawpulse-targets` | ConfigMap name |
| `HEARTBEATS_FILE` | `/etc/pawpulse/secret/heartbeats.yaml` | Path of the heartbeats file |
| `LOG_FORMAT` | `json` | `json` or `text` |

## What gets reported

| State | Better Stack | Pulsetic |
|---|---|---|
| Up | `GET <heartbeat URL>` | `GET <heartbeat URL>` |
| Down | `<heartbeat URL>/fail` with the failure reason | Heartbeats stop; Pulsetic alerts on the missed heartbeat |
| Unknown / no Pods on this node | nothing | nothing |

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

- Read-only access: the ClusterRole can only list and watch `services`, `pods`, and `endpointslices`; the Role can only read the one ConfigMap `pawpulse-targets`. PawPulse cannot read any Secret through the API (heartbeat URLs arrive as a mounted volume).
- The container runs as non-root (UID 65532) with a read-only root filesystem, all capabilities dropped, no hostNetwork, and no listening port.
- Heartbeat URLs and tokens never appear in logs.

## Development

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

Tests need no cluster and no network access. To release, tag a commit that is already merged into `main` with `vX.Y.Z`. `release.yml` first confirms the commit is on `main` and reruns the full CI; only when both pass does it build and push the arm64 and amd64 images.

```
src/
  cli/discover.rs    the discover subcommand
  discovery/         watches the cluster, builds a per-node view of each Service
  collect/           HTTP/TCP probing, node metrics
  state.rs           health state machine (pure functions)
  sink/              Better Stack, Pulsetic, metrics push
  runtime.rs         scheduling: one evaluation loop per target
  config.rs          parsing and hot reload of targets / heartbeats
deploy/              kustomize manifests, NetworkPolicy snippets, admission policy
.agents/             design docs, decision log, task cards (Chinese)
```

## Known limitations

- No latency metrics in the default mode: probes normally don't run, so only `mode: always` targets produce `pawpulse_probe_*`.
- The default mode cannot see "Pod is Ready but the app is broken". If a Service's readinessProbe is too shallow, switch that target to `mode: always` by hand.
- There is no per-target exemption from the readinessProbe requirement. A Service that truly cannot have one can't be monitored for now.
- Every agent watches Pods across the whole cluster. Memory use on large clusters has not been measured.

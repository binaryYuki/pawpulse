# PawPulse host deployment guide (binary + systemd)

English | [简体中文](host.zh-CN.md)

Install PawPulse directly on the cluster nodes and let systemd manage it. No container registry is needed and nothing is deployed into the cluster. For the DaemonSet route see the [DaemonSet deployment guide](deploy.en.md).

> **What has been verified**: this whole flow has been run end to end in a "k3s container + Debian container with systemd" setup (install script, read-only kubeconfig, `discover`, `check`, the daemon sending heartbeats and `/fail`, upgrade, uninstall) against a local fake heartbeat receiver. It has not run on a production cluster and has not sent a real request to Better Stack or Pulsetic. The test node could not route to Pod IPs, so for "probe the Pods when the ready count is zero" only the fact that the probe runs and its failure reason reaches `/fail` was verified.

## How it differs from the DaemonSet

| | Host (systemd) | DaemonSet |
|---|---|---|
| Artifact | Binary from the release page | An image you build and push |
| Targets | `/etc/pawpulse/targets.yaml` on the node | ConfigMap |
| Heartbeat URLs | `/etc/pawpulse/heartbeats.yaml` on the node | Secret |
| New nodes | Install once per node | Scheduled automatically |
| When the cluster is down | The process keeps running and resumes | Depends on the kubelet |

With many nodes and an existing gitops flow the DaemonSet is less work. With a few nodes and no wish to run a registry, use the host route.

## Prerequisites

| You need | Notes |
|---|---|
| Cluster nodes running Linux with systemd | amd64 or arm64 |
| A kubeconfig on the node that reaches the cluster | k3s server nodes have `/etc/rancher/k3s/k3s.yaml`; for agent nodes see step 2 |
| A Better Stack and/or Pulsetic account | To create heartbeats |

The agent on a node only evaluates Services whose backend Pods run **on that node**, so install it on every node that hosts something you want monitored.

## 1. Install

On the node:

```sh
curl -fsSL https://github.com/binaryYuki/pawpulse/releases/latest/download/install.sh \
  | sh -s -- --cluster my-cluster
```

This does the following:

1. Downloads the binary for the node's architecture, checks it against `SHA256SUMS`, and installs it as `/usr/local/bin/pawpulse`.
2. Runs `pawpulse service install --cluster my-cluster`, which
   - writes `/etc/pawpulse/pawpulse.env` (the daemon's settings) and templates for `targets.yaml` and `heartbeats.yaml`;
   - writes `/etc/systemd/system/pawpulse.service`, enables it, and starts it.

Optional flags: `--version v0.2.0` (pin a version), `--node-name <name>`, `--kubeconfig <path>`. Where GitHub is slow or unreachable, host the release files internally and point `PAWPULSE_BASE_URL=https://mirror.example/pawpulse` at them.

If you prefer not to pipe a script into a shell, the manual equivalent is:

```sh
curl -fsSLO https://github.com/binaryYuki/pawpulse/releases/latest/download/pawpulse-linux-amd64.tar.gz
curl -fsSLO https://github.com/binaryYuki/pawpulse/releases/latest/download/SHA256SUMS
sha256sum -c --ignore-missing SHA256SUMS
tar -xzf pawpulse-linux-amd64.tar.gz
sudo ./pawpulse service install --cluster my-cluster
```

**Node name**: the agent uses the node name to decide which Pods are local. It defaults to the lower-cased hostname, which is also the kubelet's default. If the name in `kubectl get nodes` differs from the hostname, pass `--node-name`. A wrong name makes the agent believe the node has no Pods: it reports nothing and logs no error. `pawpulse check` catches this.

**kubeconfig**: when not given, the installer looks for `/etc/pawpulse/kubeconfig`, then the admin kubeconfig of k3s, rke2, kubeadm, and microk8s. The file must be owned by root: the daemon runs with every capability dropped and cannot read someone else's 0600 file. If it is not, the installer stops and prints the command to fix it.

## 2. A read-only kubeconfig (agent nodes, or to avoid admin credentials)

k3s agent nodes have no admin kubeconfig, and even on server nodes a monitoring process has no need for admin rights. On a machine with `kubectl`:

```sh
kubectl apply -f deploy/host/rbac.yaml

# The argument is the apiserver address as seen FROM THE NODE:
#   k3s server node  https://127.0.0.1:6443
#   k3s agent node   https://127.0.0.1:6444
scripts/host-kubeconfig.sh https://127.0.0.1:6444 > kubeconfig
```

This ServiceAccount can only list and watch `services`, `pods`, and `endpointslices`, plus KEDA's `scaledobjects` and `interceptorroutes` (used to recognise idle scale-to-zero; they do nothing without KEDA). Copy the file to the node:

```sh
sudo install -D -m 600 -o root -g root kubeconfig /etc/pawpulse/kubeconfig
```

Then run step 1 (it prefers `/etc/pawpulse/kubeconfig`). If PawPulse is already installed: `sudo pawpulse service install --kubeconfig /etc/pawpulse/kubeconfig`. The file contains a token, so delete your local copy afterwards. To revoke it, delete the Secret `pawpulse/pawpulse-host-token`.

## 3. Choose the Services to monitor

```sh
sudo pawpulse discover -o /etc/pawpulse/targets.yaml
```

Space to tick, Enter to confirm. The daemon checks this file every 10 seconds, so changes take effect on save with no restart.

- Selecting a Service marked `✗ 未配 readinessProbe，不能纳管` (no readinessProbe) is an error. Add a readinessProbe to the workload first.
- You can edit the file by hand (`probe`, `down_after`, `scaled_to_zero`, `sinks`); see the [README](../README.en.md#configuration). Existing entries are kept as-is when you rerun `discover`.
- Several nodes can share one targets file: each node only evaluates what runs on it. Generate it on one node and copy it to the others.

`discover` uses the daemon's kubeconfig by default (including a read-only one); pass `--kubeconfig <path>` to use another. Note that `-o` is the targets file to write, not a kubeconfig.

## 4. Create heartbeats and fill in the URLs

Create one heartbeat per target per sink. For Better Stack, a 60-second period with a 90-second grace fits (the agent reports every 60 seconds). If a Service's backends span several nodes and you want each node to alert separately, create one heartbeat per node.

```sh
sudo vi /etc/pawpulse/heartbeats.yaml
```

```yaml
heartbeats:
  mx-space/mx-server:
    betterstack: https://incidents.betterstack.com/api/v1/heartbeat/<TOKEN>
    pulsetic: <PULSETIC_HEARTBEAT_URL>
metrics:                # optional
  betterstack:
    host: <INGESTING_HOST>
    token: <SOURCE_TOKEN>
```

Keys must match `service` in the targets. Keep the file at mode 0600. Changes are picked up within 60 seconds.

## 5. Preflight

```sh
sudo pawpulse check
```

It checks the env file, the cluster name, that the node name matches the cluster, that the targets and heartbeats files are valid, that every sink of every target has a URL, that the apiserver is reachable, and that each target's Service exists. It exits non-zero if anything fails.

## 6. Confirm it works

```sh
pawpulse                    # home screen: daemon state, config, readiness of each Service
pawpulse service status
pawpulse service logs       # follows the log; Ctrl-C to leave
```

The log should show one `启动探测 task` (evaluation task started) and one `健康状态变化 health=Up` (health changed) line per target, and the matching heartbeat in Better Stack / Pulsetic should go from Pending to Up within a minute.

Run a failure drill. The two cases behave differently:

If you would rather not SSH in for every config change, turn on the [web panel](panel.en.md) (`sudo pawpulse tunnel`).

- **Pods exist but none is ready** (for example a dependency is down and the readinessProbe fails): after `down_after` (90 seconds by default) Better Stack receives `/fail` with a reason such as `timeout after 2s in 2.00s; ready 0/2; restarts 0`, and Pulsetic simply stops receiving heartbeats. Recovery is immediate once a Pod is ready again.
- **The Pods were rescheduled to another node**: the agent on this node stops evaluating the Service and stops sending heartbeats, and the agent on the Pods' node takes over. If that node has no agent, the alert comes from the heartbeat timing out, so do not set the heartbeat's grace period too long.
- **Scaled to zero** (no Pod of the Service anywhere in the cluster, for example KEDA scaling an idle app down): healthy by default, so heartbeats continue and nothing alerts. To treat it as a failure, run `sudo pawpulse target set <ns/name> --scaled-to-zero down` (or change it on the panel's Overview page). After that, staying at zero for `down_after` sends `/fail` with the reason `scaled to zero: service has no backend pods`.

## Day-to-day operations

| Task | How |
|---|---|
| Add or remove a target | Rerun `sudo pawpulse discover -o /etc/pawpulse/targets.yaml`, add the heartbeat URLs, then `sudo pawpulse check` |
| Change the cluster name, node name, or log level | Edit `/etc/pawpulse/pawpulse.env`, then `sudo pawpulse service restart` |
| Upgrade | `sudo pawpulse upgrade` (check first with `pawpulse upgrade --check`). It downloads and verifies the latest release, replaces the binary, and restarts the daemon and the panel if they are running; existing config is kept. For an intranet or a mirror, set `PAWPULSE_BASE_URL`, as with the install script. Rerunning the install command from step 1 still works too. Run it on every node |
| Stop / start | `sudo pawpulse service stop` / `start` |
| Uninstall | `sudo pawpulse service uninstall`; add `--purge` to also delete `/etc/pawpulse` and the binary. Remember to pause or delete the heartbeats in Better Stack / Pulsetic |

The agent never sends `/fail` when it restarts or is upgraded. After a restart it reports only once it has observed the state again, so a brief restart does not raise a false alarm.

## Troubleshooting

| Symptom | Likely cause |
|---|---|
| `service install` cannot find a kubeconfig | The node has no admin kubeconfig (agent node). Create a read-only one as in step 2 |
| `service install` or `check` says a file is not owned by root | Run the suggested `sudo chown root:root <file>` |
| The service keeps restarting; the log says reading the kubeconfig failed | Same as above, or the kubeconfig path is wrong |
| Everything looks fine but no heartbeat arrives | The node name differs from the cluster's (`pawpulse check` reports it), or the Service has no backend on this node |
| `forbidden` in the log | The kubeconfig lacks permissions; make sure `deploy/host/rbac.yaml` is applied |
| The log reports the first sync is still incomplete after 60 seconds | The node cannot reach the apiserver address in the kubeconfig |
| A target is Down with a reason starting `no readinessProbe configured` | The backend workload has no readinessProbe |
| Editing targets has no effect | The new content failed validation and the previous config is still active. Check the log or run `sudo pawpulse check` |
| Heartbeats don't go out | Outbound 443 from the node is blocked, or the URL is wrong |
| With NetworkPolicy enforced, the probe in the reason always times out | Connections from a host process come from the node IP, so the target namespace must allow traffic from the nodes. In the default mode probes do not decide health; this only affects the wording of the failure reason |

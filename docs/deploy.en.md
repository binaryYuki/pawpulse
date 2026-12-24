# PawPulse deployment guide (DaemonSet)

English | [简体中文](deploy.zh-CN.md)

> If you would rather not maintain a container registry, install the binary directly on the nodes under systemd instead: see the [host deployment guide](host.en.md).

How to deploy PawPulse to a cluster as a DaemonSet, from scratch. The manifests are laid out for a kustomize + Flux + SOPS gitops flow. If you don't use Flux, replace "commit and wait for the sync" with `kubectl apply -k`.

> These steps have not been run end to end on a real cluster. Do not skip the verification in step 8.

## Prerequisites

| You need | Notes |
|---|---|
| A Kubernetes cluster | The admission policy (step 9, optional) needs 1.30+ |
| `kubectl` and a kubeconfig that reaches the cluster | `discover` needs list/watch on Services, Pods, and EndpointSlices |
| The `pawpulse` binary | To run `discover` locally. Use the [install script](../README.en.md#install), or build it with Rust 1.94+ |
| A container registry | To host the PawPulse image |
| A Better Stack and/or Pulsetic account | To create heartbeats |
| SOPS + age (with gitops) | To encrypt the heartbeat Secret |

## 1. Build and choose the Services to monitor

```sh
cargo build --release
./target/release/pawpulse discover --dry-run     # look first; writes nothing
./target/release/pawpulse discover -o targets.yaml
```

In the prompt, press space to tick a Service and enter to confirm. The resulting `targets.yaml` is a complete ConfigMap manifest (`pawpulse-targets`). The prompt text is currently in Chinese.

- Selecting a Service marked `✗ 未配 readinessProbe，不能纳管` ("no readinessProbe, cannot be monitored") fails. Add a readinessProbe to its workload first, then run `discover` again.
- You can edit the output by hand (`probe`, `down_after`, `scaled_to_zero`, `sinks`); see the [README](../README.en.md#configuration) for the fields. Existing entries are kept as they are when you run `discover` again.
- With several clusters, run it once per cluster and keep one file each.

## 2. Create the heartbeats

Create one heartbeat per target per platform and note each URL.

- **Better Stack**: Uptime → Heartbeats → create. A 60-second period with a 90-second grace is a good fit (PawPulse reports every 60 seconds).
- **Pulsetic**: create a heartbeat monitor, also with a 60-second period.
- **Metrics (optional)**: in Better Stack Telemetry, create a source of type **Prometheus** and note its ingesting host and source token.

> On multi-node clusters: the agent on every node reports to the same heartbeat URL. One node going Down sends `/fail` while the others keep sending Up. If a Service's backends are spread over several nodes, decide whether that is the alerting behavior you want.

## 3. Fill in the heartbeat Secret

Start from `deploy/base/secret.example.yaml`. Create one per cluster in your gitops repository and replace the placeholders with the values from step 2:

```yaml
apiVersion: v1
kind: Secret
metadata:
  name: pawpulse-heartbeats
  namespace: pawpulse
type: Opaque
stringData:
  heartbeats.yaml: |
    heartbeats:
      mx-space/mx-server:
        betterstack: https://incidents.betterstack.com/api/v1/heartbeat/<TOKEN>
        pulsetic: <PULSETIC_HEARTBEAT_URL>
    metrics:                # remove this block if you don't push metrics
      betterstack:
        host: <INGESTING_HOST>
        token: <SOURCE_TOKEN>
```

Keys under `heartbeats` must match `service` in the targets exactly. If a target has no URL here, the agent logs a warning and skips reporting for it. Copy each heartbeat URL exactly as the platform shows it.

Encrypt before committing:

```sh
sops --encrypt --in-place heartbeats-<cluster>.secret.yaml
```

**Never commit the plaintext.** Without SOPS, `kubectl apply -f` the file directly and delete the local copy.

## 4. Publish the image

On a tag, `release.yml` publishes the binaries and also builds and pushes the image to the repository's own GitHub Container Registry, `ghcr.io/<owner>/<repo>` in lower case, with the workflow's `GITHUB_TOKEN`: nothing to configure. The package starts private; to pull it without credentials, make it Public in the package's settings.

To push to another registry instead, configure these in the GitHub repository:

| Kind | Name | Example |
|---|---|---|
| Variable | `IMAGE_REPOSITORY` | `registry.example.com/org/pawpulse` |
| Variable | `REGISTRY_HOST` | `registry.example.com` |
| Secret | `REGISTRY_USERNAME`, `REGISTRY_PASSWORD` | |

Then tag a commit that is **already merged into `main`** (the tag must match the version in `Cargo.toml`):

```sh
git tag v0.2.0 && git push origin v0.2.0
```

`release.yml` checks that the tagged commit is on `main`, that the tag matches the version, and that the full CI passes. Only then does it build and push `linux/arm64` and `linux/amd64` images, tagged with the version (`0.1.0`) and `sha-<short hash>`. It never pushes `latest`.

You can also build locally:

```sh
docker buildx build --platform linux/arm64,linux/amd64 \
  -t registry.example.com/org/pawpulse:0.1.0 --push .
```

## 5. Prepare the overlay

There is one directory per cluster under `deploy/overlays/`; the repository ships `cluster1` and `lon1` as examples. Copy one and edit its `kustomization.yaml`:

```yaml
images:
  - name: pawpulse
    newName: registry.example.com/org/pawpulse   # your real image
    newTag: 0.1.0                                # a fixed version, never latest
patches:
  - target: { kind: DaemonSet, name: pawpulse }
    patch: |-
      ...
                  - name: CLUSTER
                    value: my-cluster            # cluster name; becomes a metric tag
```

Render it locally to check:

```sh
kubectl kustomize deploy/overlays/my-cluster
```

If the registry is private and the nodes have no credentials for it, also create a Secret of type `kubernetes.io/dockerconfigjson` and add `imagePullSecrets` to the `pawpulse` ServiceAccount in the overlay. Otherwise the Pods stay in `ImagePullBackOff`.

## 6. NetworkPolicy (if the cluster enforces network policies)

PawPulse probes Pod IPs directly. If a target's namespace restricts ingress and doesn't allow `pawpulse`, probes time out.

Work through the checklist in `deploy/netpol/README.md`:

- `pawpulse-ns.yaml`: replace `REPLACE_ME_NODE_CIDR` with your node CIDR, and check the apiserver port, Pod CIDR, and Service CIDR.
- `allow-from-pawpulse.snippet.yaml`: **merge it only into namespaces that already restrict ingress**. Creating an ingress policy in a namespace that had none cuts off all its other inbound traffic.

Skip this step if the cluster doesn't enforce NetworkPolicy.

## 7. Deploy

Put these into the gitops repository and commit:

- `deploy/base` and your overlay
- `targets.yaml` from step 1
- the encrypted Secret from step 3
- the NetworkPolicies from step 6, if needed

Wait for Flux to sync. Without gitops:

```sh
kubectl apply -k deploy/overlays/my-cluster    # creates the namespace
kubectl apply -f heartbeats-my-cluster.secret.yaml
kubectl apply -f targets.yaml
```

**Ordering**: the DaemonSet depends on the Secret `pawpulse-heartbeats`. Without it, Pods stay in `ContainerCreating` and recover on their own once the Secret exists.

## 8. Verify

```sh
# One Pod per node, all Running
kubectl -n pawpulse get ds,pod -o wide

# No "forbidden" and no missing-heartbeat-URL warnings in the logs
kubectl -n pawpulse logs ds/pawpulse | head -50

# Memory below the 64Mi limit
kubectl -n pawpulse top pod

# Permission check: must not be able to read Secrets
kubectl auth can-i --as=system:serviceaccount:pawpulse:pawpulse get secrets -A   # expect: no
```

Then confirm:

1. The heartbeats in Better Stack / Pulsetic change from Pending to Up within a minute or two.
2. **Run a failure drill**: pick an unimportant target and make its readinessProbe fail (for example by stopping something it depends on). After about 90 seconds you should get an alert whose reason includes `ready 0/N`. After you restore it, the heartbeat should return to Up. Scaling it to 0 replicas by hand alerts as well, with a reason starting `no backend pods:`; only a Service that KEDA scaled to zero while idle counts as healthy by default (see the [README](../README.en.md#keda-scale-to-zero)).
3. If metrics are configured, `pawpulse_target_health` is queryable in Better Stack.

## 9. Enforce readinessProbes (optional)

At runtime, PawPulse already reports a target without a readinessProbe as Down. Two more layers catch it earlier:

- **CI check**: run this on a schedule or whenever targets change

  ```sh
  pawpulse discover --check --existing targets.yaml
  ```

- **Cluster admission policy**: `deploy/policy/require-readiness-probe.yaml`. By default it only warns. Switch it to `Deny` after you have fixed existing workloads and reviewed the exempt namespaces. The steps are in `deploy/policy/README.md` (Chinese).

## Day-to-day operations

| Task | How |
|---|---|
| Add or remove a target | Run `pawpulse discover -o targets.yaml` again (existing entries are pre-selected), create heartbeats for new targets, update the Secret, commit. The agent reloads without a restart |
| Change a probe or the tolerance | Edit `targets.yaml` and commit |
| Change a heartbeat URL | Update the Secret. The agent picks it up within 60 seconds, plus the kubelet's volume sync delay |
| Upgrade | Push a new tag, change `newTag` in the overlay, commit. A rolling update does not cause false Down reports |
| Uninstall | `kubectl delete -k deploy/overlays/my-cluster`. Pause or delete the heartbeats in Better Stack / Pulsetic too, or they will alert on missed heartbeats |

## Troubleshooting

| Symptom | Likely cause |
|---|---|
| Pods stuck in `ContainerCreating` | The Secret `pawpulse-heartbeats` doesn't exist |
| Pods stuck in `ImagePullBackOff` | Wrong image name or tag, or a private registry without pull credentials |
| `forbidden` in the logs | The ClusterRole / Role wasn't applied, or the ConfigMap isn't named `pawpulse-targets` |
| Heartbeat stays Pending, no errors logged | The target's backend Pods aren't on any node that runs the agent, or the key in the Secret doesn't match `service` |
| An error about the first sync 60 seconds after start | The agent can't reach the apiserver, usually because of a NetworkPolicy |
| Target is Down and the reason starts with `no readinessProbe configured` | The backend workload has no readinessProbe. Adding one clears it |
| Target is Down, the reason shows a probe timeout, but the app is fine | The target namespace's NetworkPolicy doesn't allow `pawpulse`. In the default mode the probe never decides health, so the real cause of Down is a ready count of zero |
| A ConfigMap change has no effect | The new content failed validation and the old configuration is still active. Check the logged error |
| Heartbeats aren't delivered | Outbound 443 is blocked, or the heartbeat URL is wrong |

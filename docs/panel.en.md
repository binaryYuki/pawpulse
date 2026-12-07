# Web panel and Cloudflare Tunnel

English | [简体中文](panel.zh-CN.md)

Everything you do day to day on the command line (status, picking Services, heartbeat URLs, preflight, starting and stopping the daemon, logs) is also available in a web panel. The panel only listens on loopback. There are two ways to reach it:

- **Cloudflare Tunnel** (`pawpulse tunnel`): no inbound port to open, useful when you have no SSH at hand;
- **SSH port forwarding**: never touches the public internet.

The panel is optional and the monitoring daemon does not depend on it. Turn it off when you are done.

> **What has been verified**: login, access control, reads and writes on every page, `tunnel` install / on / off / removal, and the quick mode (`--quick`) through the real Cloudflare network, all in a k3s container plus a Debian container with systemd. **The fixed-hostname mode (a tunnel token from a Cloudflare account) has not been tested against a real account**; only the generated units and config were checked.

## Turning it on

On a node that already runs PawPulse (see the [host deployment guide](host.en.md)):

```sh
sudo pawpulse tunnel
```

The wizard asks which mode to use:

| | Fixed hostname | Quick address |
|---|---|---|
| Needs | A Cloudflare account with your domain on it | Nothing |
| Address | A hostname you choose | A random `*.trycloudflare.com`, new each time |
| Starts on boot | Yes | No |
| Good for | Long-term use behind Cloudflare Access | Configure once, then turn off |

For a **fixed hostname**, prepare the tunnel in Cloudflare first:

1. [Zero Trust dashboard](https://one.dash.cloudflare.com) → Networks → Tunnels → Create a tunnel, type Cloudflared;
2. after saving, the page shows an install command; the `eyJ…` string in it is the token (pasting the whole command works too);
3. add a Public Hostname: any hostname you like, Service `HTTP`, `127.0.0.1:7781`.

If the node has no `cloudflared`, the wizard offers to download it from Cloudflare's official release page into `/usr/local/bin/cloudflared`. Cloudflare publishes no checksum file, so integrity rests on TLS to github.com; install it yourself first if that matters to you.

The wizard ends by printing a **one-time login link**:

```
https://pawpulse.example.com/login#3f9c…
```

- it is shown once; only its hash is stored on disk;
- it works once, and expires after 10 minutes if unused;
- after login the browser holds a 12-hour session. All sessions end when the panel restarts or is turned off.

To skip the questions in a script:

```sh
sudo pawpulse tunnel --quick --yes
sudo pawpulse tunnel --token-file ./token.txt --hostname pawpulse.example.com
```

## Commands

| Command | What it does |
|---|---|
| `sudo pawpulse tunnel token` | Issue another one-time login link (replaces an unused one) |
| `pawpulse tunnel status` | Mode, public address, state of both units |
| `sudo pawpulse tunnel off` | Stop the tunnel and the panel; the public entry point disappears at once. Config is kept |
| `sudo pawpulse tunnel on` | Start again and print a new login link |
| `sudo pawpulse tunnel off --purge` | Stop and delete the tunnel config (including the Cloudflare token) and both units |
| `pawpulse tunnel logs` | cloudflared logs |

The panel's Tunnel page has a button that does the same as `tunnel off`; the panel stops itself as well.

## Without the public internet: SSH port forwarding

```sh
sudo pawpulse panel &                 # or, after the wizard: sudo systemctl start pawpulse-panel
sudo pawpulse tunnel token            # prints a local link when there is no tunnel
ssh -L 7781:127.0.0.1:7781 <server>   # on your own machine, then open the link
```

## What is in the panel

| Page | Command it mirrors |
|---|---|
| Overview | the `pawpulse` home screen |
| Dashboard · Monitored Services | no CLI equivalent: status breakdown of monitored Services, load of this node, a service map (Service → workload → Pods → heartbeat sinks), a status timeline of the last hour, and the Services that need attention |
| Dashboard · Whole cluster | no CLI equivalent: the whole cluster whether or not it is monitored — nodes, every Pod (laid out by node), Deployments / StatefulSets / DaemonSets / Jobs, resource utilization, warning events and unhealthy workloads |
| Services | `pawpulse discover` |
| Heartbeat URLs | editing `heartbeats.yaml` |
| Preflight | `pawpulse check` |
| Daemon | `pawpulse service start / stop / restart / logs`, plus "升级版本" (upgrade), which is `pawpulse upgrade` |
| Tunnel | `pawpulse tunnel status / off` |

The whole-cluster view needs a little more read access than the daemon. With the read-only identity from `deploy/host/rbac.yaml` the panel can only see Services and Pods by default, so nodes, workloads and events are left blank with a note about the missing permission; to grant it, run `kubectl apply -f deploy/host/rbac-cluster-view.yaml` (read-only `list` only, no secrets). An admin kubeconfig needs nothing extra. Actual CPU and memory usage of nodes comes from metrics-server; without it only what Pods request is shown. The data is fetched when the page is open and cached for 10 seconds.

Left out on purpose: installing, uninstalling (`service install` / `uninstall`) and editing `pawpulse.env`. They either rewrite the unit or are destructive, so they stay on the command line.

The upgrade button can only install the latest release from the official repository: the endpoint takes no version or download address, and the download must pass a SHA-256 check. The upgrade runs outside the panel in a transient unit (`pawpulse-upgrade`). When it finishes, the daemon and the panel both restart and you have to sign in to the panel again; if it fails the version is unchanged, and the log is under "升级" on the daemon page.

Two differences from editing by hand:

- Saving targets or a heartbeat URL **rewrites the whole file; comments are not kept**. Hand-written `probe`, `down_after` and similar fields on existing targets are preserved. The Services table on the Overview page lets you choose, per Service, whether being scaled to zero by KEDA while idle is reported as healthy or as a failure (`scaled_to_zero`); that also rewrites the file. Services that KEDA does not scale show "不适用" (not applicable) in that column, because having no Pods is always a failure for them.
- A saved heartbeat URL is only ever shown masked (host plus the last 4 characters). It cannot be read back, only replaced or cleared.

## Security

- The panel refuses to listen on anything but loopback.
- Every state-changing request needs a custom header; the session cookie is `HttpOnly` and `SameSite=Strict`, plus `Secure` when it arrives through the tunnel.
- The login token sits after the `#` in the link, so it is never sent to a server and never lands in Cloudflare's or any proxy's access logs.
- cloudflared runs as a transient unprivileged systemd user with no capabilities. The Cloudflare tunnel token lives in `/etc/pawpulse/tunnel.env` (root, 0600) and is read by systemd before privileges are dropped.
- The panel runs as root because it writes `/etc/pawpulse` and calls `systemctl`; the filesystem is read-only except `/etc/pawpulse`. It is a separate unit from the monitoring daemon, whose hardening is unchanged.
- **Whoever holds a panel session can change the monitoring config and stop monitoring.** In fixed-hostname mode, put a Cloudflare Access policy (for example email verification) in front and treat the login token as the second factor. Run `tunnel off` when you are not using it.

## Troubleshooting

| Symptom | Likely cause |
|---|---|
| The link says it is invalid, used or expired | Links work once and last 10 minutes; run `sudo pawpulse tunnel token` again |
| Fixed hostname shows a Cloudflare 502 / 1033 | The Public Hostname's Service does not point at `http://127.0.0.1:7781`, or the tunnel is not connected (`pawpulse tunnel logs`) |
| The quick-address link does not open (name not resolved) | DNS for a freshly assigned address takes a few tens of seconds; wait and reload. If your machine cached the negative answer, switch networks or wait for it to expire |
| The wizard hangs waiting for a quick address | The node has no outbound access, or trycloudflare is temporarily unavailable; see `pawpulse tunnel logs` |
| The panel keeps showing the cluster as failed | The panel uses the daemon's kubeconfig; `sudo pawpulse check` gives the reason |
| Saving on the Services page says targets come from a ConfigMap | The daemon on this node has no `TARGETS_FILE` (the DaemonSet setup); the panel only manages local files |

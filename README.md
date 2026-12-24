# PawPulse

<img alt="截屏2026-12-07 17 11 54" src="https://github.com/user-attachments/assets/257fc6fe-5ce3-4e4d-8eb4-2dd8335600a7" />



[English](README.en.md) | 简体中文

PawPulse 是一个跑在 Kubernetes 每个节点上的轻量监控 agent（Rust 编写，单个静态二进制）。可以直接装在节点上由 systemd 管理，也可以用 DaemonSet 部署。它在节点本地判断你选中的 Service 是否健康，并把结果以心跳的形式上报给 [Better Stack](https://betterstack.com)、[Pulsetic](https://pulsetic.com) 或自建的 [Gatus](https://github.com/TwiN/gatus)。

它解决的问题：外部拨测只能看到入口，看不到集群内部某个 Service 在某个节点上已经没有可用后端。PawPulse 从集群内部看，并且不需要在集群里再部署一套 Prometheus。

> **状态**：production

## 工作方式

```
pawpulse discover                      pawpulse run（每个节点一个）
┌──────────────────────────┐          ┌────────────────────────────────────┐
│ 读集群里的 Service        │          │ watch Service / EndpointSlice / Pod │
│ 你勾选要监控的             │  ──────▶ │ 每 15s 评估本节点上的就绪后端数       │
│ 生成 targets ConfigMap    │  gitops  │ Up → 心跳    Down → /fail + 原因     │
└──────────────────────────┘          │ 指标 → Better Stack                 │
                                      └────────────────────────────────────┘
```

1. **发现**：运行 `pawpulse discover`，它用 kubeconfig 列出 Service，你勾选要监控的，生成一份 targets 文件。它只读集群、只写本地文件。
2. **运行**：每个节点上的 `pawpulse run` 读这份 targets（本地文件或 ConfigMap），只评估后端 Pod 在本节点上的 target。
3. **上报**：状态变化时立即上报，之后每 60 秒上报一次。

## 健康判定规则

- **看本节点的就绪后端数。** 就绪 = Pod 的 `Ready` 条件为 True 且没有在终止，也就是直接复用 kubelet 的 readinessProbe 结果。至少 1 个就绪就是 Up。
- **容忍的是时间，不是次数。** 就绪数持续为零超过 `down_after`（默认 90 秒）才判 Down；恢复后立即 Up。
- **探测是可选的，默认只在出事时运行。** 就绪数为零时，PawPulse 才对 Pod 发起 HTTP/TCP 探测，把结果写进失败原因（例如 `connection refused in 0.01s; ready 0/2; restarts 7; oom_killed`）。
- **后端必须配置 readinessProbe。** 没配的 Service，`discover` 拒绝纳管，运行时报 Down。原因是没有 readinessProbe 时 `Ready` 只代表容器在跑。
- **没有后端 Pod 默认是故障，KEDA 空闲缩容除外。** Service 在全集群一个后端 Pod 都没有时，持续 `down_after` 后报 Down。集群装了 KEDA + HTTP Add-on 时，PawPulse 会自动识别由它伸缩的 Service：空闲缩到 0 照常上报 Up（可按服务改成报异常），但 KEDA 认为该有 Pod 却没有、或伸缩对象自身不正常时仍报 Down。详见 [KEDA 缩到 0](#keda-缩到-0)。
- **首次同步完成前不上报**；该 Service 的 Pod 都在别的节点上时，本节点也不上报。

## 安装

发布页提供 Linux（amd64 / arm64，静态链接）和 macOS（Apple Silicon）的二进制。安装脚本会下载对应平台的包、校验 SHA-256，装到 `/usr/local/bin`：

```sh
curl -fsSL https://github.com/binaryYuki/pawpulse/releases/latest/download/install.sh | sh -s -- --lang cn
```

界面默认是英文，`--lang cn` 装成中文。装好以后随时可以切换：

```sh
sudo pawpulse set language cn    # 切到中文；en 切回英文
pawpulse set language            # 查看当前语言
```

语言作用于命令行、首页、日志和 Web 面板。`sudo` 运行时写的是全机设置 `/etc/pawpulse/lang`，守护进程和面板也读它（在运行的要重启后才换）；不带 `sudo` 时只对当前用户生效（`~/.config/pawpulse/lang`）。环境变量 `PAWPULSE_LANG` 的优先级最高。面板右上角另有一个只影响当前浏览器的语言切换。上报给监控平台的失败原因、指标名始终是英文。

也可以从源码构建（需要 Rust 1.94+）：`cargo build --release`。

## 快速开始

### 装在集群节点上（systemd）

在**每个**要监控的节点上执行：

```sh
# 下载二进制，并安装、启动 systemd 服务
curl -fsSL https://github.com/binaryYuki/pawpulse/releases/latest/download/install.sh \
  | sh -s -- --cluster my-cluster --lang cn

# 勾选要监控的服务，写进守护进程读的那份文件（10 秒内自动生效）
sudo pawpulse discover -o /etc/pawpulse/targets.yaml

# 填入心跳 URL（60 秒内自动生效）
sudo vi /etc/pawpulse/heartbeats.yaml

# 体检：配置是否齐全、节点名对不对、集群连不连得上
sudo pawpulse check
```

完整步骤（只读 kubeconfig、多节点分发配置、升级与卸载）见 **[宿主机部署教程](docs/host.zh-CN.md)**。

不想每次都 SSH 上去改配置的话，可以打开 **[Web 管理面板](docs/panel.zh-CN.md)**：`sudo pawpulse tunnel`。

### 用 DaemonSet 部署

需要自己构建并推送镜像，清单在 `deploy/`，流程见 **[DaemonSet 部署教程](docs/deploy.zh-CN.md)**。

## 命令

| 命令 | 作用 |
|---|---|
| `pawpulse` | 不带子命令：打开首页，查看守护进程状态、配置是否齐全、各 Service 的就绪情况 |
| `pawpulse discover` | 列出集群里的 Service，勾选后生成 targets 文件 |
| `pawpulse check` | 体检：校验 targets 与心跳文件是否对得上、节点名是否与集群一致、集群连通性；有失败项时非零退出 |
| `pawpulse target list` / `set` | 查看、调整已纳管服务的设置，例如 `pawpulse target set <ns/name> --scaled-to-zero down` |
| `pawpulse service install` | 安装为 systemd 服务并启动（可重复执行，用于升级；已有配置保留） |
| `pawpulse upgrade` | 升级到最新发布的版本：下载当前平台的包、校验 SHA-256、替换二进制，并重启在跑的守护进程和面板。`--check` 只检查；`--version v0.3.1` 装指定版本（可降级）；`--no-restart` 不重启。面板「守护进程」页的「升级版本」按钮做的是同一件事 |
| `pawpulse set language <en\|cn>` | 切换界面语言（默认英文）。不带值时显示当前语言 |
| `pawpulse service status` / `logs` / `start` / `stop` / `restart` / `uninstall` | 守护进程的日常管理 |
| `pawpulse run` | 前台运行 agent，守护进程和 DaemonSet 执行的就是它 |
| `pawpulse tunnel` | 用 Cloudflare Tunnel 把 Web 管理面板放到公网（向导）；`on` / `off` / `status` / `token` / `logs` 管理它 |
| `pawpulse panel` | 运行 Web 管理面板（只监听本机，通常由 `tunnel` 配好的 systemd 单元启动） |

`discover` 的常用写法：

```sh
pawpulse discover --dry-run                       # 只看，不写文件
pawpulse discover -o targets.yaml                 # 交互式勾选
pawpulse discover -o targets.yaml \
  --select mx-space/mx-server,yugabyte/yb-tserver --sinks betterstack,pulsetic
pawpulse discover --check --existing targets.yaml # CI：已纳管的服务都配了 readinessProbe 吗
```

DaemonSet 部署下没有 systemd，首页的 `s`、`l` 改为显示 DaemonSet 状态和各节点 agent 的日志：在 Pod 里直接请求 Kubernetes API，在 Pod 外执行 `kubectl`。`d` 在 Pod 里改为 `pawpulse discover --dry-run`（只列出 Service）；结果不论成败都显示在首页下方的面板里，`PgUp`/`PgDn` 滚动，`Esc` 关闭。打开方式：`kubectl -n pawpulse exec -it ds/pawpulse -- /pawpulse`。

首页在不是终端的环境里（管道、脚本）会退回打印帮助。颜色遵守 `NO_COLOR`。

## 配置

### targets（`/etc/pawpulse/targets.yaml`，或 ConfigMap `pawpulse-targets` 的 key `targets.yaml`）

```yaml
targets:
  # 最常见：出事时用 probe 说明原因
  - service: mx-space/mx-server
    probe: { type: http, port: 2333, path: /api/v3/ping }
    sinks: [betterstack, pulsetic]

  # 除了就绪数，还要持续验证端口可达
  - service: example/db
    probe: { type: tcp, port: 5432, mode: always, interval: 30s, timeout: 5s }
    down_after: 2m
    sinks: [betterstack]

  # 只看就绪后端数
  - service: example/worker
    sinks: [betterstack]

  # 由 KEDA 伸缩、但空闲缩到 0 时也想收到告警的服务
  - service: example/gateway
    scaled_to_zero: down
    sinks: [betterstack]
```

| 字段 | 默认值 | 说明 |
|---|---|---|
| `service` | 必填 | `namespace/name` |
| `sinks` | 必填 | `betterstack`、`pulsetic`、`gatus`，至少一个 |
| `down_after` | `90s` | 不健康持续多久才判 Down，可为 `0s` |
| `scaled_to_zero` | `up` | 被 KEDA 空闲缩到 0 时上报什么。`up`：正常；`down`：异常，持续 `down_after` 后报 Down。只对由 KEDA 伸缩的 Service 起作用，见 [KEDA 缩到 0](#keda-缩到-0) |
| `probe` | 无 | 可选。省略时只看就绪后端数 |
| `probe.type` | 必填 | `http` 或 `tcp` |
| `probe.port` | 必填 | **Pod 端口**（targetPort），不是 Service 端口 |
| `probe.path` | — | 仅 `http`，必填 |
| `probe.scheme` | `http` | `http` 或 `https`（不校验证书） |
| `probe.mode` | `on_failure` | `on_failure`：只在就绪数为零时运行，不参与判定。`always`：每个周期运行并参与判定，产出延迟指标 |
| `probe.interval` | `30s` | 仅 `always` 模式下是评估周期 |
| `probe.timeout` | `5s` | 必须小于 `interval` |

配置有未知字段会被拒绝。文件（10 秒内）或 ConfigMap 更新后自动生效；新内容不合法时保留旧配置并记错误日志。本地文件既可以是纯 `targets.yaml`，也可以是 `discover` 生成的 ConfigMap 清单。

`scaled_to_zero` 不用手改文件，命令行和面板都能设：

```sh
pawpulse target list                                         # 看每个服务当前的设置
sudo pawpulse target set example/gateway --scaled-to-zero down   # 被 KEDA 缩到 0 时报异常
sudo pawpulse target set example/gateway --scaled-to-zero up     # 改回默认：报正常
```

缺省改的是守护进程在读的那份文件，10 秒内生效；用 `-f` 可以指定别的文件（例如 ConfigMap 清单，改完自行 `kubectl apply`）。面板在「总览」的服务表里有同样的开关。

### 心跳地址（`/etc/pawpulse/heartbeats.yaml`，或 Secret `pawpulse-heartbeats` 的 key `heartbeats.yaml`）

```yaml
heartbeats:
  mx-space/mx-server:
    betterstack: https://incidents.betterstack.com/api/v1/heartbeat/<TOKEN>
    pulsetic: <PULSETIC_HEARTBEAT_URL>
    gatus: https://<GATUS>/api/v1/endpoints/<KEY>/external
metrics:                # 可选：上报指标
  betterstack:
    host: <INGESTING_HOST>
    token: <SOURCE_TOKEN>
gatus:                  # 用了 gatus sink 就必填
  token: <TOKEN>
```

键必须与 targets 里的 `service` 一致（`pawpulse check` 会核对）。文件每 60 秒检查一次，变化后自动重新加载。

`gatus` 的地址是 Gatus 里一个 [external endpoint](https://github.com/TwiN/gatus#external-endpoints) 的推送地址：`<KEY>` 是它的 `group` 和 `name` 用 `_` 连起来，`/`、空格等字符换成 `-`，例如 group `pawpulse`、name `mx-space/mx-server` 的键是 `pawpulse_mx-space-mx-server`。`gatus.token` 是这些 endpoint 的 `token`，所有服务共用一个，推送时作为 `Authorization: Bearer` 发送。Gatus 那边给 endpoint 配上 `heartbeat.interval`（比如 `5m`），agent 停了、节点没了，也会因为收不到推送而告警。

### `pawpulse run` 的环境变量

systemd 部署时写在 `/etc/pawpulse/pawpulse.env`，改完执行 `sudo pawpulse service restart`。

| 变量 | 默认值 | 说明 |
|---|---|---|
| `NODE_NAME` | 小写主机名 | 本节点名，必须与 `kubectl get nodes` 一致。DaemonSet 里由 `spec.nodeName` 注入 |
| `CLUSTER` | 必填 | 集群名，作为指标标签 |
| `KUBECONFIG` | — | 访问集群用的 kubeconfig；不设时使用集群内 ServiceAccount |
| `TARGETS_FILE` | — | 从本地文件读 targets。不设时 watch 下面的 ConfigMap |
| `NODE_IP` | — | 节点 IP |
| `POD_NAMESPACE` | `pawpulse` | targets ConfigMap 所在 namespace（未设 `TARGETS_FILE` 时） |
| `TARGETS_CONFIGMAP` | `pawpulse-targets` | ConfigMap 名 |
| `HEARTBEATS_FILE` | `/etc/pawpulse/secret/heartbeats.yaml` | 心跳文件路径 |
| `LOG_FORMAT` | `json` | `json` 或 `text` |

## 上报行为

| 状态 | Better Stack | Pulsetic | Gatus |
|---|---|---|---|
| Up | `GET <心跳 URL>` | `GET <心跳 URL>` | `POST <URL>?success=true` |
| Down | `<心跳 URL>/fail`，带失败原因 | 停止发送心跳，由 Pulsetic 超时告警 | `POST <URL>?success=false&error=<失败原因>` |
| 没有后端 Pod，不由 KEDA 伸缩（或没检测到 KEDA） | 持续 `down_after` 后同 Down，原因为 `no backend pods: service is not scaled to zero by KEDA` | 同 Down | 同 Down |
| KEDA 空闲缩到 0，`scaled_to_zero: up`（默认） | 同 Up | 同 Up | 同 Up |
| KEDA 空闲缩到 0，`scaled_to_zero: down` | 持续 `down_after` 后同 Down，原因为 `scaled to zero: service has no backend pods` | 同 Down | 同 Down |
| 没有后端 Pod，而 KEDA 的状态说明不该为零 | 持续 `down_after` 后同 Down，原因为 `no backend pods: <KEDA 一侧的说明>` | 同 Down | 同 Down |
| 未知 / Pod 都在别的节点上 | 不发送 | 不发送 | 不发送 |

没有后端 Pod 时没有哪个节点"拥有"这个服务，所以每个节点上的 agent 都会上报。

### KEDA 缩到 0

KEDA 支持是内置的可选模块，不需要配置：agent 启动时（之后每分钟）检测集群里有没有 KEDA 和 HTTP Add-on 的 CRD，检测到并且有权限读才启用。没检测到时这个模块不参与，Service 没有后端 Pod 一律按故障处理。`pawpulse check` 会说明它当前是开是关。

一个 Service 算"由 KEDA 伸缩"，要同时满足：有 `InterceptorRoute`（`http.keda.sh/v1beta1`）的 `spec.target.service` 指向它，并且同 namespace 里有 `ScaledObject` 的 trigger 用 `metadata.interceptorRoute` 引用这条路由。

这样的 Service 没有后端 Pod 时：

| KEDA 的状态 | 判定 |
|---|---|
| 空闲或冷却中（`Active=False`），或被人为暂停（`Paused=True`） | 空闲缩容，按 `scaled_to_zero` 上报，默认正常 |
| `Active=True`：有请求、KEDA 认为该有 Pod，却没有（配额或准入策略导致 Pod 建不出来、唤醒失败） | 异常 |
| `ScaledObject` 的 `Ready=False`（例如目标工作负载被删） | 异常 |
| `InterceptorRoute` 的 `Ready=False` | 异常 |
| HTTP Add-on 的 interceptor 在全集群没有就绪的 Pod（请求进不来，服务不会被唤醒，而 KEDA 仍显示空闲） | 异常 |
| 配置不允许缩到 0（`minReplicaCount` 大于 0 且没有 `idleReplicaCount: 0`） | 异常 |

异常同样要持续 `down_after` 才报 Down，冷启动由它容忍：Pod 一旦创建出来，就回到按就绪后端数判定。

需要的权限只有 `keda.sh` 的 `scaledobjects` 和 `http.keda.sh` 的 `interceptorroutes` 的 list/watch，已经写在两份 RBAC 清单里。**从旧版本升级后要重新 apply RBAC 清单**，否则 KEDA 支持不会启用，空闲缩到 0 的服务会报 Down。

进程退出时不会发 `/fail`：agent 自己重启或升级不应该把业务报成故障。

## 指标

配置了 `metrics.betterstack` 后推送到 Better Stack（需要 Prometheus 类型的 source）。标签：`cluster`、`node`、`namespace`、`service`，不含 Pod 名和 IP。

| 指标 | 含义 |
|---|---|
| `pawpulse_target_health` | 1 = Up，0 = Down；未知时不上报 |
| `pawpulse_target_ready_pods` / `pawpulse_target_desired_pods` | 本节点就绪 / 全部后端 Pod 数 |
| `pawpulse_target_restarts_total` | 后端容器重启次数之和 |
| `pawpulse_target_readiness_probe` | 1 = 后端配了 readinessProbe，0 = 没配 |
| `pawpulse_probe_up` / `pawpulse_probe_duration_seconds` / `pawpulse_probe_http_status` | 探测结果，仅在探测运行时产出 |
| `pawpulse_node_load` / `pawpulse_node_pressure_avg10` / `pawpulse_node_memory_bytes` | 节点负载、PSI 压力、内存 |

## 安全

- 只读权限：ClusterRole 只能 list/watch `services`、`pods`、`endpointslices`，以及 KEDA 的 `scaledobjects`、`interceptorroutes`（没装 KEDA 时后两条不起作用）；Role 只能读 `pawpulse-targets` 这一个 ConfigMap，以及 `pawpulse` 命名空间内的 DaemonSet 和 Pod 日志（给首页的 `s`、`l` 用）。不能读任何 Secret，也不读 KEDA 的 `TriggerAuthentication`（心跳地址通过卷挂载或本地文件提供）。
- DaemonSet：容器以非 root（UID 65532）运行，根文件系统只读，丢弃全部 capabilities，不使用 hostNetwork，不监听任何端口。
- systemd：以 root 运行（节点上的 kubeconfig 通常只有 root 能读），但去掉了全部 capabilities，文件系统只读，不监听任何端口；`systemd-analyze security` 评分 3.5（OK）。不想给管理员 kubeconfig 时用 `deploy/host/rbac.yaml` 生成只读的。
- 心跳 URL 和 token 不会出现在日志里。
- Web 管理面板（可选）：只监听回环地址，经 Cloudflare Tunnel 或 SSH 转发访问；用命令行签发的一次性 token 登录。它是独立的 systemd 单元，不影响监控守护进程的加固。详见[面板文档](docs/panel.zh-CN.md#安全)。

## 开发

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

测试不需要集群，也不访问外网。发布：把 `Cargo.toml` 的版本号改成 `X.Y.Z`，合并进 `main` 后给该提交打 `vX.Y.Z` tag。`release.yml` 会确认 tag 在 `main` 上、与版本号一致并重跑完整 CI，全部通过后构建各平台二进制，连同 `SHA256SUMS` 和 `install.sh` 发布到 GitHub Release，不需要配置任何密钥。容器镜像是可选的：只有设置了仓库变量 `IMAGE_REPOSITORY`（以及仓库凭据）才会构建推送。

面板前端在 `web/`（React + TanStack Router / Query）。构建产物 `web/dist` 提交在仓库里并编进二进制，所以 `cargo build` 和日常 CI 都不需要 Node；只有改了 `web/` 才需要：

```sh
cd web && npm ci
npm run dev:mock   # 不起后端，用假数据看界面
npm run build      # 改完必须重新构建并提交 dist，web.yml 会检查两者一致
```

```
src/
  cli/home.rs        首页（不带子命令时的全屏界面）
  cli/discover.rs    discover 子命令
  cli/check.rs       check 子命令
  cli/service.rs     service 子命令（systemd）
  cli/tunnel.rs      tunnel 子命令（cloudflared 与面板的 systemd 单元）
  panel/             Web 管理面板：HTTP 接口、登录与会话
  host.rs            宿主机部署的约定路径、环境文件
  discovery/         watch 集群，生成每个 Service 的本节点视图
  collect/           HTTP/TCP 探测、节点指标
  state.rs           健康状态机（纯函数）
  sink/              Better Stack、Pulsetic、Gatus、指标推送
  runtime.rs         调度：每个 target 一个评估循环
  config.rs          targets / heartbeats 解析与热加载
deploy/              kustomize 清单、宿主机部署用的只读 RBAC、NetworkPolicy 片段、准入策略
scripts/             安装脚本、只读 kubeconfig 生成脚本
.agents/             设计文档、决策记录、任务卡
```

## 已知限制

- 默认模式下没有延迟指标：探测平时不运行，`pawpulse_probe_*` 只有 `mode: always` 的 target 才有。
- 默认模式看不到"Pod Ready 但业务坏了"：readinessProbe 写得太浅的服务需要手动改成 `mode: always`。
- 没有单个 target 的 readinessProbe 豁免开关：确实无法配探针的服务目前只能不纳管。
- KEDA 支持只认 HTTP Add-on 的 `InterceptorRoute`（v1beta1）这一种关联方式。旧的 `HTTPScaledObject`、以及不经 HTTP Add-on 的 `ScaledObject`（cron、队列等 trigger 缩到 0）都不识别，这些服务没有 Pod 时会报 Down。
- interceptor 是否健康是自动检查的，不需要把它纳管，但只在服务缩到 0 时计入；它靠 HTTP Add-on 的 chart 给 interceptor 的 `ScaledObject` 打的 label 识别，关掉了 interceptor 自动伸缩的安装识别不到。external scaler 坏了仍然看不到：请求进得来，但 KEDA 收不到指标，服务会继续报正常。想单独收 interceptor 的告警，可以把 `keda` namespace 里的 interceptor Service 纳管。
- 每个节点上的 agent 都 watch 整个集群的 Pod；大集群下的内存占用没有实测过。

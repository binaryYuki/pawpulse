# PawPulse

[English](README.en.md) | 简体中文

PawPulse 是一个跑在 Kubernetes 每个节点上的轻量监控 agent（Rust 编写，DaemonSet 部署）。它在节点本地判断你选中的 Service 是否健康，并把结果以心跳的形式上报给 [Better Stack](https://betterstack.com) 和 [Pulsetic](https://pulsetic.com)。

它解决的问题：外部拨测只能看到入口，看不到集群内部某个 Service 在某个节点上已经没有可用后端。PawPulse 从集群内部看，并且不需要在集群里再部署一套 Prometheus。

> **状态**：单元测试和端到端测试（假探测、假 sink）全部通过，但还没有在真实集群上运行过，也没有向 Better Stack / Pulsetic 发过真实请求。上线前请按[部署教程](docs/deploy.zh-CN.md)的验证步骤逐项确认。

## 工作方式

```
pawpulse discover（你的电脑）            pawpulse run（每个节点一个 Pod）
┌──────────────────────────┐          ┌────────────────────────────────────┐
│ 读集群里的 Service        │          │ watch Service / EndpointSlice / Pod │
│ 你勾选要监控的             │  ──────▶ │ 每 15s 评估本节点上的就绪后端数       │
│ 生成 targets ConfigMap    │  gitops  │ Up → 心跳    Down → /fail + 原因     │
└──────────────────────────┘          │ 指标 → Better Stack                 │
                                      └────────────────────────────────────┘
```

1. **发现**：在你的电脑上运行 `pawpulse discover`，它用本机 kubeconfig 列出 Service，你勾选要监控的，生成一份 ConfigMap 清单。它只读集群、只写本地文件。
2. **运行**：DaemonSet 里的 `pawpulse run` 读这份 ConfigMap，只评估后端 Pod 在本节点上的 target。
3. **上报**：状态变化时立即上报，之后每 60 秒上报一次。

## 健康判定规则

- **看本节点的就绪后端数。** 就绪 = Pod 的 `Ready` 条件为 True 且没有在终止，也就是直接复用 kubelet 的 readinessProbe 结果。至少 1 个就绪就是 Up。
- **容忍的是时间，不是次数。** 就绪数持续为零超过 `down_after`（默认 90 秒）才判 Down；恢复后立即 Up。
- **探测是可选的，默认只在出事时运行。** 就绪数为零时，PawPulse 才对 Pod 发起 HTTP/TCP 探测，把结果写进失败原因（例如 `connection refused in 0.01s; ready 0/2; restarts 7; oom_killed`）。
- **后端必须配置 readinessProbe。** 没配的 Service，`discover` 拒绝纳管，运行时报 Down。原因是没有 readinessProbe 时 `Ready` 只代表容器在跑。
- **首次同步完成前不上报**；本节点没有该 Service 的 Pod 时也不上报。

## 快速开始

需要 Rust 1.94 或更新版本，以及一个能访问集群的 kubeconfig。

```sh
cargo build --release

# 看看集群里有什么（只读，不写文件）
./target/release/pawpulse discover --dry-run

# 交互式勾选，生成 targets.yaml（ConfigMap 清单）
./target/release/pawpulse discover -o targets.yaml

# 不交互，直接指定
./target/release/pawpulse discover -o targets.yaml \
  --select mx-space/mx-server,yugabyte/yb-tserver --sinks betterstack,pulsetic

# CI 里检查已纳管的服务是否都配了 readinessProbe（有违规则非零退出）
./target/release/pawpulse discover --check --existing targets.yaml
```

完整上线流程见 **[部署教程](docs/deploy.zh-CN.md)**。

## 配置

### targets（ConfigMap `pawpulse-targets`，key `targets.yaml`）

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
```

| 字段 | 默认值 | 说明 |
|---|---|---|
| `service` | 必填 | `namespace/name` |
| `sinks` | 必填 | `betterstack`、`pulsetic`，至少一个 |
| `down_after` | `90s` | 不健康持续多久才判 Down，可为 `0s` |
| `probe` | 无 | 可选。省略时只看就绪后端数 |
| `probe.type` | 必填 | `http` 或 `tcp` |
| `probe.port` | 必填 | **Pod 端口**（targetPort），不是 Service 端口 |
| `probe.path` | — | 仅 `http`，必填 |
| `probe.scheme` | `http` | `http` 或 `https`（不校验证书） |
| `probe.mode` | `on_failure` | `on_failure`：只在就绪数为零时运行，不参与判定。`always`：每个周期运行并参与判定，产出延迟指标 |
| `probe.interval` | `30s` | 仅 `always` 模式下是评估周期 |
| `probe.timeout` | `5s` | 必须小于 `interval` |

配置有未知字段会被拒绝。ConfigMap 更新后自动生效；新内容不合法时保留旧配置并记错误日志。

### 心跳地址（Secret `pawpulse-heartbeats`，key `heartbeats.yaml`）

```yaml
heartbeats:
  mx-space/mx-server:
    betterstack: https://incidents.betterstack.com/api/v1/heartbeat/<TOKEN>
    pulsetic: <PULSETIC_HEARTBEAT_URL>
metrics:                # 可选：上报指标
  betterstack:
    host: <INGESTING_HOST>
    token: <SOURCE_TOKEN>
```

键必须与 targets 里的 `service` 一致。文件每 60 秒检查一次，变化后自动重新加载。模板见 `deploy/base/secret.example.yaml`。

### `pawpulse run` 的环境变量

| 变量 | 默认值 | 说明 |
|---|---|---|
| `NODE_NAME` | 必填 | 本节点名，DaemonSet 里由 `spec.nodeName` 注入 |
| `CLUSTER` | 必填 | 集群名，作为指标标签 |
| `NODE_IP` | — | 节点 IP |
| `POD_NAMESPACE` | `pawpulse` | targets ConfigMap 所在 namespace |
| `TARGETS_CONFIGMAP` | `pawpulse-targets` | ConfigMap 名 |
| `HEARTBEATS_FILE` | `/etc/pawpulse/secret/heartbeats.yaml` | 心跳文件路径 |
| `LOG_FORMAT` | `json` | `json` 或 `text` |

## 上报行为

| 状态 | Better Stack | Pulsetic |
|---|---|---|
| Up | `GET <心跳 URL>` | `GET <心跳 URL>` |
| Down | `<心跳 URL>/fail`，带失败原因 | 停止发送心跳，由 Pulsetic 超时告警 |
| 未知 / 本节点无 Pod | 不发送 | 不发送 |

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

- 只读权限：ClusterRole 只能 list/watch `services`、`pods`、`endpointslices`；Role 只能读 `pawpulse-targets` 这一个 ConfigMap。不能读任何 Secret（心跳地址通过卷挂载）。
- 容器以非 root（UID 65532）运行，根文件系统只读，丢弃全部 capabilities，不使用 hostNetwork，不监听任何端口。
- 心跳 URL 和 token 不会出现在日志里。

## 开发

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

测试不需要集群，也不访问外网。发布：给已合并进 `main` 的提交打 `vX.Y.Z` tag，`release.yml` 会先确认该提交在 `main` 上并重跑完整 CI，全部通过后才构建并推送 arm64 + amd64 镜像。

```
src/
  cli/discover.rs    discover 子命令
  discovery/         watch 集群，生成每个 Service 的本节点视图
  collect/           HTTP/TCP 探测、节点指标
  state.rs           健康状态机（纯函数）
  sink/              Better Stack、Pulsetic、指标推送
  runtime.rs         调度：每个 target 一个评估循环
  config.rs          targets / heartbeats 解析与热加载
deploy/              kustomize 清单、NetworkPolicy 片段、准入策略
.agents/             设计文档、决策记录、任务卡
```

## 已知限制

- 默认模式下没有延迟指标：探测平时不运行，`pawpulse_probe_*` 只有 `mode: always` 的 target 才有。
- 默认模式看不到"Pod Ready 但业务坏了"：readinessProbe 写得太浅的服务需要手动改成 `mode: always`。
- 没有单个 target 的 readinessProbe 豁免开关：确实无法配探针的服务目前只能不纳管。
- 每个节点上的 agent 都 watch 整个集群的 Pod；大集群下的内存占用没有实测过。

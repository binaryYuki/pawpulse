# monitor-agent 设计方案

> 来源：`/opt/catyuki-gitops/docs/monitor-agent-design.md`（cluster1 主机），2026-12-03 原样拷入。
> 这是需求的唯一来源。与本目录其它文件冲突时：`decisions.md` 里写明的偏离优先，其余以本文为准。

日期：2026-12-03　状态：设计稿，未实现

一个 Rust 写的集群内 agent：发现所有 namespace 的 Service，由人选择监控哪些，只在本节点对选中的服务做探测和采样，结果发到 Better Stack 和 Pulsetic。

## 环境前提

- cluster1 是单节点 k3s（arm64），18 个 ns、38 个 Service，metrics-server 可用。
- `cap` 和 `safeline` 有 NetworkPolicy。
- Better Stack 账号现有 1 个心跳（`blog-api-cdg1`），Telemetry source 0 个。
- 现有 `apps/cluster1/heartbeat.yaml` 是一个每分钟跑的 CronJob：mx-server HTTP ping + `pg_isready` + 心跳。

## 总体结构

```
本机 (kubeconfig)                      集群内 (DaemonSet，每节点一个)
┌──────────────────────┐              ┌────────────────────────────────────┐
│ monitor-agent        │              │ monitor-agent run                  │
│   discover           │   git/Flux   │  discovery  watch Svc/EPS/Pod      │
│ 列出 Service → 多选  │─────────────▶│  collector  探测 + kubelet + /proc │
│ → targets.yaml       │  ConfigMap   │  state      每目标一个状态机       │
└──────────────────────┘              │  sinks      心跳 / 指标            │
                                      └──────────┬─────────────────────────┘
                                                 │ 仅出站 HTTPS
                                   ┌─────────────┴─────────────┐
                                   ▼                           ▼
                             Better Stack                  Pulsetic
                          心跳 + 指标(Telemetry)          心跳 (up/down)
```

agent 不暴露任何入站端口。

## 两个平台能接什么

| | Better Stack | Pulsetic |
|---|---|---|
| 心跳 | `GET .../heartbeat/<token>`，失败可打 `/fail` 并带 body 说明原因 | `app.pulsetic.com/api/v1/heartbeat/<id>`，只查到成功 ping |
| 指标（负载/占用/延迟） | Telemetry source 可接收 | 没有指标接入，只能表达 up/down |
| API 创建心跳 | 有 | 没查到文档，可能要手动建 |

up/down 两边都能发，负载和占用只能进 Better Stack。

**待确认**：Better Stack 的指标推送接口（HTTP JSON 或 OTLP）的具体格式没有在文档里核实到，只确认了 Prometheus scrape 和 logs-to-metrics。scrape 需要公网可达的 `/metrics`，不适合集群内 agent。

## 1. 发现与选择

同一个二进制，两个子命令：

- **`monitor-agent discover`**：在本机用 kubeconfig 跑，列出所有 ns 的 Service，终端里多选，生成 `targets.yaml`（一个 ConfigMap）。提交到仓库，Flux 下发。
- **`monitor-agent run`**：集群内 DaemonSet，watch 这个 ConfigMap，热加载。

发现逻辑：

- 用 `kube-rs` 的 reflector watch `Service`、`EndpointSlice`、`Pod`，按 Service → EndpointSlice → Pod → ownerRef 关联到工作负载。
- 每个条目包含 ns、Service 名、端口、后端 Pod 数、工作负载类型，以及从 Pod `readinessProbe.httpGet` 推断出的默认探测路径。
- "只在本机"：agent 只处理 `spec.nodeName == 自己` 的 Pod，探测也从本节点发起。现在单节点等于全量，以后加节点不用改。

配置格式：

```yaml
targets:
  - service: mx-space/mx-server
    probe: { type: http, port: 2333, path: /api/v3/ping, interval: 30s }
    sinks: [betterstack, pulsetic]
  - service: yugabyte/yb-tserver
    probe: { type: tcp, port: 5433 }
    sinks: [betterstack]
```

心跳 URL 是密钥，单独放 SOPS Secret，按 `ns/service` 做 key。`discover` 可以调 Better Stack API 建心跳并把 URL 写进这个 Secret；API token 只在本机用，不进集群。Pulsetic 的心跳先手动建。

## 2. 采集

| 类别 | 数据源 | 内容 | 周期 |
|---|---|---|---|
| 探测 | 直连本节点 Pod IP，加一次 ClusterIP | HTTP：状态码、DNS/连接/TTFB/总耗时；TCP：连接耗时 | 30s |
| 可用性 | `Pod.status` | ready 数/期望数、重启次数、OOMKilled | watch 事件 |
| 节点负载 | `/proc/loadavg`、`/proc/pressure/*`、`/proc/meminfo` | load1/5/15、PSI、内存 | 15s |
| Pod 占用 | kubelet `https://$NODE_IP:10250/stats/summary` | CPU、内存 working set、网络、磁盘，按 Service 聚合 | 15s |

取舍：

- **探测默认打 Pod IP**：这才是"本机这个实例是否健康"。打 ClusterIP 只验证 Service 转发。经过 Gateway 的外部域名探测不该由集群内 agent 做。
- **用 kubelet Summary API，不用 metrics-server**：多了网络和磁盘数据，分辨率也更高。CPU 用 `usageCoreNanoSeconds` 两次采样做差。
- **直连 kubelet，不走 apiserver 代理**：RBAC 只需要 `nodes/stats` 的 get，不用给权限过大的 `nodes/proxy`。k3s 的 kubelet 证书能否用 SA 的 `ca.crt` 校验尚未验证。
- **Pod 占用可以不自己做**：Better Stack 的 Collector 已经能采集每容器的资源占用。建议先装它，agent 只做发现、探测和心跳，占用采集放到最后再决定。

## 3. 状态判定

心跳模型只有"按时 ping"和"没 ping"，所以 agent 自己决定什么时候算挂：

- 每个目标一个状态机：连续 N 次探测失败（默认 3）才算 down，恢复 1 次成功即 up。
- "健康"的定义：探测通过，并且本节点至少有 1 个 Pod ready。
- **up**：每 60s ping 一次心跳。
- **down**：Better Stack 打 `/fail`，body 里带状态码、耗时、就绪 Pod 数；Pulsetic 停止 ping，等它超时。

固有代价：agent 自己挂了，所有心跳会一起超时，产生一批事件。现在的 CronJob 也有这个性质，只是目标少。

## 4. 输出（sink）

```rust
trait Sink {
    async fn report(&self, target: &Target, state: &State, samples: &[Sample]);
}
```

- `BetterStackHeartbeat`、`PulseticHeartbeat`：只消费 up/down。
- `BetterStackMetrics`：消费全部样本（节点 load/PSI、Pod CPU/内存、探测延迟），批量推送。阈值告警在 Better Stack 的 dashboard 里配，agent 不判断。

发送失败只重试，不补传心跳；指标保留短时间缓冲。

## 5. Rust 实现

- **依赖**：`tokio`、`kube` + `k8s-openapi`、`reqwest`（rustls）、`serde`、`tracing`、`procfs`，`discover` 的多选用 `inquire`。
- **模块**：`discovery`（reflector 和关联索引）、`collect::{probe,node,kubelet}`、`state`（状态机）、`config`（ConfigMap watch）、`sink::{betterstack,pulsetic}`。模块之间用 channel 连接，每个采集器是独立 task。
- **内存**：reflector 存之前裁掉 `managedFields` 和不用的字段，38 个 Service 的规模预计 20–30Mi，limit 给 64Mi。
- **镜像**：musl 静态编译，必须出 arm64（cluster1 是 arm64），最好 amd64 一起出。

## 6. 部署

- 放 `apps/shared`，cluster1 和 lon1 一起生效，各集群用不同的 `cluster` 名和心跳 Secret。
- ClusterRole：`services`、`pods`、`endpointslices` 的 list/watch，加 `nodes/stats` 的 get。
- NetworkPolicy：`cap` 和 `safeline` 如果限制了入站，要放行 agent 所在 ns，否则探测会全部超时。
- 镜像用固定 tag，不用 `:latest`。

## 7. 与现有 CronJob 的关系

`heartbeat` CronJob 做的是 mx-server 的 HTTP ping 加 `pg_isready`，对应上面配置示例里的两个目标，可以并进来。区别是 TCP 探测比 `pg_isready` 弱，只验证端口通，不验证数据库接受连接。

## 实现顺序

1. `discover` + ConfigMap 格式 + 集群内发现。
2. 探测 + 状态机 + 两个心跳 sink。
3. 替换掉 `heartbeat` CronJob。
4. 指标 sink（先确认 Better Stack 推送格式）；节点负载。
5. kubelet 占用采集（如果 Better Stack Collector 不够用）。

## 待确认事项

- Better Stack 指标推送接口的格式。
- Pulsetic 是否有创建心跳的 API、是否有显式上报失败的端点。
- k3s kubelet 10250 的证书能否用 ServiceAccount 的 `ca.crt` 校验。

## 参考

- [Better Stack: Cron and heartbeat monitor](https://betterstack.com/docs/uptime/cron-and-heartbeat-monitor/)
- [Pulsetic: How to Set Up a Heartbeat](https://help.pulsetic.com/article/478-how-to-set-up-a-heartbeat-monitor)
- [Pulsetic: Heartbeats](https://help.pulsetic.com/article/477-heartbeats)
- [Pulsetic: Cron job monitoring](https://pulsetic.com/cron-job-monitoring/)

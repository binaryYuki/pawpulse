# 接口契约

T00 把本文落成代码（`src/model.rs` 等）。此后只有 lead 能改本文和 `src/model.rs`；其他角色发现问题写进报告的"契约变更请求"。

## 1. 仓库布局与归属

单个二进制 crate，名字 `pawpulse`。

```
Cargo.toml                 lead
src/main.rs                lead        clap：discover / run 两个子命令
src/lib.rs                 lead        pub mod 声明
src/model.rs               lead        本文 §2 §3 的全部类型
src/runtime.rs             lead        run 子命令：装配各 task 和 channel
src/config.rs              discovery   targets 解析校验 + ConfigMap watch + 心跳文件加载
src/discovery/mod.rs       discovery   reflector、对象裁剪
src/discovery/index.rs     discovery   Service→EndpointSlice→Pod→工作负载 关联
src/cli/discover.rs        discovery   discover 子命令
src/collect/mod.rs         collector
src/collect/probe.rs       collector   HTTP/TCP 探测
src/collect/node.rs        collector   /proc 采样（T10）
src/collect/kubelet.rs     collector   Summary API（T11）
src/state.rs               collector   状态机（纯函数）
src/sink/mod.rs            sinks
src/sink/betterstack.rs    sinks       心跳
src/sink/pulsetic.rs       sinks       心跳
src/sink/gatus.rs          sinks       心跳（自建 Gatus 的 external endpoint）
src/sink/metrics.rs        sinks       Better Stack 指标（T10）
tests/                     各角色只加自己模块的文件，文件名以模块名开头
Dockerfile, .github/       platform
deploy/                    platform
```

## 2. 共享类型（`src/model.rs`）

下面是语义基线。字段名和类型以此为准；derive、可见性、辅助方法由 lead 在 T00 定。

```rust
/// 序列化形式 "namespace/name"
pub struct ServiceRef { pub namespace: String, pub name: String }

pub enum ProbeKind {
    Http { port: u16, path: String, scheme: Scheme },   // scheme 默认 http
    Tcp  { port: u16 },
}
pub enum Scheme { Http, Https }          // https 探测不校验证书（目标是 Pod IP）

pub enum SinkKind { Betterstack, Pulsetic, Gatus }

pub struct Target {
    pub service: ServiceRef,
    pub probe: ProbeKind,
    pub interval: Duration,              // 默认 30s，最小 5s
    pub timeout: Duration,               // 默认 5s，必须 < interval
    pub fail_threshold: u32,             // 默认 3，最小 1
    pub sinks: Vec<SinkKind>,            // 至少 1 个
}

pub enum EndpointKind { Pod, ClusterIp }

pub struct ProbeTimings {
    pub dns: Option<Duration>,           // 直连 IP 时为 None
    pub connect: Option<Duration>,       // 连接失败时为 None
    pub ttfb: Option<Duration>,          // 仅 HTTP
    pub total: Duration,
}

pub struct ProbeResult {
    pub service: ServiceRef,
    pub endpoint: EndpointKind,
    pub addr: SocketAddr,
    pub at: SystemTime,
    pub ok: bool,
    pub http_status: Option<u16>,
    pub timings: ProbeTimings,
    pub error: Option<String>,           // 人可读，进 /fail 的 body
}

/// 仅统计本节点的 Pod
pub struct Availability {
    pub ready: u32,
    pub desired: u32,                    // 本节点上属于该 Service 的 Pod 总数
    pub restarts: u32,                   // 各容器 restartCount 之和
    pub oom_killed: bool,                // 任一容器 lastState.terminated.reason == OOMKilled
}

pub enum Health { Unknown, Up, Down }

pub struct TargetState {
    pub health: Health,
    pub since: SystemTime,               // 进入当前 health 的时间
    pub consecutive_failures: u32,
    pub last_probe: Option<ProbeResult>, // 最近一次 Pod 端点探测
    pub availability: Availability,
    pub reason: Option<String>,          // Down 时必填
}

pub enum MetricKind { Gauge, Counter }

pub struct Sample {
    pub name: &'static str,              // 取值见 §5
    pub kind: MetricKind,
    pub value: f64,
    pub tags: BTreeMap<&'static str, String>,
    pub at: SystemTime,
}
```

HTTP 探测成功的定义：在 `timeout` 内收到响应且状态码在 200–399。

## 3. 模块间接口

> **健康判定模型已按 `decisions.md` D8 重做**：本文 §2 的 `Target`/`TargetState`、§3 的状态机规则和 `step` 签名、§4 的 targets 示例（`fail_threshold`）均已过时，以 `src/model.rs`、`src/state.rs` 和 `deploy/base/targets.example.yaml` 为准。
> R1 之后 `ServiceView.ports` 与 `suggested_http` 的类型、探测哪些 Pod 的规则有变，见 `decisions.md` D7。
> T00 已落地：**以 `src/model.rs` 和各模块空壳里的签名为准**。本节与代码不一致时信代码。
> `Heartbeats`、`SecretString`、`MetricsEndpoint`、`ConfigError`、`SinkError` 都定义在 `src/model.rs`。

```rust
// discovery → 其它模块
pub struct ServiceView {
    pub service: ServiceRef,
    pub cluster_ip: Option<IpAddr>,          // headless 为 None
    pub ports: Vec<u16>,
    pub local_pods: Vec<PodView>,            // 仅 spec.nodeName == 本节点
    pub workload: Option<Workload>,          // { kind: String, name: String }
    pub suggested_http: Option<(u16, String)>, // 来自 readinessProbe.httpGet：(端口, 路径)
}
pub struct PodView { pub name: String, pub ip: Option<IpAddr>, pub ready: bool,
                     pub restarts: u32, pub oom_killed: bool }

/// 发现模块对外只暴露这一个句柄；每次集群对象变化后发布新快照
pub type Snapshot = Arc<HashMap<ServiceRef, ServiceView>>;
pub fn spawn_discovery(client: kube::Client, node_name: Option<String>)
    -> tokio::sync::watch::Receiver<Option<Snapshot>>;   // node_name=None 表示不过滤（discover 用）；
                                                         // 值为 None 表示尚未完成首次同步

// config → runtime
pub fn spawn_config_watch(client: kube::Client, namespace: &str, name: &str)
    -> tokio::sync::watch::Receiver<Arc<Vec<Target>>>;
pub fn parse_targets(yaml: &str) -> Result<Vec<Target>, ConfigError>;
pub fn load_heartbeats(path: &Path) -> Result<Heartbeats, ConfigError>;   // §4

// collector
pub async fn probe_once(target: &Target, endpoint: EndpointKind, addr: SocketAddr) -> ProbeResult;
/// 纯函数，不做 IO、不读时钟
pub fn step(prev: &TargetState, probe: &ProbeResult, avail: &Availability,
            fail_threshold: u32) -> TargetState;

// sinks
#[async_trait]
pub trait Sink: Send + Sync {
    fn name(&self) -> &'static str;
    /// runtime 每 60s 对每个 target 调一次，health 变化时立即额外调一次
    async fn report_state(&self, _t: &Target, _s: &TargetState) -> Result<(), SinkError> { Ok(()) }
    /// runtime 每 15s 批量调一次
    async fn push_samples(&self, _samples: &[Sample]) -> Result<(), SinkError> { Ok(()) }
}
```

状态机规则（`step`）：

- 一次"失败" = `!probe.ok` 或 `avail.ready == 0`。
- `consecutive_failures` 达到 `fail_threshold` → `Down`，`reason` 写明状态码/错误、总耗时、`ready/desired`。
- 任一次成功（`probe.ok && avail.ready >= 1`）→ `Up`，计数清零。
- `Unknown` 只在启动后首次探测前出现；首次探测成功直接 `Up`，失败则计数，未达阈值保持 `Unknown`。
- 只有 `EndpointKind::Pod` 的探测结果进状态机。ClusterIP 探测只产生指标样本。
- 本节点没有该 Service 的 Pod（`desired == 0`）：不探测、不发心跳、不进状态机。多节点时由有 Pod 的节点负责。

心跳 sink 行为：

| health | Better Stack | Pulsetic | Gatus |
|---|---|---|---|
| Up | `GET <url>` | `GET <url>` | `POST <url>?success=true` |
| Down | `POST <url>/fail`，body = `reason`（见 decisions Q4） | 不发请求 | `POST <url>?success=false&error=<reason>`，reason 截到 1000 字节 |
| Unknown | 不发请求 | 不发请求 | 不发请求 |

Gatus 的请求带 `Authorization: Bearer <gatus.token>`；用了 gatus sink 而心跳文件没有 `gatus.token` 时，每次上报都返回错误（`check` 判失败），不发请求。

出站请求超时 10s；失败按 1s、2s、4s 重试最多 3 次后放弃本轮，不补传。target 的 `sinks` 里没列的 sink 不调用；心跳文件里缺该 target 的 URL 时记一条 warn 日志并跳过，不 panic。

## 4. 配置与密钥格式

### targets（ConfigMap `pawpulse-targets`，key `targets.yaml`）

```yaml
targets:
  - service: mx-space/mx-server
    probe: { type: http, port: 2333, path: /api/v3/ping, interval: 30s }
    sinks: [betterstack, pulsetic]
  - service: yugabyte/yb-tserver
    probe: { type: tcp, port: 5433 }
    sinks: [betterstack]
```

`probe` 下可选字段：`interval`、`timeout`（humantime 格式）、`fail_threshold`、`scheme`。未知字段报错（`deny_unknown_fields`）。重复的 `service` 报错。校验失败时 `run` 保留上一份有效配置并记 error 日志，不退出。

### 心跳（Secret `pawpulse-heartbeats`，key `heartbeats.yaml`，挂载到 `/etc/pawpulse/secret/heartbeats.yaml`）

```yaml
heartbeats:
  mx-space/mx-server:
    betterstack: https://incidents.betterstack.com/api/v1/heartbeat/XXXX
    pulsetic: https://app.pulsetic.com/api/v1/heartbeat/XXXX
  yugabyte/yb-tserver:
    betterstack: https://incidents.betterstack.com/api/v1/heartbeat/YYYY
metrics:                     # 可选，T10 起使用
  betterstack:
    host: sXXXX.eu-nbg-2.betterstackdata.com     # 示例，以 source 页面显示的为准
    token: XXXX
gatus:                       # 用了 gatus sink 时必填；每个服务的 gatus URL 是 external endpoint 的推送地址
  token: XXXX
```

`run` 每 60s 检查文件 mtime，变了就重载。URL 和 token 的 `Debug`/日志输出必须打码。

### run 的环境变量

| 变量 | 来源 | 说明 |
|---|---|---|
| `NODE_NAME` | downward API `spec.nodeName` | 必填 |
| `NODE_IP` | downward API `status.hostIP` | T11 用 |
| `POD_NAMESPACE` | downward API | 找 ConfigMap 用 |
| `CLUSTER` | 清单里写死，每集群不同 | 必填，进指标 tag |
| `HEARTBEATS_FILE` | 默认 `/etc/pawpulse/secret/heartbeats.yaml` | |
| `LOG_FORMAT` | `json`（默认）或 `text` | |

## 5. 指标名与标签

全部以 `pawpulse_` 开头。公共 tag：`cluster`、`node`。目标级指标再加 `namespace`、`service`。**不得**用 Pod 名、Pod IP 做 tag。

| 名称 | 类型 | 额外 tag | 来源 |
|---|---|---|---|
| `pawpulse_probe_up` | gauge 0/1 | `endpoint`=pod\|clusterip | T04/T10 |
| `pawpulse_probe_duration_seconds` | gauge | `endpoint`、`phase`=connect\|ttfb\|total | T04/T10 |
| `pawpulse_probe_http_status` | gauge | `endpoint` | T04/T10 |
| `pawpulse_target_health` | gauge 1=up 0=down | | T05/T10 |
| `pawpulse_target_ready_pods` | gauge | | T10 |
| `pawpulse_target_desired_pods` | gauge | | T10 |
| `pawpulse_target_restarts_total` | counter | | T10 |
| `pawpulse_node_load` | gauge | `window`=1\|5\|15 | T10 |
| `pawpulse_node_pressure_avg10` | gauge | `resource`=cpu\|memory\|io、`kind`=some\|full | T10 |
| `pawpulse_node_memory_bytes` | gauge | `state`=total\|available | T10 |
| `pawpulse_service_cpu_cores` | gauge | | T11 |
| `pawpulse_service_memory_working_set_bytes` | gauge | | T11 |
| `pawpulse_service_network_bytes_total` | counter | `direction`=rx\|tx | T11 |

同一 Service 在本节点有多个 Pod 时，探测类指标取最差值（`up` 取 min，耗时取 max），保持每个 target 一条序列。

## 6. 质量门槛（每张任务卡都适用）

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

- 库代码不用 `unwrap()`/`expect()`（测试里可以）；错误类型用 `thiserror`，`main` 用 `anyhow`。
- 日志用 `tracing`，带 `service` 字段；不打印 URL、token。
- 单元测试不访问网络和集群；HTTP 交互用 `wiremock`，时间相关逻辑用 `tokio::time::pause`。

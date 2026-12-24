//! 共享类型。契约见 `.agents/contracts.md` §2 §3，只有 lead 能改本文件。

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::str::FromStr;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use crate::tf;
use async_trait::async_trait;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

pub const DEFAULT_INTERVAL: Duration = Duration::from_secs(30);
pub const MIN_INTERVAL: Duration = Duration::from_secs(5);
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);
/// 就绪后端数持续为零（或 `mode: always` 的探测持续失败）多久才判 Down。
pub const DEFAULT_DOWN_AFTER: Duration = Duration::from_secs(90);
/// 没有持续探测时，多久评估一次就绪状态。
pub const EVAL_INTERVAL: Duration = Duration::from_secs(15);

/// 一个 Service 的引用，文本形式为 `namespace/name`。
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ServiceRef {
    pub namespace: String,
    pub name: String,
}

impl ServiceRef {
    pub fn new(namespace: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            namespace: namespace.into(),
            name: name.into(),
        }
    }
}

impl fmt::Display for ServiceRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.namespace, self.name)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceRefParseError(pub String);

impl fmt::Display for ServiceRefParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&tf!(
            "service must be in `namespace/name` form, got `{}`",
            "service 必须是 `namespace/name` 形式，得到 `{}`",
            self.0
        ))
    }
}

impl std::error::Error for ServiceRefParseError {}

impl FromStr for ServiceRef {
    type Err = ServiceRefParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let mut parts = s.split('/');
        match (parts.next(), parts.next(), parts.next()) {
            (Some(ns), Some(name), None) if !ns.is_empty() && !name.is_empty() => {
                Ok(Self::new(ns, name))
            }
            _ => Err(ServiceRefParseError(s.to_owned())),
        }
    }
}

impl Serialize for ServiceRef {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for ServiceRef {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scheme {
    #[default]
    Http,
    /// 探测目标是 Pod IP，不校验证书。
    Https,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeKind {
    Http {
        port: u16,
        path: String,
        scheme: Scheme,
    },
    Tcp {
        port: u16,
    },
}

impl ProbeKind {
    pub fn port(&self) -> u16 {
        match self {
            Self::Http { port, .. } | Self::Tcp { port } => *port,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SinkKind {
    Betterstack,
    Pulsetic,
    /// 自建的 Gatus（external endpoint），推送时带心跳文件里 `gatus.token` 的 Bearer token。
    Gatus,
}

impl SinkKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Betterstack => "betterstack",
            Self::Pulsetic => "pulsetic",
            Self::Gatus => "gatus",
        }
    }
}

/// 主动探测什么时候运行。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProbeMode {
    /// 只在本节点就绪后端数为零时运行，结果只用来说明失败原因，不参与 Up/Down 判定。
    #[default]
    OnFailure,
    /// 每个 `interval` 都运行，结果参与判定并产出延迟指标。
    /// 用于没配 readinessProbe 的服务（它们的 Ready 只代表容器在跑）。
    Always,
}

/// Service 被 KEDA 空闲缩到 0 时怎么上报。只对由 KEDA 伸缩的 Service 起作用（见 [`NoPods`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScaledToZero {
    /// 视为正常：照常上报 Up。
    #[default]
    Up,
    /// 视为异常：持续 `down_after` 后上报 Down。
    Down,
}

impl ScaledToZero {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Up => "up",
            Self::Down => "down",
        }
    }
}

impl FromStr for ScaledToZero {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "up" => Ok(Self::Up),
            "down" => Ok(Self::Down),
            other => Err(tf!(
                "unknown value `{other}`, expected up or down",
                "未知取值 `{other}`，可选 up（正常）、down（异常）"
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeSpec {
    pub kind: ProbeKind,
    pub mode: ProbeMode,
    /// `mode: always` 时的探测周期。默认 30s，最小 5s。
    pub interval: Duration,
    /// 默认 5s，必须小于 `interval`。
    pub timeout: Duration,
}

impl ProbeSpec {
    pub fn new(kind: ProbeKind) -> Self {
        Self {
            kind,
            mode: ProbeMode::default(),
            interval: DEFAULT_INTERVAL,
            timeout: DEFAULT_TIMEOUT,
        }
    }
}

/// 一个监控目标。Up/Down 默认由本节点就绪后端数决定（复用 kubelet 的 readiness 结果）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub service: ServiceRef,
    /// 可选的主动探测。
    pub probe: Option<ProbeSpec>,
    /// 不健康持续多久才判 Down。默认 90s，0 表示立即。
    pub down_after: Duration,
    /// 被 KEDA 空闲缩到 0 时上报正常还是异常。默认正常。
    pub scaled_to_zero: ScaledToZero,
    /// 至少 1 个。
    pub sinks: Vec<SinkKind>,
}

impl Target {
    /// 评估周期：持续探测时跟随探测周期，否则固定 [`EVAL_INTERVAL`]。
    pub fn eval_interval(&self) -> Duration {
        match &self.probe {
            Some(p) if p.mode == ProbeMode::Always => p.interval,
            _ => EVAL_INTERVAL,
        }
    }

    /// 探测结果是否参与 Up/Down 判定。
    pub fn probe_decides(&self) -> bool {
        self.probe
            .as_ref()
            .is_some_and(|p| p.mode == ProbeMode::Always)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EndpointKind {
    Pod,
    ClusterIp,
}

impl EndpointKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pod => "pod",
            Self::ClusterIp => "clusterip",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProbeTimings {
    /// 直连 IP 时为 None。
    pub dns: Option<Duration>,
    /// 连接失败时为 None。
    pub connect: Option<Duration>,
    /// 仅 HTTP。
    pub ttfb: Option<Duration>,
    pub total: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeResult {
    pub service: ServiceRef,
    pub endpoint: EndpointKind,
    pub addr: SocketAddr,
    pub at: SystemTime,
    pub ok: bool,
    pub http_status: Option<u16>,
    pub timings: ProbeTimings,
    /// 人可读，会进 `/fail` 的 body。
    pub error: Option<String>,
}

/// 仅统计本节点的 Pod。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Availability {
    pub ready: u32,
    /// 本节点上属于该 Service 的 Pod 总数。
    pub desired: u32,
    /// 各容器 restartCount 之和。
    pub restarts: u32,
    /// 任一容器 lastState.terminated.reason == OOMKilled。
    pub oom_killed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Health {
    Unknown,
    Up,
    Down,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetState {
    pub health: Health,
    /// 进入当前 health 的时间。
    pub since: SystemTime,
    /// 最近一次评估的时间。
    pub evaluated_at: SystemTime,
    /// 连续不健康的起点；健康时为 None。
    pub unhealthy_since: Option<SystemTime>,
    /// 最近一次 Pod 端点探测（只在探测运行过时有值）。
    pub last_probe: Option<ProbeResult>,
    pub availability: Availability,
    /// Down 时必填。
    pub reason: Option<String>,
}

impl ServiceView {
    /// 全集群没有任何后端 Pod 时返回原因分类，否则 `None`。
    pub fn no_pods(&self) -> Option<NoPods<'_>> {
        if self.total_pods > 0 {
            return None;
        }
        Some(match &self.keda {
            None => NoPods::Unmanaged,
            Some(KedaScale {
                zero_fault: Some(why),
                ..
            }) => NoPods::Fault(why),
            Some(_) => NoPods::Idle,
        })
    }

    /// 把 Pod 端口映射回 Service 端口，用于 ClusterIP 探测。找不到映射时返回 `None`。
    pub fn service_port_for(&self, pod_port: u16) -> Option<u16> {
        self.ports
            .iter()
            .find(|p| p.target_port == pod_port)
            .or_else(|| self.ports.iter().find(|p| p.port == pod_port))
            .map(|p| p.port)
    }
}

impl TargetState {
    pub fn initial(now: SystemTime) -> Self {
        Self {
            health: Health::Unknown,
            since: now,
            evaluated_at: now,
            unhealthy_since: None,
            last_probe: None,
            availability: Availability::default(),
            reason: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MetricKind {
    Gauge,
    Counter,
}

pub type Tags = BTreeMap<&'static str, String>;

#[derive(Debug, Clone, PartialEq)]
pub struct Sample {
    /// 取值见 contracts.md §5。
    pub name: &'static str,
    pub kind: MetricKind,
    pub value: f64,
    pub tags: Tags,
    pub at: SystemTime,
}

// ---------- 发现 ----------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workload {
    pub kind: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PodView {
    pub name: String,
    pub ip: Option<IpAddr>,
    pub ready: bool,
    pub restarts: u32,
    pub oom_killed: bool,
}

/// Service 的一个端口及其解析后的后端端口。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServicePort {
    /// Service（ClusterIP）上的端口。
    pub port: u16,
    /// Pod 上实际监听的端口：targetPort 解析成数字后的值，缺省等于 `port`。
    pub target_port: u16,
}

/// 由 readinessProbe.httpGet 推断出的探测建议。`port` 是 Pod 端口。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuggestedHttp {
    pub port: u16,
    pub path: String,
    pub scheme: Scheme,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceView {
    pub service: ServiceRef,
    /// headless 为 None。
    pub cluster_ip: Option<IpAddr>,
    pub ports: Vec<ServicePort>,
    /// 传入 node_name 时仅含该节点上的 Pod。
    pub local_pods: Vec<PodView>,
    /// 全集群的后端 Pod 数（不按节点过滤）。为零时的含义见 [`ServiceView::no_pods`]。
    pub total_pods: usize,
    pub workload: Option<Workload>,
    pub suggested_http: Option<SuggestedHttp>,
    /// 是否**每个**后端 Pod 都至少有一个容器配了 readinessProbe（没有后端 Pod 时为 false）。
    /// 没配时 Pod 的 Ready 只代表容器在跑，PawPulse 把它当作违规（decisions.md D9）。
    pub has_readiness_probe: bool,
    /// 由 KEDA 伸缩时为 `Some`。没检测到 KEDA、或这个 Service 不归它管时为 `None`。
    pub keda: Option<KedaScale>,
}

/// KEDA 对一个 Service 的看法（`discovery::keda` 填写，decisions.md D13）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KedaScale {
    /// 负责伸缩它的 `ScaledObject` 名（与 Service 同 namespace）。
    pub scaled_object: String,
    /// 假如此刻没有后端 Pod，这是否有问题：`None` 是空闲缩容；`Some(原因)` 是 KEDA 的状态
    /// 说明不该为零（伸缩对象不正常、不允许缩到 0、或有流量却没有 Pod）。
    pub zero_fault: Option<String>,
}

/// Service 在全集群没有后端 Pod 的三种情况。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoPods<'a> {
    /// 不由 KEDA 伸缩（或没检测到 KEDA）：没有 Pod 就是故障。
    Unmanaged,
    /// KEDA 空闲缩容：健康与否由 target 的 `scaled_to_zero` 策略决定。
    Idle,
    /// 由 KEDA 伸缩，但它的状态说明不该为零。
    Fault(&'a str),
}

pub type Snapshot = Arc<HashMap<ServiceRef, ServiceView>>;

// ---------- 密钥 ----------

/// 心跳 URL、token 等密钥。`Debug`/`Display` 一律输出 `***`。
#[derive(Clone, PartialEq, Eq)]
pub struct SecretString(String);

impl SecretString {
    pub fn new(s: impl Into<String>) -> Self {
        Self(s.into())
    }

    /// 取出明文。只在真正发请求的地方调用，结果不得进日志或错误信息。
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("***")
    }
}

impl fmt::Display for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("***")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetricsEndpoint {
    /// Better Stack source 的 ingesting host（不含协议）。测试里可以是完整的 `http://127.0.0.1:port`。
    pub host: String,
    pub token: SecretString,
}

/// 心跳文件的 `gatus` 段：gatus sink 推送时用的 Bearer token（external endpoint 的 `token`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatusSettings {
    pub token: SecretString,
}

/// 心跳文件（contracts.md §4）的解析结果。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Heartbeats {
    pub urls: HashMap<ServiceRef, HashMap<SinkKind, SecretString>>,
    pub metrics: Option<MetricsEndpoint>,
    pub gatus: Option<GatusSettings>,
}

impl Heartbeats {
    pub fn url(&self, service: &ServiceRef, sink: SinkKind) -> Option<&SecretString> {
        self.urls.get(service)?.get(&sink)
    }

    pub fn metrics(&self) -> Option<&MetricsEndpoint> {
        self.metrics.as_ref()
    }

    pub fn gatus(&self) -> Option<&GatusSettings> {
        self.gatus.as_ref()
    }
}

// ---------- 错误 ----------

#[derive(Debug)]
pub enum ConfigError {
    Parse(String),
    Invalid(String),
    Io {
        path: String,
        source: std::io::Error,
    },
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(m) => f.write_str(&tf!("failed to parse YAML: {m}", "YAML 解析失败: {m}")),
            Self::Invalid(m) => f.write_str(m),
            Self::Io { path, source } => f.write_str(&tf!(
                "failed to read {path}: {source}",
                "读取 {path} 失败: {source}"
            )),
        }
    }
}

impl std::error::Error for ConfigError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// sink 错误。`message` 不得包含 URL 或 token。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("sink {sink} ({service}): {message}")]
pub struct SinkError {
    pub sink: &'static str,
    /// `ns/name`，或 `-`（与具体目标无关时）。
    pub service: String,
    pub status: Option<u16>,
    pub message: String,
}

// ---------- Sink ----------

#[async_trait]
pub trait Sink: Send + Sync {
    fn name(&self) -> &'static str;

    /// runtime 每 60s 对每个 target 调一次，health 变化时立即额外调一次。
    async fn report_state(&self, _target: &Target, _state: &TargetState) -> Result<(), SinkError> {
        Ok(())
    }

    /// runtime 每 15s 批量调一次。
    async fn push_samples(&self, _samples: &[Sample]) -> Result<(), SinkError> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_ref_roundtrip() {
        let r: ServiceRef = "mx-space/mx-server".parse().unwrap();
        assert_eq!(r, ServiceRef::new("mx-space", "mx-server"));
        assert_eq!(r.to_string(), "mx-space/mx-server");
        let y = serde_yaml_ng::to_string(&r).unwrap();
        assert_eq!(serde_yaml_ng::from_str::<ServiceRef>(&y).unwrap(), r);
    }

    #[test]
    fn service_ref_rejects_bad_input() {
        for bad in ["", "noslash", "a/b/c", "/name", "ns/", "/"] {
            assert!(bad.parse::<ServiceRef>().is_err(), "应拒绝 {bad:?}");
        }
    }

    #[test]
    fn secret_is_redacted() {
        let s = SecretString::new("https://example.invalid/heartbeat/abc123");
        assert_eq!(format!("{s:?}"), "***");
        assert_eq!(format!("{s}"), "***");
        let mut hb = Heartbeats::default();
        hb.urls
            .entry(ServiceRef::new("a", "b"))
            .or_default()
            .insert(SinkKind::Betterstack, s);
        assert!(!format!("{hb:?}").contains("abc123"));
    }
}

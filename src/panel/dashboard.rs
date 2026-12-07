//! 仪表盘：把集群快照、targets、心跳配置和节点负载聚合成一页可视化要用的数据。
//! 字段含义以 `web/src/api/types.ts` 的 `Dashboard` 为准，两边要一起改。
//!
//! 这里的状态是面板按**此刻**的快照算出来的，没有守护进程的 `down_after` 容忍时间：
//! "异常"表示守护进程在持续 `down_after` 后会上报 Down，不代表已经上报。
//! 面板和守护进程是两个进程（面板可以在守护进程没起时使用），所以不读它的内部状态。

use crate::{t, tf};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::extract::State;
use serde::Serialize;

use super::api::{
    ApiResult, ClusterView, UnitView, absent_as_default, blocking, cluster_view, full_snapshot,
    load_targets, local_snapshot,
};
use super::{AppState, auth};
use crate::cli::service;
use crate::collect::node::{NodeInputs, parse_loadavg, parse_meminfo, parse_pressure};
use crate::config::load_heartbeats;
use crate::host::UNIT_NAME;
use crate::model::{Heartbeats, NoPods, ScaledToZero, ServiceView, SinkKind, Snapshot, Target};
use crate::state::availability_from;

/// 多久记一次状态历史。和守护进程的评估周期一致。
pub const SAMPLE_INTERVAL: Duration = Duration::from_secs(15);
/// 状态历史保留多久。只存在面板进程的内存里，面板重启后从头开始。
pub const HISTORY_WINDOW: Duration = Duration::from_secs(3600);
/// 每个服务最多带回多少个 Pod 的明细；总数另有字段。
const MAX_PODS: usize = 30;
/// "需要关注"列表最多带回多少条；总数另有字段。
const MAX_ISSUES: usize = 40;

// ---------------------------------------------------------------------------
// 状态
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// 本节点的后端全部就绪。
    Up,
    /// 本节点有就绪的后端，但不是全部。仍然上报 Up。
    Degraded,
    /// 持续 `down_after` 后会上报 Down。
    Down,
    /// 被 KEDA 空闲缩到 0，且策略是上报正常。
    Idle,
    /// 后端 Pod 都在别的节点上：本节点不评估、不上报。
    Elsewhere,
    /// 集群还没同步完。
    Unknown,
}

/// 一个 target 此刻的状态和一句说明。纯函数。
///
/// `all` 是全集群口径的快照，`local` 只含本节点的 Pod；任一个没同步完就是 `Unknown`。
pub fn classify(
    target: &Target,
    all: Option<&Snapshot>,
    local: Option<&Snapshot>,
) -> (Status, Option<String>) {
    let (Some(all), Some(local)) = (all, local) else {
        return (Status::Unknown, None);
    };
    let Some(view) = all.get(&target.service) else {
        return (
            Status::Down,
            // 守护进程不评估不存在的 Service：不是上报 Down，而是心跳直接停掉。
            Some(
                t!(
                    "Service not found in the cluster: no heartbeat is sent for it",
                    "集群中不存在此 Service：不会为它发送心跳"
                )
                .into(),
            ),
        );
    };
    match view.no_pods() {
        Some(NoPods::Idle) if target.scaled_to_zero == ScaledToZero::Up => {
            return (
                Status::Idle,
                Some(t!("scaled to zero by KEDA", "KEDA 已缩到 0").into()),
            );
        }
        Some(NoPods::Idle) => {
            return (
                Status::Down,
                Some(
                    t!(
                        "scaled to zero by KEDA, reported as a failure by policy",
                        "KEDA 已缩到 0，按策略上报异常"
                    )
                    .into(),
                ),
            );
        }
        Some(NoPods::Unmanaged) => {
            return (
                Status::Down,
                Some(
                    t!(
                        "no backend Pods and not scaled by KEDA",
                        "没有后端 Pod，且不由 KEDA 伸缩"
                    )
                    .into(),
                ),
            );
        }
        Some(NoPods::Fault(why)) => {
            return (
                Status::Down,
                Some(tf!("no backend Pods: {why}", "没有后端 Pod：{why}")),
            );
        }
        None => {}
    }
    let a = local
        .get(&target.service)
        .map(availability_from)
        .unwrap_or_default();
    if a.desired == 0 {
        return (
            Status::Elsewhere,
            Some(
                t!(
                    "all backend Pods run on other nodes",
                    "后端 Pod 都在别的节点上"
                )
                .into(),
            ),
        );
    }
    if !view.has_readiness_probe {
        return (
            Status::Down,
            Some(t!("no readinessProbe configured", "未配置 readinessProbe").into()),
        );
    }
    let ready = tf!(
        "{}/{} ready on this node",
        "本节点就绪 {}/{}",
        a.ready,
        a.desired
    );
    match a.ready {
        0 => (Status::Down, Some(ready)),
        r if r < a.desired => (Status::Degraded, Some(ready)),
        _ => (Status::Up, None),
    }
}

// ---------------------------------------------------------------------------
// 状态历史
// ---------------------------------------------------------------------------

/// 一段连续的同一状态。`from`、`to` 是首末两次采样的 Unix 秒。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Segment {
    pub from: u64,
    pub to: u64,
    pub status: Status,
}

/// 每个 target 最近 [`HISTORY_WINDOW`] 的状态，按连续段压缩。
#[derive(Debug, Default)]
pub struct History {
    series: BTreeMap<String, VecDeque<Segment>>,
}

impl History {
    /// 记一轮采样。不在 `statuses` 里的服务（已取消纳管）连同历史一起丢掉。
    pub fn record(&mut self, now: u64, statuses: &[(String, Status)]) {
        let keep: HashSet<&str> = statuses.iter().map(|(s, _)| s.as_str()).collect();
        self.series
            .retain(|service, _| keep.contains(service.as_str()));
        let cutoff = now.saturating_sub(HISTORY_WINDOW.as_secs());
        // 两次采样隔得太久（面板被挂起、时钟跳变）就另起一段，中间留空而不是假装连续。
        let max_gap = SAMPLE_INTERVAL.as_secs() * 3;
        for (service, status) in statuses {
            let segments = self.series.entry(service.clone()).or_default();
            // 时钟被往回拨了：旧的段落在"未来"，既不能续上也不会按时过期，整条重来。
            if segments.back().is_some_and(|last| now < last.to) {
                segments.clear();
            }
            match segments.back_mut() {
                Some(last) if last.status == *status && now - last.to <= max_gap => {
                    last.to = now;
                }
                _ => segments.push_back(Segment {
                    from: now,
                    to: now,
                    status: *status,
                }),
            }
            while segments.front().is_some_and(|s| s.to < cutoff) {
                segments.pop_front();
            }
        }
    }

    pub fn view(&self, now: u64) -> Timeline {
        Timeline {
            now,
            window_secs: HISTORY_WINDOW.as_secs(),
            step_secs: SAMPLE_INTERVAL.as_secs(),
            series: self
                .series
                .iter()
                .map(|(service, segments)| Series {
                    service: service.clone(),
                    segments: segments.iter().copied().collect(),
                })
                .collect(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Series {
    pub service: String,
    pub segments: Vec<Segment>,
}

#[derive(Debug, Serialize)]
pub struct Timeline {
    /// 服务器此刻的 Unix 秒：前端以它为右端，不依赖浏览器的时钟。
    pub now: u64,
    pub window_secs: u64,
    pub step_secs: u64,
    pub series: Vec<Series>,
}

/// 面板运行期间每 [`SAMPLE_INTERVAL`] 记一次各 target 的状态。
pub async fn sample_loop(state: Arc<AppState>) {
    let mut tick = tokio::time::interval(SAMPLE_INTERVAL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tick.tick().await;
        let settings = state.settings();
        // targets 读不了（文件坏了、ConfigMap 模式）就不记：历史留空，页面上另有错误提示。
        let Ok(targets) = load_targets(&settings) else {
            continue;
        };
        let cluster = state.cluster();
        let (all, local) = (full_snapshot(&cluster), local_snapshot(&cluster));
        let statuses: Vec<(String, Status)> = targets
            .iter()
            .map(|t| {
                (
                    t.service.to_string(),
                    classify(t, all.as_ref(), local.as_ref()).0,
                )
            })
            .collect();
        state
            .history
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .record(auth::unix_now(), &statuses);
    }
}

// ---------------------------------------------------------------------------
// 节点负载
// ---------------------------------------------------------------------------

#[derive(Debug, Default, PartialEq, Serialize)]
pub struct PressureView {
    pub cpu: Option<f64>,
    pub memory: Option<f64>,
    pub io: Option<f64>,
}

/// 面板所在节点的负载。读不到的项（非 Linux、旧内核没有 PSI）为 null。
#[derive(Debug, Default, PartialEq, Serialize)]
pub struct NodeView {
    pub cpus: Option<usize>,
    /// 1 / 5 / 15 分钟负载。
    pub load: Option<[f64; 3]>,
    pub mem_total: Option<u64>,
    pub mem_available: Option<u64>,
    /// PSI 的 `some avg10`：最近 10 秒里有任务因为等这种资源而停顿的时间占比（0–100）。
    pub pressure: PressureView,
}

pub fn node_view(inputs: &NodeInputs, cpus: Option<usize>) -> NodeView {
    let mem = inputs
        .meminfo
        .as_deref()
        .map(parse_meminfo)
        .unwrap_or_default();
    let some = |text: &Option<String>| text.as_deref().and_then(|s| parse_pressure(s).some);
    NodeView {
        cpus,
        load: inputs.loadavg.as_deref().and_then(parse_loadavg),
        mem_total: mem.total,
        mem_available: mem.available,
        pressure: PressureView {
            cpu: some(&inputs.pressure_cpu),
            memory: some(&inputs.pressure_memory),
            io: some(&inputs.pressure_io),
        },
    }
}

// ---------------------------------------------------------------------------
// 聚合
// ---------------------------------------------------------------------------

/// 全集群的数量。Pod 只统计挂在某个 Service 后面的（面板不 watch 别的东西）。
#[derive(Debug, PartialEq, Serialize)]
pub struct Totals {
    pub namespaces: usize,
    pub services: usize,
    pub pods: usize,
    pub pods_ready: usize,
    /// 工作负载种类 → 个数，例如 `Deployment: 12`。
    pub workloads: BTreeMap<String, usize>,
    /// 由 KEDA 伸缩的 Service 数。
    pub keda: usize,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct PodDot {
    pub name: String,
    pub ready: bool,
    /// 在面板所在的节点上。
    pub local: bool,
    pub restarts: u32,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct SinkDot {
    pub sink: SinkKind,
    pub configured: bool,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct TargetCard {
    pub service: String,
    pub status: Status,
    pub reason: Option<String>,
    /// 本节点：就绪数 / Pod 数。
    pub ready: u32,
    pub pods: u32,
    /// 全集群：就绪数 / Pod 数。
    pub cluster_ready: u32,
    pub cluster_pods: u32,
    pub restarts: u32,
    pub oom_killed: bool,
    /// `Deployment/web` 这样的文本。
    pub workload: Option<String>,
    pub keda: bool,
    /// 全集群的后端 Pod，本节点的排前面；最多 [`MAX_PODS`] 个。
    pub pod_list: Vec<PodDot>,
    pub sinks: Vec<SinkDot>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Issue {
    pub service: String,
    /// `bad` 或 `warn`。
    pub severity: &'static str,
    pub monitored: bool,
    pub text: String,
    pub workload: Option<String>,
}

#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Aggregate {
    pub totals: Option<Totals>,
    pub targets: Vec<TargetCard>,
    pub issues: Vec<Issue>,
    /// 截断前的条数。
    pub issues_total: usize,
}

fn workload_text(view: &ServiceView) -> Option<String> {
    view.workload
        .as_ref()
        .map(|w| format!("{}/{}", w.kind, w.name))
}

fn totals(all: &Snapshot) -> Totals {
    let mut namespaces = HashSet::new();
    // 一个 Pod 可以同时挂在几个 Service 后面，按 (namespace, 名字) 去重。
    let mut pods: HashMap<(&str, &str), bool> = HashMap::new();
    let mut workloads: HashSet<(&str, &str, &str)> = HashSet::new();
    let mut keda = 0;
    for (service, view) in all.iter() {
        namespaces.insert(service.namespace.as_str());
        for pod in &view.local_pods {
            pods.insert((service.namespace.as_str(), pod.name.as_str()), pod.ready);
        }
        if let Some(w) = &view.workload {
            workloads.insert((service.namespace.as_str(), w.kind.as_str(), w.name.as_str()));
        }
        keda += usize::from(view.keda.is_some());
    }
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    for (_, kind, _) in workloads {
        *kinds.entry(kind.to_owned()).or_default() += 1;
    }
    Totals {
        namespaces: namespaces.len(),
        services: all.len(),
        pods_ready: pods.values().filter(|ready| **ready).count(),
        pods: pods.len(),
        workloads: kinds,
        keda,
    }
}

fn target_card(
    target: &Target,
    all: Option<&Snapshot>,
    local: Option<&Snapshot>,
    heartbeats: Option<&Heartbeats>,
) -> TargetCard {
    let (status, reason) = classify(target, all, local);
    let view = all.and_then(|s| s.get(&target.service));
    let here = local.and_then(|s| s.get(&target.service));
    let local_names: HashSet<&str> = here
        .map(|v| v.local_pods.iter().map(|p| p.name.as_str()).collect())
        .unwrap_or_default();
    let availability = here.map(availability_from).unwrap_or_default();
    // 全集群口径的快照里，`local_pods` 就是全部后端 Pod。
    let cluster = view.map(availability_from).unwrap_or_default();
    let mut pod_list: Vec<PodDot> = view
        .map(|v| {
            v.local_pods
                .iter()
                .map(|p| PodDot {
                    name: p.name.clone(),
                    ready: p.ready,
                    local: local_names.contains(p.name.as_str()),
                    restarts: p.restarts,
                })
                .collect()
        })
        .unwrap_or_default();
    pod_list.sort_by(|a, b| (!a.local, &a.name).cmp(&(!b.local, &b.name)));
    pod_list.truncate(MAX_PODS);
    TargetCard {
        service: target.service.to_string(),
        status,
        reason,
        ready: availability.ready,
        pods: availability.desired,
        cluster_ready: cluster.ready,
        cluster_pods: cluster.desired,
        restarts: cluster.restarts,
        oom_killed: cluster.oom_killed,
        workload: view.and_then(workload_text),
        keda: view.is_some_and(|v| v.keda.is_some()),
        pod_list,
        sinks: target
            .sinks
            .iter()
            .map(|sink| SinkDot {
                sink: *sink,
                configured: heartbeats.is_some_and(|hb| hb.url(&target.service, *sink).is_some()),
            })
            .collect(),
    }
}

/// 需要关注的条目：已纳管的按它的状态，没纳管的只看"有 Pod 但没就绪"和 OOM。
fn issues(targets: &[TargetCard], all: Option<&Snapshot>) -> Vec<Issue> {
    let mut out = Vec::new();
    for card in targets {
        let severity = match card.status {
            Status::Down => "bad",
            Status::Degraded => "warn",
            _ if card.oom_killed => "warn",
            _ => continue,
        };
        let mut text = card.reason.clone().unwrap_or_default();
        if card.oom_killed {
            if !text.is_empty() {
                text.push_str(" · ");
            }
            text.push_str(t!("a container was OOM-killed", "有容器被 OOM 终止"));
        }
        out.push(Issue {
            service: card.service.clone(),
            severity,
            monitored: true,
            text,
            workload: card.workload.clone(),
        });
    }
    let monitored: HashSet<&str> = targets.iter().map(|c| c.service.as_str()).collect();
    for view in all.into_iter().flat_map(|s| s.values()) {
        let name = view.service.to_string();
        if monitored.contains(name.as_str()) || view.total_pods == 0 {
            continue;
        }
        let a = availability_from(view);
        let (severity, text) = if a.ready < a.desired {
            (
                if a.ready == 0 { "bad" } else { "warn" },
                tf!("{}/{} Pods ready", "就绪 {}/{}", a.ready, a.desired),
            )
        } else if a.oom_killed {
            (
                "warn",
                t!("a container was OOM-killed", "有容器被 OOM 终止").to_owned(),
            )
        } else {
            continue;
        };
        out.push(Issue {
            service: name,
            severity,
            monitored: false,
            text,
            workload: workload_text(view),
        });
    }
    // 已纳管的在前（那是会触发告警的），其次严重的在前。
    out.sort_by(|a, b| {
        (!a.monitored, a.severity != "bad", &a.service).cmp(&(
            !b.monitored,
            b.severity != "bad",
            &b.service,
        ))
    });
    out
}

/// 纯函数：由 targets 和两份快照算出仪表盘的主体。
pub fn aggregate(
    targets: &[Target],
    all: Option<&Snapshot>,
    local: Option<&Snapshot>,
    heartbeats: Option<&Heartbeats>,
) -> Aggregate {
    let cards: Vec<TargetCard> = targets
        .iter()
        .map(|t| target_card(t, all, local, heartbeats))
        .collect();
    let mut issues = issues(&cards, all);
    let issues_total = issues.len();
    issues.truncate(MAX_ISSUES);
    Aggregate {
        totals: all.map(totals),
        targets: cards,
        issues,
        issues_total,
    }
}

// ---------------------------------------------------------------------------
// 接口
// ---------------------------------------------------------------------------

#[derive(Serialize)]
pub struct Dashboard {
    version: &'static str,
    cluster: Option<String>,
    node_name: Option<String>,
    cluster_state: ClusterView,
    daemon: UnitView,
    targets_error: Option<String>,
    node: NodeView,
    #[serde(flatten)]
    aggregate: Aggregate,
    timeline: Timeline,
}

pub async fn dashboard(State(state): State<Arc<AppState>>) -> ApiResult<Json<Dashboard>> {
    let settings = state.settings();
    let cluster = state.cluster();
    let (cluster_state, local) = cluster_view(&cluster, local_snapshot);
    let all = full_snapshot(&cluster);
    let targets = load_targets(&settings);
    let heartbeats = absent_as_default(load_heartbeats(&settings.heartbeats_file)).ok();
    let (daemon, inputs) =
        blocking(|| (service::unit_status(UNIT_NAME), NodeInputs::read_proc())).await?;
    let cpus = std::thread::available_parallelism().ok().map(usize::from);

    let aggregate = aggregate(
        targets.as_deref().unwrap_or_default(),
        all.as_ref(),
        local.as_ref(),
        heartbeats.as_ref(),
    );
    let timeline = state
        .history
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .view(auth::unix_now());

    Ok(Json(Dashboard {
        version: env!("CARGO_PKG_VERSION"),
        cluster: settings.cluster.clone(),
        node_name: settings.node_name.clone(),
        cluster_state,
        daemon: daemon.into(),
        targets_error: targets.err(),
        node: node_view(&inputs, cpus),
        aggregate,
        timeline,
    }))
}

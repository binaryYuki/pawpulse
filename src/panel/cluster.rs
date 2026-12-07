//! 集群视图：整个集群的资源概况，不管是否由 PawPulse 纳管。
//! 字段含义以 `web/src/api/types.ts` 的 `ClusterOverview` 为准，两边要一起改。
//!
//! 和发现模块不同，这里不 watch：有人打开页面时才去 list，结果缓存 [`TTL`]。
//! 面板用的是守护进程那份只读 kubeconfig，默认权限只够看 Service 和 Pod；
//! 其余每类资源各自成败——没权限的那一类在结果里标出来，其它照常显示
//! （补权限见 `deploy/host/rbac-cluster-view.yaml`）。

use crate::{t, tf};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use k8s_openapi::api::apps::v1::{DaemonSet, Deployment, StatefulSet};
use k8s_openapi::api::batch::v1::{CronJob, Job};
use k8s_openapi::api::core::v1::{
    ContainerStatus, Event, Namespace, Node, Pod, Service as K8sService,
};
use k8s_openapi::api::networking::v1::Ingress;
use k8s_openapi::apimachinery::pkg::api::resource::Quantity;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::{ObjectMeta, Time};
use kube::api::{ApiResource, DynamicObject, GroupVersionKind, ListParams};
use kube::{Api, Resource};
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::api::{ApiError, ApiResult};
use super::{AppState, Cluster, auth};

/// 一次结果用多久。页面每 10 秒刷新一次，几个标签页同时开着也只打一轮 list。
pub const TTL: Duration = Duration::from_secs(10);
/// 单类资源 list 的时限。超时只影响那一类。
const LIST_TIMEOUT: Duration = Duration::from_secs(12);
/// 告警事件最多取多少条（apiserver 默认只保留一小时内的事件）。
const EVENT_LIMIT: u32 = 500;
const MAX_EVENTS: usize = 30;
const MAX_UNHEALTHY: usize = 60;
/// Pod 分布图最多画多少个 Pod。
const MAX_GRID_PODS: usize = 1500;
const MAX_NAMESPACES: usize = 12;
/// Pending 多久以内算正常的启动过程，不进"不健康"列表。
const PENDING_GRACE_SECS: i64 = 120;

// ---------------------------------------------------------------------------
// 数量解析
// ---------------------------------------------------------------------------

/// 拆出数字和后缀：`"250m"` → `(250.0, "m")`。
fn split_quantity(s: &str) -> Option<(f64, &str)> {
    let s = s.trim();
    let end = s
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-' || c == '+'))
        .unwrap_or(s.len());
    let value: f64 = s[..end].parse().ok()?;
    Some((value, &s[end..]))
}

/// CPU 数量换成毫核：`"2"` → 2000，`"250m"` → 250，`"1500000n"` → 2（四舍五入）。
pub fn cpu_millis(s: &str) -> Option<u64> {
    let (value, suffix) = split_quantity(s)?;
    let cores = match suffix {
        "" => value,
        "m" => value / 1e3,
        "u" => value / 1e6,
        "n" => value / 1e9,
        "k" => value * 1e3,
        _ => return None,
    };
    (cores >= 0.0).then(|| (cores * 1000.0).round() as u64)
}

/// 内存数量换成字节：`"128Mi"`、`"1G"`、`"1024"`、`"1e3"`。
pub fn bytes(s: &str) -> Option<u64> {
    // 科学计数法（`1e3`）整个就是数字，没有单位后缀。
    if let Ok(value) = s.trim().parse::<f64>() {
        return (value >= 0.0).then(|| value.round() as u64);
    }
    let (value, suffix) = split_quantity(s)?;
    let unit: f64 = match suffix {
        "m" => 1e-3,
        "k" => 1e3,
        "M" => 1e6,
        "G" => 1e9,
        "T" => 1e12,
        "P" => 1e15,
        "Ki" => 1024.0,
        "Mi" => 1024.0f64.powi(2),
        "Gi" => 1024.0f64.powi(3),
        "Ti" => 1024.0f64.powi(4),
        "Pi" => 1024.0f64.powi(5),
        _ => return None,
    };
    (value >= 0.0).then(|| (value * unit).round() as u64)
}

fn quantity<T>(
    map: Option<&BTreeMap<String, Quantity>>,
    key: &str,
    parse: fn(&str) -> Option<T>,
) -> Option<T> {
    parse(&map?.get(key)?.0)
}

// ---------------------------------------------------------------------------
// 结果
// ---------------------------------------------------------------------------

/// 一类资源没能列出来。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Denied {
    /// 复数资源名，例如 `nodes`、`deployments`。
    pub kind: &'static str,
    /// 是权限不够（403），而不是超时之类的故障。
    pub forbidden: bool,
    pub error: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct NodeItem {
    pub name: String,
    pub ready: bool,
    pub unschedulable: bool,
    /// `control-plane`、`worker` 这样的角色名，来自 `node-role.kubernetes.io/*` 标签。
    pub roles: Vec<String>,
    pub kubelet: Option<String>,
    /// 为真的压力状况：`MemoryPressure`、`DiskPressure`、`PIDPressure`。
    pub pressures: Vec<String>,
    pub cpu_allocatable_m: Option<u64>,
    pub mem_allocatable: Option<u64>,
    pub pods_allocatable: Option<u64>,
    /// 以下三项要有列 Pod 的权限。
    pub pods: Option<usize>,
    pub cpu_requested_m: Option<u64>,
    pub mem_requested: Option<u64>,
    /// 以下两项要装了 metrics-server。
    pub cpu_used_m: Option<u64>,
    pub mem_used: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct NodesView {
    pub total: usize,
    pub ready: usize,
}

/// Pod 在图上的状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PodState {
    /// 在运行且就绪。
    Ok,
    /// 在运行但没就绪。
    NotReady,
    /// 起不来或已失败：CrashLoopBackOff、ImagePullBackOff、调度不上、Failed。
    Failing,
    /// 还在启动（Pending，没有报错）。
    Starting,
    /// 正在终止。
    Terminating,
    /// 已正常结束（Job 的 Pod）。
    Completed,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct PodsView {
    pub total: usize,
    pub ok: usize,
    pub not_ready: usize,
    pub failing: usize,
    pub starting: usize,
    pub terminating: usize,
    pub completed: usize,
    pub restarts: u64,
}

/// 有"期望数 / 就绪数"的工作负载（Deployment、StatefulSet、DaemonSet）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Tally {
    pub total: usize,
    /// 副本全部就绪的个数。
    pub healthy: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct JobsView {
    pub total: usize,
    pub active: usize,
    pub failed: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct CronJobsView {
    pub total: usize,
    pub active: usize,
    pub suspended: usize,
}

/// 全集群的资源：可分配量、Pod 申请量、实际用量。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Capacity {
    pub cpu_allocatable_m: u64,
    pub mem_allocatable: u64,
    pub cpu_requested_m: Option<u64>,
    pub mem_requested: Option<u64>,
    pub cpu_used_m: Option<u64>,
    pub mem_used: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NamespaceLoad {
    pub namespace: String,
    pub pods: usize,
    /// 其中状态不是 `ok` / `completed` 的。
    pub troubled: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GridPod {
    pub namespace: String,
    pub name: String,
    pub state: PodState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GridNode {
    /// 还没调度上的 Pod 归在 `null` 这一组。
    pub node: Option<String>,
    pub pods: Vec<GridPod>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Unhealthy {
    /// `Pod`、`Deployment`、`StatefulSet`、`DaemonSet`、`Job`、`Node`。
    pub kind: &'static str,
    pub namespace: Option<String>,
    pub name: String,
    /// 短原因：`CrashLoopBackOff`、`0/2 available`。
    pub reason: String,
    /// `bad` 或 `warn`。
    pub severity: &'static str,
    /// 这个对象创建至今的秒数。
    pub age_secs: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EventItem {
    pub reason: String,
    pub kind: String,
    pub namespace: Option<String>,
    pub name: String,
    pub message: String,
    pub count: i64,
    /// 最近一次发生的 Unix 秒。
    pub last_seen: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct EventsView {
    /// 取到的告警事件条数（最多 [`EVENT_LIMIT`]）。
    pub warnings: usize,
    /// 取到的条数到了上限，实际可能更多。
    pub truncated: bool,
    pub items: Vec<EventItem>,
}

/// 整个集群的概况。没能列出来的那几类为 `null`，原因在 `denied` 里。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ClusterOverview {
    pub cluster: Option<String>,
    /// apiserver 的版本，例如 `v1.33.5+k3s1`。
    pub kubernetes: Option<String>,
    /// 这份数据取回来的 Unix 秒。
    pub fetched_at: u64,
    pub denied: Vec<Denied>,
    pub namespaces: Option<usize>,
    pub services: Option<usize>,
    pub ingresses: Option<usize>,
    pub nodes: Option<NodesView>,
    pub node_items: Vec<NodeItem>,
    pub pods: Option<PodsView>,
    pub deployments: Option<Tally>,
    pub statefulsets: Option<Tally>,
    pub daemonsets: Option<Tally>,
    pub jobs: Option<JobsView>,
    pub cronjobs: Option<CronJobsView>,
    pub capacity: Option<Capacity>,
    /// Pod 最多的几个命名空间，其余合并成 `namespace` 为空串的一项。
    pub by_namespace: Vec<NamespaceLoad>,
    pub pod_grid: Vec<GridNode>,
    /// 分布图里没画出来的 Pod 数。
    pub pod_grid_hidden: usize,
    pub unhealthy: Vec<Unhealthy>,
    pub unhealthy_total: usize,
    pub events: Option<EventsView>,
}

// ---------------------------------------------------------------------------
// 汇总（纯函数）
// ---------------------------------------------------------------------------

/// 各类资源的 list 结果。`Err` 的那一类进 `denied`。
#[derive(Default)]
pub struct Raw {
    pub nodes: Option<Vec<Node>>,
    pub namespaces: Option<Vec<Namespace>>,
    pub pods: Option<Vec<Pod>>,
    pub deployments: Option<Vec<Deployment>>,
    pub statefulsets: Option<Vec<StatefulSet>>,
    pub daemonsets: Option<Vec<DaemonSet>>,
    pub jobs: Option<Vec<Job>>,
    pub cronjobs: Option<Vec<CronJob>>,
    pub services: Option<usize>,
    pub ingresses: Option<usize>,
    pub events: Option<Vec<Event>>,
    /// 节点名 → (CPU 毫核, 内存字节)，来自 metrics-server。没装就是 `None`，不算错误。
    pub node_usage: Option<HashMap<String, (u64, u64)>>,
}

fn age(created: Option<&Time>, now: i64) -> Option<i64> {
    created.map(|t| (now - t.0.as_second()).max(0))
}

fn name_of<K: Resource>(obj: &K) -> String {
    obj.meta().name.clone().unwrap_or_default()
}

/// 容器卡在 waiting 时的原因（`CrashLoopBackOff` 之类）；正常的创建过程不算。
fn waiting_reason(statuses: Option<&Vec<ContainerStatus>>, init: bool) -> Option<String> {
    statuses?.iter().find_map(|c| {
        let reason = c.state.as_ref()?.waiting.as_ref()?.reason.as_deref()?;
        if matches!(reason, "ContainerCreating" | "PodInitializing") {
            return None;
        }
        Some(if init {
            format!("Init:{reason}")
        } else {
            reason.to_owned()
        })
    })
}

/// 一个 Pod 的状态和短原因。
pub fn pod_state(pod: &Pod) -> (PodState, Option<String>) {
    let status = pod.status.as_ref();
    let phase = status.and_then(|s| s.phase.as_deref()).unwrap_or("Unknown");
    if phase == "Succeeded" {
        return (PodState::Completed, None);
    }
    if phase == "Failed" {
        let reason = status
            .and_then(|s| s.reason.clone())
            .unwrap_or_else(|| "Failed".to_owned());
        return (PodState::Failing, Some(reason));
    }
    if pod.metadata.deletion_timestamp.is_some() {
        return (PodState::Terminating, None);
    }
    let stuck = waiting_reason(
        status.and_then(|s| s.init_container_statuses.as_ref()),
        true,
    )
    .or_else(|| waiting_reason(status.and_then(|s| s.container_statuses.as_ref()), false));
    if let Some(reason) = stuck {
        return (PodState::Failing, Some(reason));
    }
    let condition = |kind: &str| {
        status
            .and_then(|s| s.conditions.as_ref())
            .and_then(|cs| cs.iter().find(|c| c.type_ == kind))
    };
    if phase == "Pending" {
        if let Some(c) = condition("PodScheduled").filter(|c| c.status == "False") {
            let reason = c.reason.clone().unwrap_or_else(|| "Unschedulable".into());
            return (PodState::Failing, Some(reason));
        }
        return (PodState::Starting, Some("Pending".into()));
    }
    if condition("Ready").is_some_and(|c| c.status == "True") {
        (PodState::Ok, None)
    } else {
        (PodState::NotReady, Some("NotReady".into()))
    }
}

fn node_item(node: &Node) -> NodeItem {
    let status = node.status.as_ref();
    let conditions = status.and_then(|s| s.conditions.as_deref()).unwrap_or(&[]);
    let allocatable = status.and_then(|s| s.allocatable.as_ref());
    let mut roles: Vec<String> = node
        .metadata
        .labels
        .iter()
        .flatten()
        .filter_map(|(k, _)| k.strip_prefix("node-role.kubernetes.io/"))
        .filter(|r| !r.is_empty())
        .map(str::to_owned)
        .collect();
    roles.sort();
    NodeItem {
        name: name_of(node),
        ready: conditions
            .iter()
            .any(|c| c.type_ == "Ready" && c.status == "True"),
        unschedulable: node
            .spec
            .as_ref()
            .and_then(|s| s.unschedulable)
            .unwrap_or(false),
        roles,
        kubelet: status
            .and_then(|s| s.node_info.as_ref())
            .map(|i| i.kubelet_version.clone()),
        pressures: conditions
            .iter()
            .filter(|c| c.type_.ends_with("Pressure") && c.status == "True")
            .map(|c| c.type_.clone())
            .collect(),
        cpu_allocatable_m: quantity(allocatable, "cpu", cpu_millis),
        mem_allocatable: quantity(allocatable, "memory", bytes),
        pods_allocatable: quantity(allocatable, "pods", bytes),
        ..NodeItem::default()
    }
}

/// 一个 Pod 各容器的申请量之和：(CPU 毫核, 内存字节)。
fn pod_requests(pod: &Pod) -> (u64, u64) {
    pod.spec
        .iter()
        .flat_map(|s| s.containers.iter())
        .map(|c| c.resources.as_ref().and_then(|r| r.requests.as_ref()))
        .fold((0, 0), |(cpu, mem), requests| {
            (
                cpu + quantity(requests, "cpu", cpu_millis).unwrap_or(0),
                mem + quantity(requests, "memory", bytes).unwrap_or(0),
            )
        })
}

fn replicas_issue(
    kind: &'static str,
    meta: &ObjectMeta,
    (ready, desired): (i32, i32),
    word: &str,
    now: i64,
) -> Option<Unhealthy> {
    (desired > 0 && ready < desired).then(|| Unhealthy {
        kind,
        namespace: meta.namespace.clone(),
        name: meta.name.clone().unwrap_or_default(),
        reason: format!("{ready}/{desired} {word}"),
        severity: if ready == 0 { "bad" } else { "warn" },
        age_secs: age(meta.creation_timestamp.as_ref(), now),
    })
}

/// 由各类资源的 list 结果算出概况。`now` 是 Unix 秒。
pub fn summarize(raw: &Raw, now: i64) -> ClusterOverview {
    let mut out = ClusterOverview {
        namespaces: raw.namespaces.as_ref().map(Vec::len),
        services: raw.services,
        ingresses: raw.ingresses,
        ..ClusterOverview::default()
    };
    let mut unhealthy: Vec<Unhealthy> = Vec::new();

    // ---- 节点 ----
    let mut nodes: Vec<NodeItem> = raw
        .nodes
        .iter()
        .flatten()
        .map(|node| {
            let mut item = node_item(node);
            if let Some((cpu, mem)) = raw.node_usage.as_ref().and_then(|u| u.get(&item.name)) {
                item.cpu_used_m = Some(*cpu);
                item.mem_used = Some(*mem);
            }
            if !item.ready {
                unhealthy.push(Unhealthy {
                    kind: "Node",
                    namespace: None,
                    name: item.name.clone(),
                    reason: "NotReady".into(),
                    severity: "bad",
                    age_secs: age(node.metadata.creation_timestamp.as_ref(), now),
                });
            } else if !item.pressures.is_empty() {
                unhealthy.push(Unhealthy {
                    kind: "Node",
                    namespace: None,
                    name: item.name.clone(),
                    reason: item.pressures.join(", "),
                    severity: "warn",
                    age_secs: age(node.metadata.creation_timestamp.as_ref(), now),
                });
            }
            item
        })
        .collect();
    nodes.sort_by(|a, b| a.name.cmp(&b.name));

    // ---- Pod ----
    if let Some(pods) = &raw.pods {
        let mut view = PodsView {
            total: pods.len(),
            ..PodsView::default()
        };
        let mut per_node: HashMap<&str, (usize, u64, u64)> = HashMap::new();
        let mut per_namespace: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
        let mut grid: BTreeMap<Option<&str>, Vec<GridPod>> = BTreeMap::new();
        for pod in pods {
            let (state, reason) = pod_state(pod);
            match state {
                PodState::Ok => view.ok += 1,
                PodState::NotReady => view.not_ready += 1,
                PodState::Failing => view.failing += 1,
                PodState::Starting => view.starting += 1,
                PodState::Terminating => view.terminating += 1,
                PodState::Completed => view.completed += 1,
            }
            let status = pod.status.as_ref();
            view.restarts += status
                .and_then(|s| s.container_statuses.as_ref())
                .into_iter()
                .flatten()
                .map(|c| u64::try_from(c.restart_count).unwrap_or(0))
                .sum::<u64>();

            let namespace = pod.metadata.namespace.as_deref().unwrap_or_default();
            let node = pod.spec.as_ref().and_then(|s| s.node_name.as_deref());
            let troubled = !matches!(state, PodState::Ok | PodState::Completed);
            let slot = per_namespace.entry(namespace).or_default();
            slot.0 += 1;
            slot.1 += usize::from(troubled);

            // 已结束的 Pod 不占资源，也不画进分布图。
            let finished = matches!(
                status.and_then(|s| s.phase.as_deref()),
                Some("Succeeded" | "Failed")
            );
            if !finished && let Some(node) = node {
                let (cpu, mem) = pod_requests(pod);
                let slot = per_node.entry(node).or_default();
                slot.0 += 1;
                slot.1 += cpu;
                slot.2 += mem;
            }
            if state != PodState::Completed {
                grid.entry(node).or_default().push(GridPod {
                    namespace: namespace.to_owned(),
                    name: name_of(pod),
                    state,
                });
            }

            let created = pod.metadata.creation_timestamp.as_ref();
            let listed = match state {
                PodState::Failing => Some("bad"),
                PodState::NotReady => Some("warn"),
                // 刚创建的 Pod 还在拉镜像、起容器：过了宽限时间还没起来才算问题。
                PodState::Starting if age(created, now).is_some_and(|a| a > PENDING_GRACE_SECS) => {
                    Some("warn")
                }
                _ => None,
            };
            if let Some(severity) = listed {
                unhealthy.push(Unhealthy {
                    kind: "Pod",
                    namespace: Some(namespace.to_owned()),
                    name: name_of(pod),
                    reason: reason.unwrap_or_default(),
                    severity,
                    age_secs: age(created, now),
                });
            }
        }
        out.pods = Some(view);

        for item in &mut nodes {
            let (count, cpu, mem) = per_node
                .get(item.name.as_str())
                .copied()
                .unwrap_or_default();
            item.pods = Some(count);
            item.cpu_requested_m = Some(cpu);
            item.mem_requested = Some(mem);
        }

        let mut loads: Vec<NamespaceLoad> = per_namespace
            .into_iter()
            .map(|(namespace, (pods, troubled))| NamespaceLoad {
                namespace: namespace.to_owned(),
                pods,
                troubled,
            })
            .collect();
        loads.sort_by(|a, b| (b.pods, &a.namespace).cmp(&(a.pods, &b.namespace)));
        if loads.len() > MAX_NAMESPACES {
            let rest = loads.split_off(MAX_NAMESPACES - 1);
            loads.push(NamespaceLoad {
                namespace: String::new(),
                pods: rest.iter().map(|l| l.pods).sum(),
                troubled: rest.iter().map(|l| l.troubled).sum(),
            });
        }
        out.by_namespace = loads;

        let mut budget = MAX_GRID_PODS;
        for (node, mut pods) in grid {
            // 有问题的排前面：截断时先留它们，图上也更容易看到。
            pods.sort_by(|a, b| {
                (a.state == PodState::Ok, &a.namespace, &a.name).cmp(&(
                    b.state == PodState::Ok,
                    &b.namespace,
                    &b.name,
                ))
            });
            let keep = pods.len().min(budget);
            out.pod_grid_hidden += pods.len() - keep;
            budget -= keep;
            pods.truncate(keep);
            out.pod_grid.push(GridNode {
                node: node.map(str::to_owned),
                pods,
            });
        }
        // BTreeMap 把 None（没调度上的）排在最前，挪到最后。
        if out.pod_grid.first().is_some_and(|g| g.node.is_none()) {
            out.pod_grid.rotate_left(1);
        }
    }

    // ---- 工作负载 ----
    out.deployments = raw.deployments.as_ref().map(|items| {
        let mut tally = Tally {
            total: items.len(),
            healthy: 0,
        };
        for d in items {
            let desired = d.spec.replicas.unwrap_or(1);
            let ready = d
                .status
                .as_ref()
                .and_then(|s| s.available_replicas)
                .unwrap_or(0);
            match replicas_issue(
                "Deployment",
                &d.metadata,
                (ready, desired),
                "available",
                now,
            ) {
                Some(issue) => unhealthy.push(issue),
                None => tally.healthy += 1,
            }
        }
        tally
    });
    out.statefulsets = raw.statefulsets.as_ref().map(|items| {
        let mut tally = Tally {
            total: items.len(),
            healthy: 0,
        };
        for s in items {
            let desired = s.spec.replicas.unwrap_or(1);
            let ready = s
                .status
                .as_ref()
                .and_then(|x| x.ready_replicas)
                .unwrap_or(0);
            match replicas_issue("StatefulSet", &s.metadata, (ready, desired), "ready", now) {
                Some(issue) => unhealthy.push(issue),
                None => tally.healthy += 1,
            }
        }
        tally
    });
    out.daemonsets = raw.daemonsets.as_ref().map(|items| {
        let mut tally = Tally {
            total: items.len(),
            healthy: 0,
        };
        for d in items {
            let (desired, ready) = d
                .status
                .as_ref()
                .map(|s| (s.desired_number_scheduled, s.number_ready))
                .unwrap_or((0, 0));
            match replicas_issue("DaemonSet", &d.metadata, (ready, desired), "ready", now) {
                Some(issue) => unhealthy.push(issue),
                None => tally.healthy += 1,
            }
        }
        tally
    });
    out.jobs = raw.jobs.as_ref().map(|items| {
        let mut view = JobsView {
            total: items.len(),
            ..JobsView::default()
        };
        for job in items {
            let status = job.status.as_ref();
            view.active += usize::from(status.and_then(|s| s.active).unwrap_or(0) > 0);
            let failed = status
                .and_then(|s| s.conditions.as_ref())
                .and_then(|cs| {
                    cs.iter()
                        .find(|c| c.type_ == "Failed" && c.status == "True")
                })
                .map(|c| c.reason.clone().unwrap_or_else(|| "Failed".into()));
            if let Some(reason) = failed {
                view.failed += 1;
                unhealthy.push(Unhealthy {
                    kind: "Job",
                    namespace: job.metadata.namespace.clone(),
                    name: name_of(job),
                    reason,
                    severity: "bad",
                    age_secs: age(job.metadata.creation_timestamp.as_ref(), now),
                });
            }
        }
        view
    });
    out.cronjobs = raw.cronjobs.as_ref().map(|items| CronJobsView {
        total: items.len(),
        active: items
            .iter()
            .filter(|c| {
                c.status
                    .as_ref()
                    .and_then(|s| s.active.as_ref())
                    .is_some_and(|a| !a.is_empty())
            })
            .count(),
        suspended: items
            .iter()
            .filter(|c| c.spec.suspend.unwrap_or(false))
            .count(),
    });

    // ---- 资源 ----
    if raw.nodes.is_some() {
        let sum = |pick: fn(&NodeItem) -> Option<u64>| -> Option<u64> {
            let values: Vec<u64> = nodes.iter().filter_map(pick).collect();
            (!values.is_empty()).then(|| values.iter().sum())
        };
        out.capacity = Some(Capacity {
            cpu_allocatable_m: sum(|n| n.cpu_allocatable_m).unwrap_or(0),
            mem_allocatable: sum(|n| n.mem_allocatable).unwrap_or(0),
            cpu_requested_m: sum(|n| n.cpu_requested_m),
            mem_requested: sum(|n| n.mem_requested),
            cpu_used_m: sum(|n| n.cpu_used_m),
            mem_used: sum(|n| n.mem_used),
        });
        out.nodes = Some(NodesView {
            total: nodes.len(),
            ready: nodes.iter().filter(|n| n.ready).count(),
        });
    }
    out.node_items = nodes;

    // ---- 事件 ----
    out.events = raw.events.as_ref().map(|events| {
        let mut items: Vec<EventItem> = events
            .iter()
            .map(|e| EventItem {
                reason: e.reason.clone().unwrap_or_default(),
                kind: e.involved_object.kind.clone().unwrap_or_default(),
                namespace: e.involved_object.namespace.clone(),
                name: e.involved_object.name.clone().unwrap_or_default(),
                message: e.message.clone().unwrap_or_default(),
                count: i64::from(
                    e.series
                        .as_ref()
                        .and_then(|s| s.count)
                        .or(e.count)
                        .unwrap_or(1),
                ),
                last_seen: e
                    .series
                    .as_ref()
                    .and_then(|s| s.last_observed_time.as_ref())
                    .map(|t| t.0.as_second())
                    .or_else(|| e.last_timestamp.as_ref().map(|t| t.0.as_second()))
                    .or_else(|| e.event_time.as_ref().map(|t| t.0.as_second())),
            })
            .collect();
        items.sort_by(|a, b| b.last_seen.cmp(&a.last_seen));
        let warnings = items.len();
        items.truncate(MAX_EVENTS);
        EventsView {
            warnings,
            truncated: warnings >= EVENT_LIMIT as usize,
            items,
        }
    });

    // 严重的在前；同级里节点和工作负载排在一个个 Pod 前面（它们通常是原因，Pod 是表现）。
    unhealthy.sort_by(|a, b| {
        (a.severity != "bad", a.kind == "Pod", &a.namespace, &a.name).cmp(&(
            b.severity != "bad",
            b.kind == "Pod",
            &b.namespace,
            &b.name,
        ))
    });
    out.unhealthy_total = unhealthy.len();
    unhealthy.truncate(MAX_UNHEALTHY);
    out.unhealthy = unhealthy;
    out
}

// ---------------------------------------------------------------------------
// 取数
// ---------------------------------------------------------------------------

fn explain(error: &kube::Error) -> (bool, String) {
    match error {
        kube::Error::Api(status) if status.code == 403 => (
            true,
            t!("no permission to list", "没有 list 权限").to_owned(),
        ),
        other => (
            false,
            other
                .to_string()
                .lines()
                .next()
                .unwrap_or_default()
                .to_owned(),
        ),
    }
}

/// 列出一类资源。失败时说明是没权限还是别的故障。
async fn list<K>(
    client: &kube::Client,
    kind: &'static str,
    params: &ListParams,
) -> Result<Vec<K>, Denied>
where
    K: Resource<DynamicType = ()> + Clone + DeserializeOwned + std::fmt::Debug,
{
    let api = Api::<K>::all(client.clone());
    match tokio::time::timeout(LIST_TIMEOUT, api.list(params)).await {
        Ok(Ok(list)) => Ok(list.items),
        Ok(Err(e)) => {
            let (forbidden, error) = explain(&e);
            Err(Denied {
                kind,
                forbidden,
                error,
            })
        }
        Err(_) => Err(Denied {
            kind,
            forbidden: false,
            error: t!("timed out", "超时").to_owned(),
        }),
    }
}

/// metrics-server 的节点用量。没装、没权限都返回 `None`：这是可选项，不报错。
async fn node_usage(client: &kube::Client) -> Option<HashMap<String, (u64, u64)>> {
    let gvk = GroupVersionKind::gvk("metrics.k8s.io", "v1beta1", "NodeMetrics");
    let api = Api::<DynamicObject>::all_with(
        client.clone(),
        &ApiResource::from_gvk_with_plural(&gvk, "nodes"),
    );
    let list = tokio::time::timeout(LIST_TIMEOUT, api.list(&ListParams::default()))
        .await
        .ok()?
        .ok()?;
    Some(
        list.items
            .into_iter()
            .filter_map(|item| {
                let usage = item.data.get("usage")?;
                Some((
                    item.metadata.name?,
                    (
                        cpu_millis(usage.get("cpu")?.as_str()?)?,
                        bytes(usage.get("memory")?.as_str()?)?,
                    ),
                ))
            })
            .collect(),
    )
}

async fn fetch(client: &kube::Client, cluster: Option<String>) -> ClusterOverview {
    let all = ListParams::default();
    let warnings = ListParams::default()
        .fields("type=Warning")
        .limit(EVENT_LIMIT);
    let (
        nodes,
        namespaces,
        pods,
        deployments,
        statefulsets,
        daemonsets,
        jobs,
        cronjobs,
        services,
        ingresses,
        events,
        usage,
        version,
    ) = tokio::join!(
        list::<Node>(client, "nodes", &all),
        list::<Namespace>(client, "namespaces", &all),
        list::<Pod>(client, "pods", &all),
        list::<Deployment>(client, "deployments", &all),
        list::<StatefulSet>(client, "statefulsets", &all),
        list::<DaemonSet>(client, "daemonsets", &all),
        list::<Job>(client, "jobs", &all),
        list::<CronJob>(client, "cronjobs", &all),
        list::<K8sService>(client, "services", &all),
        list::<Ingress>(client, "ingresses", &all),
        list::<Event>(client, "events", &warnings),
        node_usage(client),
        tokio::time::timeout(LIST_TIMEOUT, client.apiserver_version()),
    );
    let mut denied = Vec::new();
    macro_rules! ok {
        ($result:expr) => {
            match $result {
                Ok(items) => Some(items),
                Err(e) => {
                    denied.push(e);
                    None
                }
            }
        };
    }
    let raw = Raw {
        nodes: ok!(nodes),
        namespaces: ok!(namespaces),
        pods: ok!(pods),
        deployments: ok!(deployments),
        statefulsets: ok!(statefulsets),
        daemonsets: ok!(daemonsets),
        jobs: ok!(jobs),
        cronjobs: ok!(cronjobs),
        services: ok!(services).map(|v| v.len()),
        ingresses: ok!(ingresses).map(|v| v.len()),
        events: ok!(events),
        node_usage: usage,
    };
    let now = auth::unix_now();
    let mut out = summarize(&raw, i64::try_from(now).unwrap_or(i64::MAX));
    out.cluster = cluster;
    out.kubernetes = version.ok().and_then(Result::ok).map(|v| v.git_version);
    out.fetched_at = now;
    out.denied = denied;
    out
}

/// 最近一次取回的结果。用异步锁：同时来的请求等同一轮 list，而不是各打一轮。
#[derive(Default)]
pub struct Cache {
    slot: tokio::sync::Mutex<Option<(Instant, Arc<ClusterOverview>)>>,
}

pub async fn overview(State(state): State<Arc<AppState>>) -> ApiResult<Json<ClusterOverview>> {
    let client = match state.cluster() {
        Cluster::Ready { client, .. } => client,
        Cluster::Connecting => {
            return Err(ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                t!(
                    "still connecting to the cluster, try again in a moment",
                    "还在连接集群，请稍后再试"
                ),
            ));
        }
        Cluster::Failed(e) => {
            return Err(ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                tf!("cannot reach the cluster: {e}", "连不上集群：{e}"),
            ));
        }
    };
    let mut slot = state.cluster_cache.slot.lock().await;
    if let Some((at, cached)) = slot.as_ref()
        && at.elapsed() < TTL
    {
        return Ok(Json(ClusterOverview::clone(cached)));
    }
    let fresh = Arc::new(fetch(&client, state.settings().cluster).await);
    *slot = Some((Instant::now(), fresh.clone()));
    Ok(Json(ClusterOverview::clone(&fresh)))
}

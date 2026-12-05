//! KEDA HTTP Add-on 支持（可选模块，decisions.md D13）。
//!
//! 只在集群里检测到 KEDA 和 HTTP Add-on 的 CRD、且当前身份读得到时才启用；否则整个模块不参与，
//! "没有后端 Pod"一律按异常处理。启用后只做一件事：给 Service 标上"它由 KEDA 伸缩，
//! 以及此刻没有 Pod 是否说得通"（[`KedaScale`]）。
//!
//! 关联方式（HTTP Add-on 的 `InterceptorRoute`，v1beta1）：
//! `InterceptorRoute.spec.target.service` 指向 Service；同 namespace 里 trigger 的
//! `metadata.interceptorRoute` 等于该路由名的 `ScaledObject` 负责伸缩它的工作负载。
//!
//! 只读（list / watch）这两种对象，不读 `TriggerAuthentication`，也不读 Secret。
//! trigger 的 metadata 里可能有连接串，反序列化时只取 `interceptorRoute` 一个键，其余不进内存。

use crate::t;
use std::borrow::{Borrow, Cow};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

use k8s_openapi::NamespaceResourceScope;
use k8s_openapi::api::core::v1::Pod;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use kube::api::ListParams;
use kube::runtime::reflector::{self, Store};
use kube::{Api, Resource};
use serde::Deserialize;
use tokio::sync::{Notify, watch};
use tokio::task::JoinHandle;
use tracing::{info, warn};

use crate::model::{KedaScale, ServiceRef, ServiceView};

/// 多久重新检测一次 KEDA 在不在（之后才装上、被卸载、权限变化）。
const REDETECT_INTERVAL: Duration = Duration::from_secs(60);
/// 检测到之后，等两个 reflector 首次同步的上限。
const SYNC_TIMEOUT: Duration = Duration::from_secs(30);

// ---------- 对象（只含用到的字段） ----------

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Condition {
    #[serde(rename = "type", default)]
    pub type_: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Status {
    #[serde(default)]
    pub conditions: Vec<Condition>,
}

impl Status {
    fn condition(&self, type_: &str) -> Option<&Condition> {
        self.conditions.iter().find(|c| c.type_ == type_)
    }

    fn is(&self, type_: &str, status: &str) -> bool {
        self.condition(type_).is_some_and(|c| c.status == status)
    }

    /// 例：`ScaledObjectCheckFailed: target not found`。
    fn why(&self, type_: &str) -> String {
        let c = self.condition(type_);
        let reason = c.and_then(|c| c.reason.as_deref()).unwrap_or_default();
        let message = c.and_then(|c| c.message.as_deref()).unwrap_or_default();
        match (reason.is_empty(), message.is_empty()) {
            (false, false) => format!("{reason}: {message}"),
            (false, true) => reason.to_owned(),
            (true, false) => message.to_owned(),
            (true, true) => "no reason given".to_owned(),
        }
    }
}

/// `keda.sh/v1alpha1` `ScaledObject`。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct ScaledObject {
    #[serde(default)]
    pub metadata: ObjectMeta,
    #[serde(default)]
    pub spec: ScaledObjectSpec,
    #[serde(default)]
    pub status: Status,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScaledObjectSpec {
    #[serde(default)]
    pub min_replica_count: Option<i32>,
    #[serde(default)]
    pub idle_replica_count: Option<i32>,
    #[serde(default)]
    pub triggers: Vec<Trigger>,
    #[serde(default)]
    pub scale_target_ref: ScaleTargetRef,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct ScaleTargetRef {
    #[serde(default)]
    pub name: Option<String>,
    /// 缺省为 Deployment。
    #[serde(default)]
    pub kind: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Trigger {
    #[serde(default)]
    pub metadata: TriggerMetadata,
}

/// trigger metadata 里只认这一个键；其余（可能含连接信息）被 serde 丢弃。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TriggerMetadata {
    #[serde(default)]
    pub interceptor_route: Option<String>,
}

/// `http.keda.sh/v1beta1` `InterceptorRoute`。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct InterceptorRoute {
    #[serde(default)]
    pub metadata: ObjectMeta,
    #[serde(default)]
    pub spec: InterceptorRouteSpec,
    #[serde(default)]
    pub status: Status,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct InterceptorRouteSpec {
    #[serde(default)]
    pub target: RouteTarget,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct RouteTarget {
    #[serde(default)]
    pub service: Option<String>,
}

macro_rules! namespaced_resource {
    ($ty:ty, $group:literal, $version:literal, $kind:literal, $plural:literal) => {
        impl Resource for $ty {
            type DynamicType = ();
            type Scope = NamespaceResourceScope;

            fn kind(_: &()) -> Cow<'_, str> {
                $kind.into()
            }
            fn group(_: &()) -> Cow<'_, str> {
                $group.into()
            }
            fn version(_: &()) -> Cow<'_, str> {
                $version.into()
            }
            fn plural(_: &()) -> Cow<'_, str> {
                $plural.into()
            }
            fn meta(&self) -> &ObjectMeta {
                &self.metadata
            }
            fn meta_mut(&mut self) -> &mut ObjectMeta {
                &mut self.metadata
            }
        }
    };
}

namespaced_resource!(
    ScaledObject,
    "keda.sh",
    "v1alpha1",
    "ScaledObject",
    "scaledobjects"
);
namespaced_resource!(
    InterceptorRoute,
    "http.keda.sh",
    "v1beta1",
    "InterceptorRoute",
    "interceptorroutes"
);

fn prune_scaled_object(o: &mut ScaledObject) {
    o.metadata.managed_fields = None;
    o.metadata.annotations = None;
}
// 注意：ScaledObject 的 labels 要保留，interceptor 靠它识别。

fn prune_route(r: &mut InterceptorRoute) {
    r.metadata.managed_fields = None;
    r.metadata.annotations = None;
}

// ---------- 关联与判定（纯函数） ----------

/// 给快照里由 KEDA 伸缩的 Service 填上 [`ServiceView::keda`]。
///
/// 只有"被某个 `InterceptorRoute` 指向、且有 `ScaledObject` 引用该路由"的 Service 才算由 KEDA 伸缩；
/// 只有路由没有 `ScaledObject` 的不算（没人会把它拉起来）。
/// 同一个 Service 对应多组对象时按 (路由名, ScaledObject 名) 排序，优先报有问题的那一组。
///
/// `pods` 用来看 HTTP Add-on 的 interceptor 自己有没有就绪的 Pod（[`interceptor_fault`]）：
/// 它坏了的时候请求进不来，KEDA 看到的却是"空闲"，所以这一条优先于其它判定。
pub fn annotate<O, R, P>(
    snapshot: &mut HashMap<ServiceRef, ServiceView>,
    objects: &[O],
    routes: &[R],
    pods: &[P],
) where
    O: Borrow<ScaledObject>,
    R: Borrow<InterceptorRoute>,
    P: Borrow<Pod>,
{
    let interceptor = interceptor_fault(objects, pods);

    // (namespace, 路由名) -> 引用它的 ScaledObject
    let mut by_route: HashMap<(&str, &str), Vec<&ScaledObject>> = HashMap::new();
    for so in objects.iter().map(Borrow::borrow) {
        let Some(ns) = so.metadata.namespace.as_deref() else {
            continue;
        };
        for trigger in &so.spec.triggers {
            if let Some(route) = trigger.metadata.interceptor_route.as_deref() {
                by_route.entry((ns, route)).or_default().push(so);
            }
        }
    }

    // Service -> (路由名, ScaledObject 名) -> 判定；BTreeMap 保证结果与输入顺序无关。
    let mut found: HashMap<ServiceRef, BTreeMap<(&str, &str), Option<String>>> = HashMap::new();
    for route in routes.iter().map(Borrow::borrow) {
        let (Some(ns), Some(route_name), Some(service)) = (
            route.metadata.namespace.as_deref(),
            route.metadata.name.as_deref(),
            route.spec.target.service.as_deref(),
        ) else {
            continue;
        };
        for so in by_route.get(&(ns, route_name)).into_iter().flatten() {
            let Some(so_name) = so.metadata.name.as_deref() else {
                continue;
            };
            found
                .entry(ServiceRef::new(ns, service))
                .or_default()
                .insert(
                    (route_name, so_name),
                    interceptor.clone().or_else(|| zero_fault(route, so)),
                );
        }
    }

    for (service, pairs) in found {
        let Some(view) = snapshot.get_mut(&service) else {
            continue;
        };
        let pick = pairs
            .iter()
            .find(|(_, fault)| fault.is_some())
            .or_else(|| pairs.iter().next());
        if let Some(((_, so_name), fault)) = pick {
            view.keda = Some(KedaScale {
                scaled_object: (*so_name).to_owned(),
                zero_fault: fault.clone(),
            });
        }
    }
}

/// HTTP Add-on 的 chart 给 interceptor 自己的 `ScaledObject` 打的 label。
const INTERCEPTOR_LABELS: [(&str, &str); 2] = [
    ("app.kubernetes.io/name", "http-add-on"),
    ("app.kubernetes.io/component", "interceptor"),
];

/// interceptor 在全集群一个就绪的 Pod 都没有时返回原因。
///
/// interceptor 是所有缩到 0 的服务的入口：它不在，请求到不了 KEDA，服务不会被唤醒，
/// 而 `ScaledObject` 仍显示空闲。它靠 chart 打的 label 识别；找不到带这组 label 的
/// `ScaledObject`（比如关掉了 interceptor 的自动伸缩）时无从判断，返回 `None`。
pub fn interceptor_fault<O, P>(objects: &[O], pods: &[P]) -> Option<String>
where
    O: Borrow<ScaledObject>,
    P: Borrow<Pod>,
{
    // (namespace, Deployment 名)
    let targets: Vec<(&str, &str)> = objects
        .iter()
        .map(Borrow::borrow)
        .filter(|so| {
            let labels = so.metadata.labels.as_ref();
            INTERCEPTOR_LABELS
                .iter()
                .all(|(k, v)| labels.and_then(|l| l.get(*k)).map(String::as_str) == Some(*v))
        })
        .filter(|so| {
            matches!(
                so.spec.scale_target_ref.kind.as_deref(),
                None | Some("Deployment")
            )
        })
        .filter_map(|so| {
            Some((
                so.metadata.namespace.as_deref()?,
                so.spec.scale_target_ref.name.as_deref()?,
            ))
        })
        .collect();
    let (ns, name) = *targets.first()?;

    let ready = pods.iter().map(Borrow::borrow).any(|pod| {
        let owned = pod
            .metadata
            .owner_references
            .iter()
            .flatten()
            .filter(|o| o.kind == "ReplicaSet")
            .filter_map(|o| o.name.rsplit_once('-'))
            .any(|(deployment, _)| {
                targets.contains(&(
                    pod.metadata.namespace.as_deref().unwrap_or_default(),
                    deployment,
                ))
            });
        owned
            && pod.metadata.deletion_timestamp.is_none()
            && pod
                .status
                .as_ref()
                .and_then(|s| s.conditions.as_ref())
                .is_some_and(|cs| cs.iter().any(|c| c.type_ == "Ready" && c.status == "True"))
    });
    (!ready).then(|| format!("KEDA HTTP interceptor {ns}/{name} has no ready pods"))
}

/// Service 没有后端 Pod 时，按 KEDA 的状态这是否有问题。`None`：空闲缩容，说得通。
///
/// 依次看：
/// 1. 路由 `Ready=False`：interceptor 不会转发，请求进不来；
/// 2. `ScaledObject` `Ready=False`：KEDA 伸缩不了（典型：目标工作负载被删了）；
/// 3. `Paused=True`：人为暂停，算说得通；
/// 4. 既不允许缩到 0（`minReplicaCount > 0` 且没有 `idleReplicaCount: 0`）却没有 Pod；
/// 5. `Active=True`：KEDA 认为有流量、该有 Pod，却没有（Pod 建不出来，或唤醒后起不来）。
///
/// 第 5 条靠调用方的 `down_after` 容忍冷启动：Pod 一旦被创建就不再走这里。
pub fn zero_fault(route: &InterceptorRoute, so: &ScaledObject) -> Option<String> {
    let route_name = route.metadata.name.as_deref().unwrap_or_default();
    let so_name = so.metadata.name.as_deref().unwrap_or_default();

    if route.status.is("Ready", "False") {
        return Some(format!(
            "InterceptorRoute {route_name} is not ready ({})",
            route.status.why("Ready")
        ));
    }
    if so.status.is("Ready", "False") {
        return Some(format!(
            "ScaledObject {so_name} is not ready ({})",
            so.status.why("Ready")
        ));
    }
    if so.status.is("Paused", "True") {
        return None;
    }
    let min = so.spec.min_replica_count.unwrap_or(0);
    if min > 0 && so.spec.idle_replica_count != Some(0) {
        return Some(format!(
            "ScaledObject {so_name} requires at least {min} replica(s)"
        ));
    }
    if so.status.is("Active", "True") {
        return Some(format!(
            "ScaledObject {so_name} is active but no pods exist"
        ));
    }
    None
}

// ---------- 检测与 watch ----------

/// 为什么没有启用 KEDA 支持。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Absent {
    /// 集群里没有 KEDA 或 HTTP Add-on 的 CRD（apiserver 返回 404）。
    NotInstalled,
    /// 当前身份无权读取（403）。没装 KEDA 而又没授权时 apiserver 同样返回 403，两者分不出来。
    Forbidden,
    /// 其它错误（apiserver 不可达等），稍后重试。
    Unreachable,
}

#[derive(Clone)]
pub struct Stores {
    objects: Store<ScaledObject>,
    routes: Store<InterceptorRoute>,
}

impl Stores {
    pub fn annotate<P: Borrow<Pod>>(
        &self,
        snapshot: &mut HashMap<ServiceRef, ServiceView>,
        pods: &[P],
    ) {
        annotate(snapshot, &self.objects.state(), &self.routes.state(), pods);
    }
}

/// 模块的当前状态，发布循环据此决定要不要调用 [`Stores::annotate`]。
#[derive(Clone)]
pub enum Keda {
    /// 第一次检测还没出结果。
    Detecting,
    Absent(Absent),
    Watching(Stores),
}

/// 一次性检测：两种对象都 list 得到才算可用。`check` 也用它。
pub async fn detect(client: &kube::Client) -> Result<(), Absent> {
    let params = ListParams::default().limit(1);
    let objects = Api::<ScaledObject>::all(client.clone())
        .list(&params)
        .await
        .map(drop);
    let routes = Api::<InterceptorRoute>::all(client.clone())
        .list(&params)
        .await
        .map(drop);
    for result in [objects, routes] {
        match result {
            Ok(()) => {}
            Err(kube::Error::Api(status)) if status.code == 404 => {
                return Err(Absent::NotInstalled);
            }
            Err(kube::Error::Api(status)) if status.code == 403 => return Err(Absent::Forbidden),
            Err(_) => return Err(Absent::Unreachable),
        }
    }
    Ok(())
}

/// 启动检测循环。检测到 KEDA 才起 reflector；之后每 [`REDETECT_INTERVAL`] 复查一次。
/// 状态或对象变化时通过 `notify` 让发布循环重建快照。
pub fn spawn(client: kube::Client, notify: Arc<Notify>) -> watch::Receiver<Keda> {
    let (tx, rx) = watch::channel(Keda::Detecting);
    tokio::spawn(supervise(client, notify, tx));
    rx
}

async fn supervise(client: kube::Client, notify: Arc<Notify>, tx: watch::Sender<Keda>) {
    let mut running: Option<[JoinHandle<()>; 2]> = None;
    let mut last_absent: Option<Absent> = None;

    loop {
        match (detect(&client).await, running.is_some()) {
            (Ok(()), true) => {}
            (Ok(()), false) => {
                let (objects, objects_writer) = reflector::store::<ScaledObject>();
                let (routes, routes_writer) = reflector::store::<InterceptorRoute>();
                let tasks = [
                    tokio::spawn(super::drive(
                        Api::<ScaledObject>::all(client.clone()),
                        objects_writer,
                        prune_scaled_object,
                        notify.clone(),
                    )),
                    tokio::spawn(super::drive(
                        Api::<InterceptorRoute>::all(client.clone()),
                        routes_writer,
                        prune_route,
                        notify.clone(),
                    )),
                ];
                let synced = tokio::time::timeout(SYNC_TIMEOUT, async {
                    tokio::join!(objects.wait_until_ready(), routes.wait_until_ready())
                })
                .await;
                if matches!(synced, Ok((Ok(()), Ok(())))) {
                    info!(
                        "{}",
                        t!(
                            "KEDA HTTP Add-on detected: Services it scales are reported per the scaled_to_zero policy when idle at zero",
                            "检测到 KEDA HTTP Add-on：由它伸缩的 Service 空闲缩到 0 时按 scaled_to_zero 策略上报"
                        )
                    );
                    running = Some(tasks);
                    last_absent = None;
                    tx.send_replace(Keda::Watching(Stores { objects, routes }));
                    notify.notify_one();
                } else {
                    warn!(
                        "{}",
                        t!(
                            "timed out on the first sync of KEDA objects, will retry",
                            "KEDA 对象首次同步超时，稍后重试"
                        )
                    );
                    tasks.iter().for_each(JoinHandle::abort);
                    publish_absent(&tx, &notify, Absent::Unreachable);
                }
            }
            // 已经在 watch 时的偶发错误：保留现有数据，等下一轮。
            (Err(Absent::Unreachable), true) => {}
            (Err(absent), _) => {
                if let Some(tasks) = running.take() {
                    tasks.iter().for_each(JoinHandle::abort);
                }
                if last_absent != Some(absent) {
                    match absent {
                        Absent::NotInstalled => info!(
                            "{}",
                            t!(
                                "KEDA HTTP Add-on not detected: Services with no backend Pods are treated as unhealthy",
                                "未检测到 KEDA HTTP Add-on：没有后端 Pod 的 Service 一律按异常处理"
                            )
                        ),
                        Absent::Forbidden => warn!(
                            "{}",
                            t!(
                                "not allowed to read keda.sh / http.keda.sh objects, KEDA support is off: Services with no backend Pods are treated as unhealthy. \
                                 If KEDA is installed, re-apply PawPulse's RBAC manifest",
                                "无权读取 keda.sh / http.keda.sh 的对象，KEDA 支持未启用：没有后端 Pod 的 Service 一律按异常处理。\
                                 集群装了 KEDA 的话请重新 apply PawPulse 的 RBAC 清单"
                            )
                        ),
                        Absent::Unreachable => {
                            warn!(
                                "{}",
                                t!(
                                    "apiserver error while detecting KEDA, will retry",
                                    "检测 KEDA 时访问 apiserver 出错，稍后重试"
                                )
                            )
                        }
                    }
                    last_absent = Some(absent);
                }
                publish_absent(&tx, &notify, absent);
            }
        }

        tokio::select! {
            _ = tx.closed() => {
                if let Some(tasks) = running.take() {
                    tasks.iter().for_each(JoinHandle::abort);
                }
                return;
            }
            _ = tokio::time::sleep(REDETECT_INTERVAL) => {}
        }
    }
}

fn publish_absent(tx: &watch::Sender<Keda>, notify: &Notify, absent: Absent) {
    let changed = tx.send_if_modified(|cur| {
        if matches!(cur, Keda::Absent(a) if *a == absent) {
            false
        } else {
            *cur = Keda::Absent(absent);
            true
        }
    });
    if changed {
        notify.notify_one();
    }
}

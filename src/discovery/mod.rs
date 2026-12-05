//! 集群发现：watch Service / EndpointSlice / Pod，发布 `Snapshot`。
//! 检测到 KEDA HTTP Add-on 时另外 watch 它的对象（见 [`keda`]）。

pub mod index;
pub mod keda;
pub mod prune;

use crate::t;
use std::fmt::Debug;
use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;

use futures::{StreamExt, TryStreamExt};
use k8s_openapi::api::core::v1::{Pod, Service};
use k8s_openapi::api::discovery::v1::EndpointSlice;
use kube::runtime::WatchStreamExt;
use kube::runtime::reflector::{self, Store};
use kube::runtime::watcher::{self, watcher};
use kube::{Api, Resource};
use serde::de::DeserializeOwned;
use tokio::sync::{Notify, watch};
use tracing::{debug, warn};

use crate::model::Snapshot;

/// store 变化后的去抖时间。
pub const DEBOUNCE: Duration = Duration::from_millis(500);
/// 首份快照最多为 KEDA 的首次检测等多久。
const KEDA_DETECT_TIMEOUT: Duration = Duration::from_secs(10);

/// `node_name` 为 `Some` 时 `local_pods` 只含该节点的 Pod；`None` 不过滤（discover 用）。
///
/// 初值为 `None`，表示尚未完成首次同步；三个 reflector 都 list 完成后才发布 `Some`。
/// 必须在 tokio 运行时内调用。
pub fn spawn_discovery(
    client: kube::Client,
    node_name: Option<String>,
) -> watch::Receiver<Option<Snapshot>> {
    let (tx, rx) = watch::channel(None);
    let notify = Arc::new(Notify::new());

    let (svc_store, svc_writer) = reflector::store::<Service>();
    let (slice_store, slice_writer) = reflector::store::<EndpointSlice>();
    let (pod_store, pod_writer) = reflector::store::<Pod>();

    tokio::spawn(drive(
        Api::<Service>::all(client.clone()),
        svc_writer,
        prune::prune_service,
        notify.clone(),
    ));
    tokio::spawn(drive(
        Api::<EndpointSlice>::all(client.clone()),
        slice_writer,
        prune::prune_endpoint_slice,
        notify.clone(),
    ));
    let keda = keda::spawn(client.clone(), notify.clone());
    tokio::spawn(drive(
        Api::<Pod>::all(client),
        pod_writer,
        prune::prune_pod,
        notify.clone(),
    ));

    tokio::spawn(publish_loop(
        svc_store,
        slice_store,
        pod_store,
        keda,
        node_name,
        notify,
        tx,
    ));
    rx
}

/// 驱动一个 reflector：watch → 裁剪 → 写入 store，每个成功事件通知发布循环。
pub(crate) async fn drive<K>(
    api: Api<K>,
    writer: reflector::store::Writer<K>,
    prune: fn(&mut K),
    notify: Arc<Notify>,
) where
    K: Resource<DynamicType = ()> + Clone + DeserializeOwned + Debug + Send + Sync + 'static,
{
    let stream = watcher(api, watcher::Config::default())
        .default_backoff()
        .map_ok(move |ev| ev.modify(prune));
    let mut stream = pin!(reflector::reflector(writer, stream));
    while let Some(ev) = stream.next().await {
        match ev {
            Ok(_) => notify.notify_one(),
            Err(e) => {
                warn!(kind = std::any::type_name::<K>(), error = %e, "{}", t!("discovery watcher failed, backing off", "发现 watcher 出错，将退避重试"))
            }
        }
    }
}

/// 三个 store 都就绪后发布首份快照，之后每次变化去抖 `DEBOUNCE` 再重建。
async fn publish_loop(
    svc: Store<Service>,
    slices: Store<EndpointSlice>,
    pods: Store<Pod>,
    mut keda: watch::Receiver<keda::Keda>,
    node_name: Option<String>,
    notify: Arc<Notify>,
    tx: watch::Sender<Option<Snapshot>>,
) {
    let (a, b, c) = tokio::join!(
        svc.wait_until_ready(),
        slices.wait_until_ready(),
        pods.wait_until_ready()
    );
    if a.is_err() || b.is_err() || c.is_err() {
        warn!(
            "{}",
            t!(
                "discovery reflector exited before its first sync",
                "发现 reflector 在首次同步前退出"
            )
        );
        return;
    }
    // 等 KEDA 的首次检测出结果再发布：否则刚启动时空闲缩到 0 的服务会先被当成"没人管"。
    // 检测只是两次 list，有上限地等；超时就先按没有 KEDA 发布，检测完成后会重建快照。
    let _ = tokio::time::timeout(
        KEDA_DETECT_TIMEOUT,
        keda.wait_for(|k| !matches!(k, keda::Keda::Detecting)),
    )
    .await;

    loop {
        let pod_list = pods.state();
        let mut services = index::build_snapshot(
            &svc.state(),
            &slices.state(),
            &pod_list,
            node_name.as_deref(),
        );
        let stores = match &*keda.borrow() {
            keda::Keda::Watching(stores) => Some(stores.clone()),
            _ => None,
        };
        if let Some(stores) = stores {
            stores.annotate(&mut services, &pod_list);
        }
        let snapshot: Snapshot = Arc::new(services);
        let changed = tx.send_if_modified(|cur| {
            if cur.as_ref() == Some(&snapshot) {
                false
            } else {
                *cur = Some(snapshot.clone());
                true
            }
        });
        if changed {
            debug!(
                services = snapshot.len(),
                "{}",
                t!("publishing a new discovery snapshot", "发布新的发现快照")
            );
        }
        if tx.is_closed() {
            return;
        }
        notify.notified().await;
        tokio::time::sleep(DEBOUNCE).await;
    }
}

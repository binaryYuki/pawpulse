//! Service→EndpointSlice→Pod→工作负载 的关联（纯函数，不依赖 kube client）。

use std::borrow::Borrow;
use std::collections::{BTreeMap, HashMap};
use std::net::IpAddr;

use k8s_openapi::api::core::v1::{Container, Pod, Service};
use k8s_openapi::api::discovery::v1::EndpointSlice;
use k8s_openapi::apimachinery::pkg::util::intstr::IntOrString;

use crate::model::{
    PodView, Scheme, ServicePort, ServiceRef, ServiceView, SuggestedHttp, Workload,
};

/// EndpointSlice 归属 Service 的 label。
pub const SERVICE_NAME_LABEL: &str = "kubernetes.io/service-name";

/// 由对象切片构建每个 Service 的视图。
///
/// - `node_name` 为 `Some` 时 `local_pods` 只含 `spec.nodeName` 相等的 Pod，`None` 不过滤。
/// - 无 selector / 无 EndpointSlice 的 Service 仍会出现，`local_pods` 为空。
/// - 输出中 `local_pods` 按 Pod 名排序，保证快照可比较。
pub fn build_snapshot<S, E, P>(
    services: &[S],
    slices: &[E],
    pods: &[P],
    node_name: Option<&str>,
) -> HashMap<ServiceRef, ServiceView>
where
    S: Borrow<Service>,
    E: Borrow<EndpointSlice>,
    P: Borrow<Pod>,
{
    // (namespace, pod 名) -> Pod
    let pod_index: HashMap<(&str, &str), &Pod> = pods
        .iter()
        .map(Borrow::borrow)
        .filter_map(|p| {
            Some((
                (
                    p.metadata.namespace.as_deref()?,
                    p.metadata.name.as_deref()?,
                ),
                p,
            ))
        })
        .collect();

    // (namespace, service 名) -> 后端 Pod 名集合（BTreeMap 去重并排序）
    let mut backends: HashMap<(&str, &str), BTreeMap<&str, &Pod>> = HashMap::new();
    for slice in slices.iter().map(Borrow::borrow) {
        let Some(ns) = slice.metadata.namespace.as_deref() else {
            continue;
        };
        let Some(svc_name) = slice
            .metadata
            .labels
            .as_ref()
            .and_then(|l| l.get(SERVICE_NAME_LABEL))
        else {
            continue;
        };
        for ep in slice.endpoints.iter().flatten() {
            let Some(target) = ep.target_ref.as_ref() else {
                continue;
            };
            if target.kind.as_deref() != Some("Pod") {
                continue;
            }
            let Some(pod_name) = target.name.as_deref() else {
                continue;
            };
            let pod_ns = target.namespace.as_deref().unwrap_or(ns);
            if let Some(pod) = pod_index.get(&(pod_ns, pod_name)) {
                backends
                    .entry((ns, svc_name.as_str()))
                    .or_default()
                    .insert(pod_name, pod);
            }
        }
    }

    let mut out = HashMap::new();
    for svc in services.iter().map(Borrow::borrow) {
        let (Some(ns), Some(name)) = (
            svc.metadata.namespace.as_deref(),
            svc.metadata.name.as_deref(),
        ) else {
            continue;
        };
        let sref = ServiceRef::new(ns, name);
        let empty = BTreeMap::new();
        let backend = backends.get(&(ns, name)).unwrap_or(&empty);

        let spec = svc.spec.as_ref();
        let cluster_ip = spec
            .and_then(|s| s.cluster_ip.as_deref())
            .and_then(|ip| ip.parse::<IpAddr>().ok());
        let ports = spec
            .and_then(|s| s.ports.as_ref())
            .map(|ps| {
                ps.iter()
                    .filter_map(|p| {
                        let port = u16::try_from(p.port).ok()?;
                        let target_port = match &p.target_port {
                            None => port,
                            Some(IntOrString::Int(n)) => u16::try_from(*n).unwrap_or(port),
                            // 命名 targetPort：在后端 Pod 的容器端口里按名字解析；解析不到退回 port。
                            Some(named) => backend
                                .values()
                                .flat_map(|pod| pod.spec.iter().flat_map(|s| s.containers.iter()))
                                .find_map(|c| resolve_port(c, named))
                                .unwrap_or(port),
                        };
                        Some(ServicePort { port, target_port })
                    })
                    .collect()
            })
            .unwrap_or_default();

        let local_pods = backend
            .values()
            .filter(|p| match node_name {
                Some(n) => p.spec.as_ref().and_then(|s| s.node_name.as_deref()) == Some(n),
                None => true,
            })
            .map(|p| pod_view(p))
            .collect();

        let workload = backend.values().find_map(|p| workload_of(p));
        let suggested_http = suggest_http(svc, backend.values().copied());
        let has_readiness_probe = !backend.is_empty()
            && backend.values().all(|p| {
                p.spec
                    .iter()
                    .flat_map(|s| s.containers.iter())
                    .any(|c| c.readiness_probe.is_some())
            });

        out.insert(
            sref.clone(),
            ServiceView {
                service: sref,
                cluster_ip,
                ports,
                local_pods,
                total_pods: backend.len(),
                workload,
                suggested_http,
                has_readiness_probe,
                keda: None,
            },
        );
    }
    out
}

fn pod_view(pod: &Pod) -> PodView {
    let status = pod.status.as_ref();
    let ready = status
        .and_then(|s| s.conditions.as_ref())
        .is_some_and(|cs| cs.iter().any(|c| c.type_ == "Ready" && c.status == "True"))
        // 正在终止的 Pod 已被摘出 Service（EndpointSlice 里 ready=false），不算就绪后端。
        && pod.metadata.deletion_timestamp.is_none();
    let statuses = status
        .and_then(|s| s.container_statuses.as_deref())
        .unwrap_or_default();
    let restarts = statuses
        .iter()
        .map(|c| u32::try_from(c.restart_count).unwrap_or(0))
        .fold(0u32, u32::saturating_add);
    let oom_killed = statuses.iter().any(|c| {
        c.last_state
            .as_ref()
            .and_then(|s| s.terminated.as_ref())
            .is_some_and(|t| t.reason.as_deref() == Some("OOMKilled"))
    });
    PodView {
        name: pod.metadata.name.clone().unwrap_or_default(),
        ip: status
            .and_then(|s| s.pod_ip.as_deref())
            .and_then(|ip| ip.parse().ok()),
        ready,
        restarts,
        oom_killed,
    }
}

/// 按 D4：ReplicaSet 视为 Deployment，名字去掉 pod-template-hash 后缀。
fn workload_of(pod: &Pod) -> Option<Workload> {
    let owner = pod.metadata.owner_references.as_ref()?.first()?;
    match owner.kind.as_str() {
        "ReplicaSet" => {
            let name = owner
                .name
                .rsplit_once('-')
                .map_or(owner.name.as_str(), |(base, _)| base);
            Some(Workload {
                kind: "Deployment".into(),
                name: name.to_owned(),
            })
        }
        kind => Some(Workload {
            kind: kind.to_owned(),
            name: owner.name.clone(),
        }),
    }
}

/// 把容器端口引用（数字或名字）解析成数字。
fn resolve_port(container: &Container, port: &IntOrString) -> Option<u16> {
    match port {
        IntOrString::Int(n) => u16::try_from(*n).ok(),
        IntOrString::String(name) => container
            .ports
            .as_ref()?
            .iter()
            .find(|p| p.name.as_deref() == Some(name.as_str()))
            .and_then(|p| u16::try_from(p.container_port).ok()),
    }
}

/// 任一后端 Pod 的容器 readinessProbe.httpGet 端口命中 Service 的 targetPort 时返回探测建议。
fn suggest_http<'a>(svc: &Service, pods: impl Iterator<Item = &'a Pod>) -> Option<SuggestedHttp> {
    let svc_ports = svc.spec.as_ref()?.ports.as_ref()?;
    for pod in pods {
        for container in pod.spec.iter().flat_map(|s| s.containers.iter()) {
            let Some(http) = container
                .readiness_probe
                .as_ref()
                .and_then(|p| p.http_get.as_ref())
            else {
                continue;
            };
            let Some(probe_port) = resolve_port(container, &http.port) else {
                continue;
            };
            // targetPort 缺省等于 port；命名 targetPort 在该容器的 ports 里解析。
            let hit = svc_ports.iter().any(|sp| {
                let target = match &sp.target_port {
                    Some(t) => resolve_port(container, t),
                    None => u16::try_from(sp.port).ok(),
                };
                target == Some(probe_port)
            });
            if hit {
                let path = http.path.clone().unwrap_or_else(|| "/".to_owned());
                let scheme = match http.scheme.as_deref() {
                    Some(s) if s.eq_ignore_ascii_case("HTTPS") => Scheme::Https,
                    _ => Scheme::Http,
                };
                return Some(SuggestedHttp {
                    port: probe_port,
                    path,
                    scheme,
                });
            }
        }
    }
    None
}

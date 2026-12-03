//! 写入 reflector store 之前的对象裁剪，目标是压低常驻内存。
//!
//! 只保留关联逻辑（`index.rs`）真正读取的字段；裁剪后的对象不得再用于别的用途。

use k8s_openapi::api::core::v1::{
    Container, ContainerStatus, Pod, PodSpec, PodStatus, Probe, Service,
};
use k8s_openapi::api::discovery::v1::{Endpoint, EndpointConditions, EndpointSlice};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;

/// 去掉所有对象都不需要的元数据：managedFields 与 annotations。
fn trim_meta(meta: &mut ObjectMeta) {
    meta.managed_fields = None;
    meta.annotations = None;
}

/// Service：去掉 status 与元数据噪音，spec 全保留（体积很小）。
pub fn prune_service(svc: &mut Service) {
    trim_meta(&mut svc.metadata);
    svc.status = None;
}

/// EndpointSlice：保留 label（关联键）、ports、endpoint 的地址/ready/targetRef。
pub fn prune_endpoint_slice(slice: &mut EndpointSlice) {
    trim_meta(&mut slice.metadata);
    for ep in slice.endpoints.iter_mut().flatten() {
        let ready = ep.conditions.as_ref().and_then(|c| c.ready);
        *ep = Endpoint {
            addresses: std::mem::take(&mut ep.addresses),
            conditions: Some(EndpointConditions {
                ready,
                ..Default::default()
            }),
            target_ref: ep.target_ref.take(),
            ..Default::default()
        };
    }
}

/// Pod：spec 只留 `nodeName`、容器 `ports`、`readinessProbe`（仅保留 httpGet 细节）；
/// status 只留 podIP、conditions、容器的 restartCount 与 lastState.terminated.reason。
pub fn prune_pod(pod: &mut Pod) {
    trim_meta(&mut pod.metadata);
    pod.metadata.labels = None;

    if let Some(spec) = pod.spec.take() {
        let containers = spec
            .containers
            .into_iter()
            .map(|c| Container {
                name: c.name,
                ports: c.ports,
                // 非 httpGet 的探针（tcp/exec/grpc）留一个空壳，表示"配了 readinessProbe"。
                readiness_probe: c.readiness_probe.map(|p| Probe {
                    http_get: p.http_get,
                    ..Default::default()
                }),
                ..Default::default()
            })
            .collect();
        pod.spec = Some(PodSpec {
            node_name: spec.node_name,
            containers,
            ..Default::default()
        });
    }

    if let Some(status) = pod.status.take() {
        let container_statuses = status.container_statuses.map(|list| {
            list.into_iter()
                .map(|cs| ContainerStatus {
                    name: cs.name,
                    ready: cs.ready,
                    restart_count: cs.restart_count,
                    last_state: cs.last_state.map(|mut st| {
                        st.running = None;
                        st.waiting = None;
                        if let Some(t) = st.terminated.as_mut() {
                            t.message = None;
                        }
                        st
                    }),
                    ..Default::default()
                })
                .collect()
        });
        pod.status = Some(PodStatus {
            pod_ip: status.pod_ip,
            conditions: status.conditions,
            container_statuses,
            ..Default::default()
        });
    }
}

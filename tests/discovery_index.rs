//! 发现索引的纯函数测试，只使用 tests/fixtures/discovery 下的 YAML。

use std::collections::HashMap;

use k8s_openapi::api::core::v1::{Pod, Service};
use k8s_openapi::api::discovery::v1::EndpointSlice;
use pawpulse::discovery::index::build_snapshot;
use pawpulse::discovery::prune::{prune_endpoint_slice, prune_pod, prune_service};
use pawpulse::model::{Scheme, ServicePort, ServiceRef, ServiceView, SuggestedHttp};
use serde::Deserialize;

fn load<K: for<'de> Deserialize<'de>>(file: &str) -> Vec<K> {
    let path = format!(
        "{}/tests/fixtures/discovery/{file}",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("读取 {path}: {e}"));
    serde_yaml_ng::Deserializer::from_str(&text)
        .map(|doc| K::deserialize(doc).unwrap_or_else(|e| panic!("解析 {file}: {e}")))
        .collect()
}

fn snapshot(node: Option<&str>) -> HashMap<ServiceRef, ServiceView> {
    let svcs: Vec<Service> = load("services.yaml");
    let slices: Vec<EndpointSlice> = load("endpointslices.yaml");
    let pods: Vec<Pod> = load("pods.yaml");
    build_snapshot(&svcs, &slices, &pods, node)
}

fn names(v: &ServiceView) -> Vec<&str> {
    v.local_pods.iter().map(|p| p.name.as_str()).collect()
}

#[test]
fn discovery_normal_service() {
    let snap = snapshot(None);
    assert_eq!(snap.len(), 3);
    let v = &snap[&ServiceRef::new("shop", "web")];
    assert_eq!(v.cluster_ip, Some("10.43.0.10".parse().unwrap()));
    // 命名 targetPort `http` 解析为容器端口 8080
    assert_eq!(
        v.ports,
        vec![
            ServicePort {
                port: 80,
                target_port: 8080
            },
            ServicePort {
                port: 9100,
                target_port: 9100
            },
        ]
    );
    assert_eq!(v.service_port_for(8080), Some(80));
    assert_eq!(v.service_port_for(9100), Some(9100));
    assert_eq!(v.service_port_for(1234), None);
    let w = v.workload.as_ref().expect("应有 workload");
    assert_eq!((w.kind.as_str(), w.name.as_str()), ("Deployment", "web"));
    // 命名端口 http 解析为 8080；other namespace 的同名 slice 不得串线
    assert_eq!(
        v.suggested_http,
        Some(SuggestedHttp {
            port: 8080,
            path: "/healthz".to_owned(),
            scheme: Scheme::Http
        })
    );
    assert_eq!(names(v), ["web-6d5f7c9b8-aaaaa", "web-6d5f7c9b8-bbbbb"]);
    let a = &v.local_pods[0];
    assert!(a.ready);
    assert_eq!(a.ip, Some("10.42.0.5".parse().unwrap()));
    assert!(!v.local_pods[1].ready);
}

#[test]
fn discovery_headless_service() {
    let snap = snapshot(Some("a"));
    let v = &snap[&ServiceRef::new("shop", "db")];
    assert_eq!(v.cluster_ip, None);
    assert_eq!(names(v), ["db-0", "db-1"]);
    let w = v.workload.as_ref().expect("应有 workload");
    assert_eq!((w.kind.as_str(), w.name.as_str()), ("StatefulSet", "db"));
    assert_eq!(v.suggested_http, None);
}

#[test]
fn discovery_no_selector_no_slice() {
    let snap = snapshot(Some("a"));
    let v = &snap[&ServiceRef::new("shop", "external")];
    assert!(v.local_pods.is_empty());
    assert_eq!(v.workload, None);
    assert_eq!(v.suggested_http, None);
    assert_eq!(
        v.ports,
        vec![ServicePort {
            port: 443,
            target_port: 443
        }]
    );
}

#[test]
fn discovery_empty_inputs_do_not_panic() {
    let none: [Service; 0] = [];
    let slices: Vec<EndpointSlice> = load("endpointslices.yaml");
    let pods: Vec<Pod> = load("pods.yaml");
    assert!(build_snapshot(&none, &slices, &pods, None).is_empty());
    let svcs: Vec<Service> = load("services.yaml");
    let no_slices: [EndpointSlice; 0] = [];
    let snap = build_snapshot(&svcs, &no_slices, &pods, None);
    assert!(snap.values().all(|v| v.local_pods.is_empty()));
}

#[test]
fn discovery_node_filter() {
    let web = ServiceRef::new("shop", "web");
    let a = snapshot(Some("a"));
    assert_eq!(names(&a[&web]), ["web-6d5f7c9b8-aaaaa"]);
    let b = snapshot(Some("b"));
    assert_eq!(names(&b[&web]), ["web-6d5f7c9b8-bbbbb"]);
    let none = snapshot(Some("zzz"));
    assert!(none[&web].local_pods.is_empty());
    // 全集群后端数不受节点过滤影响：Pod 都在别的节点上不等于缩到 0。
    assert_eq!(none[&web].total_pods, snapshot(None)[&web].local_pods.len());
    assert_eq!(none[&web].no_pods(), None);
    // 过滤不影响从全部后端得到的 workload / suggested_http
    assert!(none[&web].workload.is_some());
    assert!(none[&web].suggested_http.is_some());
    assert_eq!(snapshot(None)[&web].local_pods.len(), 2);
}

#[test]
fn discovery_oom_and_restarts() {
    let snap = snapshot(Some("a"));
    let v = &snap[&ServiceRef::new("shop", "db")];
    let db0 = &v.local_pods[0];
    let db1 = &v.local_pods[1];
    assert_eq!((db0.restarts, db0.oom_killed), (0, false));
    assert_eq!((db1.restarts, db1.oom_killed), (3, true));
}

#[test]
fn discovery_prune_drops_managed_fields_and_unneeded_spec() {
    let mut pods: Vec<Pod> = load("pods.yaml");
    assert!(
        pods[0].metadata.managed_fields.is_some(),
        "fixture 应带 managedFields"
    );
    let before = snapshot(None);
    for p in &mut pods {
        prune_pod(p);
    }
    let p = &pods[0];
    assert!(p.metadata.managed_fields.is_none());
    assert!(p.metadata.annotations.is_none());
    let spec = p.spec.as_ref().unwrap();
    assert_eq!(spec.node_name.as_deref(), Some("a"));
    assert!(spec.hostname.is_none());
    let c = &spec.containers[0];
    assert!(c.image.is_none() && c.env.is_none());
    let probe = c.readiness_probe.as_ref().unwrap();
    assert!(c.ports.is_some() && probe.http_get.is_some());
    assert!(probe.period_seconds.is_none());
    let json = serde_json::to_string(p).unwrap();
    assert!(!json.contains("managedFields"));

    // 裁剪不改变索引结果
    let mut svcs: Vec<Service> = load("services.yaml");
    let mut slices: Vec<EndpointSlice> = load("endpointslices.yaml");
    svcs.iter_mut().for_each(prune_service);
    slices.iter_mut().for_each(prune_endpoint_slice);
    assert_eq!(build_snapshot(&svcs, &slices, &pods, None), before);
}

#[test]
fn discovery_https_readiness_probe_keeps_scheme() {
    let mut pods: Vec<Pod> = load("pods.yaml");
    for pod in &mut pods {
        for c in pod.spec.iter_mut().flat_map(|s| s.containers.iter_mut()) {
            if let Some(http) = c.readiness_probe.as_mut().and_then(|p| p.http_get.as_mut()) {
                http.scheme = Some("HTTPS".to_owned());
            }
        }
    }
    let services: Vec<Service> = load("services.yaml");
    let slices: Vec<EndpointSlice> = load("endpointslices.yaml");
    let snap = build_snapshot(&services, &slices, &pods, None);
    let v = &snap[&ServiceRef::new("shop", "web")];
    assert_eq!(
        v.suggested_http.as_ref().map(|h| h.scheme),
        Some(Scheme::Https)
    );
}

#[test]
fn discovery_reports_whether_backends_have_a_readiness_probe() {
    let snap = snapshot(None);
    assert!(snap[&ServiceRef::new("shop", "web")].has_readiness_probe);
    assert!(!snap[&ServiceRef::new("shop", "external")].has_readiness_probe);

    // 去掉所有 readinessProbe 后应为 false。
    let mut pods: Vec<Pod> = load("pods.yaml");
    for pod in &mut pods {
        for c in pod.spec.iter_mut().flat_map(|s| s.containers.iter_mut()) {
            c.readiness_probe = None;
        }
    }
    let services: Vec<Service> = load("services.yaml");
    let slices: Vec<EndpointSlice> = load("endpointslices.yaml");
    let snap = build_snapshot(&services, &slices, &pods, None);
    assert!(!snap[&ServiceRef::new("shop", "web")].has_readiness_probe);
}

#[test]
fn discovery_prune_keeps_a_marker_for_non_http_readiness_probes() {
    let mut pods: Vec<Pod> = load("pods.yaml");
    let pod = &mut pods[0];
    for c in pod.spec.iter_mut().flat_map(|s| s.containers.iter_mut()) {
        c.readiness_probe = Some(serde_yaml_ng::from_str("tcpSocket: {port: 5432}").unwrap());
    }
    prune_pod(pod);
    let c = &pod.spec.as_ref().unwrap().containers[0];
    let probe = c.readiness_probe.as_ref().expect("tcp 探针也要留下标记");
    assert!(probe.http_get.is_none() && probe.tcp_socket.is_none());
}

#[test]
fn discovery_terminating_pod_is_not_a_ready_backend() {
    let mut pods: Vec<Pod> = load("pods.yaml");
    let services: Vec<Service> = load("services.yaml");
    let slices: Vec<EndpointSlice> = load("endpointslices.yaml");
    let web = ServiceRef::new("shop", "web");
    let before = build_snapshot(&services, &slices, &pods, None);
    let ready_before = before[&web].local_pods.iter().filter(|p| p.ready).count();
    assert!(ready_before >= 1);

    let victim = before[&web]
        .local_pods
        .iter()
        .find(|p| p.ready)
        .unwrap()
        .name
        .clone();
    for pod in &mut pods {
        if pod.metadata.name.as_deref() == Some(victim.as_str()) {
            pod.metadata.deletion_timestamp =
                Some(serde_yaml_ng::from_str("\"2026-12-03T00:00:00Z\"").unwrap());
            prune_pod(pod); // 裁剪后 deletionTimestamp 仍要保留
        }
    }
    let after = build_snapshot(&services, &slices, &pods, None);
    let ready_after = after[&web].local_pods.iter().filter(|p| p.ready).count();
    assert_eq!(ready_after, ready_before - 1);
}

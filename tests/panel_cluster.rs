//! 集群视图的纯函数：数量解析、Pod 状态判定、由 list 结果汇总。

use std::collections::HashMap;

use pawpulse::panel::cluster::{PodState, Raw, bytes, cpu_millis, pod_state, summarize};
use serde_json::{Value, json};

fn obj<T: serde::de::DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).unwrap()
}

/// 一个 Pod。`extra` 合并进 status。
fn pod(namespace: &str, name: &str, node: Option<&str>, phase: &str, status: Value) -> Value {
    let mut full = json!({ "phase": phase });
    full.as_object_mut()
        .unwrap()
        .extend(status.as_object().cloned().unwrap_or_default());
    json!({
        "metadata": { "namespace": namespace, "name": name, "creationTimestamp": "2026-01-01T00:00:00Z" },
        "spec": {
            "nodeName": node,
            "containers": [{ "name": "c", "resources": { "requests": { "cpu": "250m", "memory": "128Mi" } } }],
        },
        "status": full,
    })
}

fn ready() -> Value {
    json!({ "conditions": [{ "type": "Ready", "status": "True" }] })
}

fn waiting(reason: &str) -> Value {
    json!({ "containerStatuses": [{
        "name": "c", "image": "i", "imageID": "", "ready": false, "restartCount": 4,
        "state": { "waiting": { "reason": reason } },
    }] })
}

#[test]
fn quantities_are_parsed_in_every_common_spelling() {
    assert_eq!(cpu_millis("2"), Some(2000));
    assert_eq!(cpu_millis("250m"), Some(250));
    assert_eq!(cpu_millis("0.5"), Some(500));
    assert_eq!(cpu_millis("1500000000n"), Some(1500));
    assert_eq!(cpu_millis("bogus"), None);
    assert_eq!(bytes("128Mi"), Some(128 * 1024 * 1024));
    assert_eq!(bytes("1G"), Some(1_000_000_000));
    assert_eq!(bytes("1024"), Some(1024));
    assert_eq!(bytes("1e3"), Some(1000));
    assert_eq!(bytes("16Gi"), Some(16 * 1024 * 1024 * 1024));
    assert_eq!(bytes("12parsecs"), None);
}

#[test]
fn pod_state_tells_broken_from_merely_starting() {
    let state = |v: Value| pod_state(&obj(v));
    assert_eq!(
        state(pod("a", "p", Some("n1"), "Running", ready())).0,
        PodState::Ok
    );
    assert_eq!(
        state(pod("a", "p", Some("n1"), "Running", json!({}))).0,
        PodState::NotReady
    );
    assert_eq!(
        state(pod(
            "a",
            "p",
            Some("n1"),
            "Running",
            waiting("CrashLoopBackOff")
        )),
        (PodState::Failing, Some("CrashLoopBackOff".into()))
    );
    assert_eq!(
        state(pod(
            "a",
            "p",
            Some("n1"),
            "Pending",
            waiting("ImagePullBackOff")
        ))
        .0,
        PodState::Failing
    );
    // 正常的启动过程不算故障。
    assert_eq!(
        state(pod(
            "a",
            "p",
            Some("n1"),
            "Pending",
            waiting("ContainerCreating")
        ))
        .0,
        PodState::Starting
    );
    assert_eq!(
        state(pod(
            "a",
            "p",
            None,
            "Pending",
            json!({ "conditions": [{ "type": "PodScheduled", "status": "False", "reason": "Unschedulable" }] })
        )),
        (PodState::Failing, Some("Unschedulable".into()))
    );
    assert_eq!(
        state(pod("a", "p", Some("n1"), "Succeeded", json!({}))).0,
        PodState::Completed
    );
    assert_eq!(
        state(pod(
            "a",
            "p",
            Some("n1"),
            "Failed",
            json!({ "reason": "Evicted" })
        )),
        (PodState::Failing, Some("Evicted".into()))
    );
    let mut terminating = pod("a", "p", Some("n1"), "Running", ready());
    terminating["metadata"]["deletionTimestamp"] = json!("2026-01-01T00:00:00Z");
    assert_eq!(state(terminating).0, PodState::Terminating);
}

fn node(name: &str, ready: bool) -> Value {
    json!({
        "metadata": { "name": name, "labels": { "node-role.kubernetes.io/control-plane": "" } },
        "status": {
            "allocatable": { "cpu": "4", "memory": "8Gi", "pods": "110" },
            "conditions": [
                { "type": "Ready", "status": if ready { "True" } else { "False" } },
                { "type": "MemoryPressure", "status": "False" },
            ],
            "nodeInfo": {
                "kubeletVersion": "v1.33.5", "architecture": "", "bootID": "", "containerRuntimeVersion": "",
                "kernelVersion": "", "kubeProxyVersion": "", "machineID": "", "operatingSystem": "",
                "osImage": "", "systemUUID": "",
            },
        },
    })
}

fn deployment(name: &str, desired: i32, available: i32) -> Value {
    json!({
        "metadata": { "namespace": "a", "name": name },
        "spec": { "replicas": desired, "selector": {}, "template": {} },
        "status": { "availableReplicas": available },
    })
}

#[test]
fn summarize_counts_everything_and_ranks_what_is_broken() {
    // 2026-01-01T00:10:00Z：上面的 Pod 都创建于 10 分钟前。
    let now = 1_767_226_200;
    let raw = Raw {
        nodes: Some(vec![obj(node("n1", true)), obj(node("n2", false))]),
        namespaces: Some(vec![obj(json!({ "metadata": { "name": "a" } }))]),
        pods: Some(vec![
            obj(pod("a", "ok-1", Some("n1"), "Running", ready())),
            obj(pod("a", "ok-2", Some("n1"), "Running", ready())),
            obj(pod(
                "a",
                "crash",
                Some("n1"),
                "Running",
                waiting("CrashLoopBackOff"),
            )),
            obj(pod("b", "slow", None, "Pending", json!({}))),
            obj(pod("b", "done", Some("n1"), "Succeeded", json!({}))),
        ]),
        deployments: Some(vec![
            obj(deployment("web", 2, 2)),
            obj(deployment("api", 2, 0)),
        ]),
        services: Some(3),
        node_usage: Some(HashMap::from([(
            "n1".to_owned(),
            (1000, 2 * 1024 * 1024 * 1024),
        )])),
        ..Raw::default()
    };
    let out = summarize(&raw, now);

    let pods = out.pods.as_ref().unwrap();
    assert_eq!(
        (
            pods.total,
            pods.ok,
            pods.failing,
            pods.starting,
            pods.completed
        ),
        (5, 2, 1, 1, 1)
    );
    assert_eq!(pods.restarts, 4);
    assert_eq!(out.nodes.as_ref().map(|n| (n.total, n.ready)), Some((2, 1)));
    assert_eq!(
        out.deployments.as_ref().map(|d| (d.total, d.healthy)),
        Some((2, 1))
    );
    assert_eq!(
        (out.namespaces, out.services, out.ingresses),
        (Some(1), Some(3), None)
    );

    // n1 上有 3 个没结束的 Pod，各申请 250m / 128Mi；结束的那个不占资源。
    let n1 = &out.node_items[0];
    assert_eq!(n1.roles, ["control-plane"]);
    assert_eq!(
        (n1.pods, n1.cpu_requested_m, n1.cpu_used_m),
        (Some(3), Some(750), Some(1000))
    );
    let capacity = out.capacity.as_ref().unwrap();
    assert_eq!(
        (capacity.cpu_allocatable_m, capacity.cpu_requested_m),
        (8000, Some(750))
    );
    assert_eq!(capacity.cpu_used_m, Some(1000), "只有 n1 报了用量");

    // 分布图：按节点分组，有问题的排前面；没调度上的一组在最后；已结束的不画。
    let grid: Vec<_> = out
        .pod_grid
        .iter()
        .map(|g| {
            (
                g.node.as_deref(),
                g.pods.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            )
        })
        .collect();
    assert_eq!(
        grid,
        [
            (Some("n1"), vec!["crash", "ok-1", "ok-2"]),
            (None, vec!["slow"])
        ]
    );
    assert_eq!(
        out.by_namespace
            .iter()
            .map(|l| (l.namespace.as_str(), l.pods, l.troubled))
            .collect::<Vec<_>>(),
        [("a", 3, 1), ("b", 2, 1)]
    );

    // 严重的在前，同级里节点和工作负载排在 Pod 前面；Pending 超过宽限时间的算警告。
    let listed: Vec<_> = out
        .unhealthy
        .iter()
        .map(|u| (u.kind, u.name.as_str(), u.severity))
        .collect();
    assert_eq!(
        listed,
        [
            ("Node", "n2", "bad"),
            ("Deployment", "api", "bad"),
            ("Pod", "crash", "bad"),
            ("Pod", "slow", "warn"),
        ]
    );
    assert_eq!(out.unhealthy[1].reason, "0/2 available");
    assert_eq!(out.unhealthy[2].age_secs, Some(600));
}

#[test]
fn summarize_leaves_unlisted_kinds_empty_instead_of_zero() {
    // 只有默认权限（Service 和 Pod）：别的都是"不知道"，不是 0。
    let raw = Raw {
        pods: Some(vec![obj(pod("a", "ok", Some("n1"), "Running", ready()))]),
        services: Some(1),
        ..Raw::default()
    };
    let out = summarize(&raw, 1_767_226_200);
    assert!(out.nodes.is_none() && out.capacity.is_none() && out.deployments.is_none());
    assert!(out.events.is_none() && out.namespaces.is_none());
    assert_eq!(out.pods.as_ref().map(|p| p.ok), Some(1));
    assert_eq!(
        out.pod_grid.len(),
        1,
        "没有节点列表也能按 Pod 的 nodeName 分组"
    );
}

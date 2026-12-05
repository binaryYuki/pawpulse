//! KEDA 关联与判定的纯函数测试。对象结构取自真实集群（KEDA + HTTP Add-on 0.16，InterceptorRoute v1beta1）。

use std::collections::HashMap;

use k8s_openapi::api::core::v1::Pod;
use pawpulse::discovery::keda::{
    InterceptorRoute, ScaledObject, annotate, interceptor_fault, zero_fault,
};
use pawpulse::model::{KedaScale, NoPods, ServiceRef, ServiceView};

/// 应用的 ScaledObject：external-push trigger 用 `interceptorRoute` 指向路由；另有一个 cpu trigger。
const SCALED_OBJECT: &str = r#"
apiVersion: keda.sh/v1alpha1
kind: ScaledObject
metadata:
  name: api-scaler
  namespace: shop
spec:
  cooldownPeriod: 3600
  maxReplicaCount: 2
  minReplicaCount: 0
  scaleTargetRef:
    apiVersion: apps/v1
    kind: StatefulSet
    name: api
  triggers:
  - metadata:
      interceptorRoute: api-route
      scalerAddress: keda-add-ons-http-external-scaler.keda:9090
    type: external-push
  - metadata:
      value: "80"
    metricType: Utilization
    type: cpu
status:
  conditions:
  - message: ScaledObject is defined correctly and is ready for scaling
    reason: ScaledObjectReady
    status: "True"
    type: Ready
  - message: Scaler cooling down because triggers are not active
    reason: ScalerCooldown
    status: "False"
    type: Active
  - message: No fallbacks are active on this scaled object
    reason: NoFallbackFound
    status: "False"
    type: Fallback
  - status: "False"
    type: Paused
  hpaName: api
"#;

/// HTTP Add-on 自己的 interceptor 的 ScaledObject：没有 `interceptorRoute`，不对应任何业务 Service。
const INTERCEPTOR_SCALED_OBJECT: &str = r#"
apiVersion: keda.sh/v1alpha1
kind: ScaledObject
metadata:
  name: keda-add-ons-http-interceptor
  namespace: keda
  labels:
    app.kubernetes.io/component: interceptor
    app.kubernetes.io/name: http-add-on
spec:
  minReplicaCount: 2
  scaleTargetRef:
    kind: Deployment
    name: keda-add-ons-http-interceptor
  triggers:
  - metadata:
      interceptorTargetPendingRequests: "200"
      scalerAddress: keda-add-ons-http-external-scaler.keda:9090
    type: external
"#;

const ROUTE: &str = r#"
apiVersion: http.keda.sh/v1beta1
kind: InterceptorRoute
metadata:
  name: api-route
  namespace: shop
spec:
  rules:
  - hosts:
    - api.example.com
  scalingMetric:
    concurrency:
      targetValue: 50
  target:
    port: 3000
    service: api
status:
  conditions:
  - message: InterceptorRoute reconciled
    reason: Reconciled
    status: "True"
    type: Ready
"#;

const NO_PODS: &[Pod] = &[];

/// interceptor 的一个 Pod（由 Deployment 的 ReplicaSet 拥有）。
fn interceptor_pod(namespace: &str, ready: bool) -> Pod {
    serde_yaml_ng::from_str(&format!(
        r#"
metadata:
  name: keda-add-ons-http-interceptor-7c9d8f6b5-abcde
  namespace: {namespace}
  ownerReferences:
  - apiVersion: apps/v1
    kind: ReplicaSet
    name: keda-add-ons-http-interceptor-7c9d8f6b5
    uid: x
status:
  conditions:
  - type: Ready
    status: "{}"
"#,
        if ready { "True" } else { "False" }
    ))
    .unwrap()
}

fn so(yaml: &str) -> ScaledObject {
    serde_yaml_ng::from_str(yaml).unwrap()
}

fn route(yaml: &str) -> InterceptorRoute {
    serde_yaml_ng::from_str(yaml).unwrap()
}

fn set(obj: &mut ScaledObject, type_: &str, status: &str) {
    let c = obj
        .status
        .conditions
        .iter_mut()
        .find(|c| c.type_ == type_)
        .unwrap();
    c.status = status.to_owned();
}

fn empty_view(ns: &str, name: &str) -> (ServiceRef, ServiceView) {
    let service = ServiceRef::new(ns, name);
    (
        service.clone(),
        ServiceView {
            service,
            cluster_ip: None,
            ports: vec![],
            local_pods: vec![],
            total_pods: 0,
            workload: None,
            suggested_http: None,
            has_readiness_probe: false,
            keda: None,
        },
    )
}

fn snapshot() -> HashMap<ServiceRef, ServiceView> {
    HashMap::from([
        empty_view("shop", "api"),
        empty_view("shop", "plain"),
        empty_view("other", "api"),
    ])
}

#[test]
fn links_service_to_scaled_object_through_the_route() {
    let mut snap = snapshot();
    // 这里故意不带 interceptor 的 ScaledObject：没有它就不判断 interceptor。
    annotate(&mut snap, &[so(SCALED_OBJECT)], &[route(ROUTE)], NO_PODS);

    let api = &snap[&ServiceRef::new("shop", "api")];
    assert_eq!(
        api.keda,
        Some(KedaScale {
            scaled_object: "api-scaler".into(),
            zero_fault: None
        })
    );
    assert_eq!(api.no_pods(), Some(NoPods::Idle));

    // 没有路由指向的 Service、别的 namespace 里的同名 Service：都不归 KEDA 管。
    for other in [
        ServiceRef::new("shop", "plain"),
        ServiceRef::new("other", "api"),
    ] {
        assert_eq!(snap[&other].keda, None);
        assert_eq!(snap[&other].no_pods(), Some(NoPods::Unmanaged));
    }
}

#[test]
fn route_without_scaled_object_is_not_managed() {
    let mut snap = snapshot();
    annotate(
        &mut snap,
        &[so(SCALED_OBJECT)],
        &[route(
            "metadata: {name: other, namespace: shop}\nspec: {target: {service: api}}",
        )],
        NO_PODS,
    );
    assert_eq!(snap[&ServiceRef::new("shop", "api")].keda, None);

    // 反过来，只有 ScaledObject 没有路由也一样。
    let mut snap = snapshot();
    annotate::<_, InterceptorRoute, Pod>(&mut snap, &[so(SCALED_OBJECT)], &[], NO_PODS);
    assert_eq!(snap[&ServiceRef::new("shop", "api")].keda, None);
}

#[test]
fn has_pods_means_no_pods_is_none_even_with_a_fault() {
    let mut snap = snapshot();
    let api = ServiceRef::new("shop", "api");
    snap.get_mut(&api).unwrap().total_pods = 1;
    let mut active = so(SCALED_OBJECT);
    set(&mut active, "Active", "True");
    annotate(&mut snap, &[active], &[route(ROUTE)], NO_PODS);
    assert!(snap[&api].keda.as_ref().unwrap().zero_fault.is_some());
    assert_eq!(snap[&api].no_pods(), None);
}

#[test]
fn zero_fault_rules() {
    let r = route(ROUTE);
    let idle = so(SCALED_OBJECT);
    assert_eq!(zero_fault(&r, &idle), None, "空闲 / 冷却中：缩到 0 说得通");

    // 刚创建、还没有 status：不算故障。
    let mut fresh = idle.clone();
    fresh.status.conditions.clear();
    assert_eq!(zero_fault(&r, &fresh), None);

    // KEDA 认为有流量却没有 Pod（Pod 建不出来、唤醒失败）。
    let mut active = idle.clone();
    set(&mut active, "Active", "True");
    assert_eq!(
        zero_fault(&r, &active).as_deref(),
        Some("ScaledObject api-scaler is active but no pods exist")
    );

    // 目标工作负载被删等：ScaledObject 自身不正常，优先于 Active。
    let mut broken = active.clone();
    set(&mut broken, "Ready", "False");
    assert_eq!(
        zero_fault(&r, &broken).as_deref(),
        Some(
            "ScaledObject api-scaler is not ready (ScaledObjectReady: ScaledObject is defined correctly and is ready for scaling)"
        )
    );

    // 人为暂停：即使 Active 也算说得通。
    let mut paused = active.clone();
    set(&mut paused, "Paused", "True");
    assert_eq!(zero_fault(&r, &paused), None);

    // 不允许缩到 0 的配置下没有 Pod。
    let mut min_one = idle.clone();
    min_one.spec.min_replica_count = Some(1);
    assert_eq!(
        zero_fault(&r, &min_one).as_deref(),
        Some("ScaledObject api-scaler requires at least 1 replica(s)")
    );
    min_one.spec.idle_replica_count = Some(0);
    assert_eq!(
        zero_fault(&r, &min_one),
        None,
        "idleReplicaCount: 0 允许空闲时为零"
    );

    // 路由没被 interceptor 接受：请求进不来。
    let mut bad_route = r.clone();
    bad_route.status.conditions[0].status = "False".into();
    bad_route.status.conditions[0].reason = Some("InvalidTarget".into());
    bad_route.status.conditions[0].message = None;
    assert_eq!(
        zero_fault(&bad_route, &idle).as_deref(),
        Some("InterceptorRoute api-route is not ready (InvalidTarget)")
    );
}

#[test]
fn trigger_metadata_keeps_only_the_route_key() {
    // 其它 trigger 的 metadata（可能含连接信息）不进内存。
    let obj = so(SCALED_OBJECT);
    let dump = format!("{obj:?}");
    assert!(dump.contains("api-route"));
    assert!(!dump.contains("scalerAddress") && !dump.contains("9090"));
}

/// interceptor 没有就绪的 Pod：请求进不来，所有由它转发的服务缩到 0 时都算异常，哪怕 KEDA 显示空闲。
#[test]
fn interceptor_without_ready_pods_is_a_fault_for_every_scaled_service() {
    let objects = [so(SCALED_OBJECT), so(INTERCEPTOR_SCALED_OBJECT)];
    let why = "KEDA HTTP interceptor keda/keda-add-ons-http-interceptor has no ready pods";
    let api = ServiceRef::new("shop", "api");

    for (pods, expected) in [
        (vec![], Some(why)),
        (vec![interceptor_pod("keda", false)], Some(why)),
        // 别的 namespace 里同名的 Pod 不算
        (vec![interceptor_pod("other", true)], Some(why)),
        (vec![interceptor_pod("keda", true)], None),
        (
            vec![
                interceptor_pod("keda", false),
                interceptor_pod("keda", true),
            ],
            None,
        ),
    ] {
        assert_eq!(interceptor_fault(&objects, &pods).as_deref(), expected);
        let mut snap = snapshot();
        annotate(&mut snap, &objects, &[route(ROUTE)], &pods);
        assert_eq!(
            snap[&api].keda.as_ref().unwrap().zero_fault.as_deref(),
            expected
        );
        // 不由 KEDA 伸缩的服务不受影响
        assert_eq!(snap[&ServiceRef::new("shop", "plain")].keda, None);
    }

    // 集群里没有 interceptor 的 ScaledObject：无从判断，不报。
    assert_eq!(interceptor_fault(&[so(SCALED_OBJECT)], NO_PODS), None);
}

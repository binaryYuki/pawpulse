//! 调度器端到端测试：假探测函数 + 记录型 sink，暂停时钟，不访问网络和集群。
//!
//! 默认评估周期 15s（`EVAL_INTERVAL`），`mode: always` 的 target 跟随探测周期 30s。

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use pawpulse::model::{
    EndpointKind, Health, KedaScale, PodView, ProbeKind, ProbeMode, ProbeResult, ProbeSpec,
    ProbeTimings, Sample, ScaledToZero, ServicePort, ServiceRef, ServiceView, Sink, SinkError,
    SinkKind, Snapshot, Tags, Target, TargetState,
};
use pawpulse::runtime::{Deps, ProbeFn, run_with};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::sleep;

#[derive(Default)]
struct RecordingSink {
    reports: Mutex<Vec<(String, Health, Option<String>)>>,
    fail: bool,
}

impl RecordingSink {
    fn for_service(&self, name: &str) -> Vec<Health> {
        self.reports
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.0 == name)
            .map(|r| r.1)
            .collect()
    }

    fn last_reason(&self, name: &str) -> Option<String> {
        self.reports
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|r| r.0 == name)
            .and_then(|r| r.2.clone())
    }
}

#[async_trait]
impl Sink for RecordingSink {
    fn name(&self) -> &'static str {
        "recording"
    }

    async fn report_state(&self, target: &Target, state: &TargetState) -> Result<(), SinkError> {
        self.reports.lock().unwrap().push((
            target.service.to_string(),
            state.health,
            state.reason.clone(),
        ));
        if self.fail {
            return Err(SinkError {
                sink: "recording",
                service: target.service.to_string(),
                status: Some(503),
                message: "总是失败".into(),
            });
        }
        Ok(())
    }
}

/// 只看就绪后端的 target。
fn target(name: &str, down_after: u64) -> Target {
    Target {
        service: ServiceRef::new("ns", name),
        probe: None,
        down_after: Duration::from_secs(down_after),
        scaled_to_zero: Default::default(),
        sinks: vec![SinkKind::Betterstack],
    }
}

fn with_probe(name: &str, down_after: u64, mode: ProbeMode) -> Target {
    Target {
        probe: Some(ProbeSpec {
            mode,
            ..ProbeSpec::new(ProbeKind::Tcp { port: 80 })
        }),
        ..target(name, down_after)
    }
}

fn view(name: &str, pod_ips: &[&str]) -> (ServiceRef, ServiceView) {
    let service = ServiceRef::new("ns", name);
    let local_pods = pod_ips
        .iter()
        .enumerate()
        .map(|(i, ip)| PodView {
            name: format!("{name}-{i}"),
            ip: Some(ip.parse().unwrap()),
            ready: true,
            restarts: 0,
            oom_killed: false,
        })
        .collect();
    let v = ServiceView {
        total_pods: pod_ips.len(),
        service: service.clone(),
        cluster_ip: None,
        ports: vec![ServicePort {
            port: 80,
            target_port: 80,
        }],
        local_pods,
        workload: None,
        suggested_http: None,
        has_readiness_probe: true,
        keda: None,
    };
    (service, v)
}

/// 同 `view`，但所有 Pod 都未就绪。
fn view_not_ready(name: &str, pod_ips: &[&str]) -> (ServiceRef, ServiceView) {
    let (s, mut v) = view(name, pod_ips);
    v.local_pods.iter_mut().for_each(|p| p.ready = false);
    (s, v)
}

/// 本节点没有 Pod，但别的节点上有 `total` 个。
fn view_elsewhere(name: &str, total: usize) -> (ServiceRef, ServiceView) {
    let (s, mut v) = view(name, &[]);
    v.total_pods = total;
    (s, v)
}

/// 全集群没有 Pod，由 KEDA 伸缩；`fault` 为 `None` 表示空闲缩容。
fn view_keda_zero(name: &str, fault: Option<&str>) -> (ServiceRef, ServiceView) {
    let (s, mut v) = view(name, &[]);
    v.keda = Some(KedaScale {
        scaled_object: name.to_owned(),
        zero_fault: fault.map(str::to_owned),
    });
    (s, v)
}

fn scaled_to_zero_target(name: &str, down_after: u64, policy: ScaledToZero) -> Target {
    Target {
        scaled_to_zero: policy,
        ..with_probe(name, down_after, ProbeMode::OnFailure)
    }
}

fn snapshot(views: Vec<(ServiceRef, ServiceView)>) -> Option<Snapshot> {
    Some(Arc::new(views.into_iter().collect::<HashMap<_, _>>()))
}

struct Harness {
    targets: watch::Sender<Arc<Vec<Target>>>,
    snapshot: watch::Sender<Option<Snapshot>>,
    shutdown: watch::Sender<bool>,
    /// 探测会失败的 IP。
    bad: Arc<Mutex<HashSet<IpAddr>>>,
    /// 实际发生过的探测。
    probes: Arc<Mutex<Vec<(EndpointKind, SocketAddr)>>>,
    samples: mpsc::Receiver<Vec<Sample>>,
    task: JoinHandle<()>,
}

impl Harness {
    fn probe_count(&self) -> usize {
        self.probes.lock().unwrap().len()
    }
}

fn start(targets: Vec<Target>, snap: Option<Snapshot>, sinks: Vec<Arc<dyn Sink>>) -> Harness {
    let (targets_tx, targets_rx) = watch::channel(Arc::new(targets));
    let (snapshot_tx, snapshot_rx) = watch::channel(snap);
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let (sample_tx, sample_rx) = mpsc::channel(1024);
    let bad: Arc<Mutex<HashSet<IpAddr>>> = Arc::default();
    let probes: Arc<Mutex<Vec<(EndpointKind, SocketAddr)>>> = Arc::default();
    let (bad2, probes2) = (bad.clone(), probes.clone());
    let probe: ProbeFn = Arc::new(move |t: Target, endpoint: EndpointKind, addr: SocketAddr| {
        probes2.lock().unwrap().push((endpoint, addr));
        let ok = !bad2.lock().unwrap().contains(&addr.ip());
        Box::pin(async move {
            ProbeResult {
                service: t.service.clone(),
                endpoint,
                addr,
                at: SystemTime::now(),
                ok,
                http_status: None,
                timings: ProbeTimings {
                    total: Duration::from_millis(10),
                    ..Default::default()
                },
                error: (!ok).then(|| "connection refused".to_string()),
            }
        })
    });
    let mut base_tags = Tags::new();
    base_tags.insert("cluster", "c1".to_owned());
    base_tags.insert("node", "n1".to_owned());
    let task = tokio::spawn(run_with(Deps {
        targets: targets_rx,
        snapshot: snapshot_rx,
        probe,
        sinks,
        samples: Some(sample_tx),
        base_tags,
        jitter: false,
        shutdown: shutdown_rx,
    }));
    Harness {
        targets: targets_tx,
        snapshot: snapshot_tx,
        shutdown: shutdown_tx,
        bad,
        probes,
        samples: sample_rx,
        task,
    }
}

const POD_A: &str = "10.0.0.1";
const POD_A2: &str = "10.0.0.2";
const POD_B: &str = "10.0.1.1";

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

#[tokio::test(start_paused = true)]
async fn ready_backend_means_up_without_any_probe() {
    let sink = Arc::new(RecordingSink::default());
    let h = start(
        vec![target("a", 90)],
        snapshot(vec![view("a", &[POD_A])]),
        vec![sink.clone()],
    );

    sleep(secs(1)).await;
    assert_eq!(sink.for_service("ns/a"), vec![Health::Up]);
    sleep(secs(60)).await;
    assert_eq!(sink.for_service("ns/a").len(), 2);
    sleep(secs(60)).await;
    assert_eq!(sink.for_service("ns/a"), vec![Health::Up; 3]);
    assert_eq!(h.probe_count(), 0, "没配 probe 的 target 不应发出任何探测");
}

#[tokio::test(start_paused = true)]
async fn zero_ready_goes_down_only_after_down_after_and_recovers_immediately() {
    let sink = Arc::new(RecordingSink::default());
    let h = start(
        vec![target("a", 90)],
        snapshot(vec![view("a", &[POD_A])]),
        vec![sink.clone()],
    );
    sleep(secs(1)).await; // t=1：Up

    h.snapshot
        .send(snapshot(vec![view_not_ready("a", &[POD_A])]))
        .unwrap();
    // 评估在 15、30、…：15s 首次看到零就绪，105s 时持续满 90s。
    sleep(secs(99)).await; // t=100
    assert!(
        !sink.for_service("ns/a").contains(&Health::Down),
        "容忍期内不应 Down"
    );
    sleep(secs(6)).await; // t=106
    assert_eq!(sink.for_service("ns/a").last(), Some(&Health::Down));
    assert_eq!(
        sink.last_reason("ns/a").as_deref(),
        Some("ready 0/1; restarts 0")
    );
    let before = sink.for_service("ns/a").len();

    h.snapshot
        .send(snapshot(vec![view("a", &[POD_A])]))
        .unwrap();
    sleep(secs(15)).await; // 下一次评估（t=120）立即 Up
    let after = sink.for_service("ns/a");
    assert_eq!(after.len(), before + 1);
    assert_eq!(after.last(), Some(&Health::Up));
    assert_eq!(h.probe_count(), 0);
}

#[tokio::test(start_paused = true)]
async fn short_blip_does_not_go_down() {
    let sink = Arc::new(RecordingSink::default());
    let h = start(
        vec![target("a", 90)],
        snapshot(vec![view("a", &[POD_A])]),
        vec![sink.clone()],
    );
    sleep(secs(1)).await;
    h.snapshot
        .send(snapshot(vec![view_not_ready("a", &[POD_A])]))
        .unwrap();
    sleep(secs(60)).await; // 零就绪约 45s
    h.snapshot
        .send(snapshot(vec![view("a", &[POD_A])]))
        .unwrap();
    sleep(secs(120)).await;
    let reports = sink.for_service("ns/a");
    assert!(reports.iter().all(|h| *h == Health::Up), "{reports:?}");
}

#[tokio::test(start_paused = true)]
async fn on_failure_probe_runs_only_when_no_backend_is_ready_and_explains_the_failure() {
    let sink = Arc::new(RecordingSink::default());
    let h = start(
        vec![with_probe("a", 30, ProbeMode::OnFailure)],
        snapshot(vec![view("a", &[POD_A])]),
        vec![sink.clone()],
    );
    h.bad.lock().unwrap().insert(POD_A.parse().unwrap());

    sleep(secs(100)).await;
    assert_eq!(h.probe_count(), 0, "有就绪后端时不探测");
    assert!(
        sink.for_service("ns/a").iter().all(|h| *h == Health::Up),
        "探测不参与判定"
    );

    h.snapshot
        .send(snapshot(vec![view_not_ready("a", &[POD_A])]))
        .unwrap();
    sleep(secs(50)).await; // 105 首次零就绪，135 满 30s
    assert!(h.probe_count() >= 1, "零就绪时才探测");
    assert!(
        h.probes
            .lock()
            .unwrap()
            .iter()
            .all(|(e, _)| *e == EndpointKind::Pod),
        "on_failure 不探测 ClusterIP"
    );
    assert_eq!(sink.for_service("ns/a").last(), Some(&Health::Down));
    assert_eq!(
        sink.last_reason("ns/a").as_deref(),
        Some("connection refused in 0.01s; ready 0/1; restarts 0")
    );
}

#[tokio::test(start_paused = true)]
async fn always_probe_decides_even_when_pods_are_ready() {
    let sink = Arc::new(RecordingSink::default());
    let h = start(
        vec![with_probe("a", 60, ProbeMode::Always)],
        snapshot(vec![view("a", &[POD_A])]),
        vec![sink.clone()],
    );
    sleep(secs(1)).await;
    assert_eq!(sink.for_service("ns/a"), vec![Health::Up]);

    h.bad.lock().unwrap().insert(POD_A.parse().unwrap());
    sleep(secs(60)).await; // t=61：30、60 两次失败，持续 30s
    assert!(!sink.for_service("ns/a").contains(&Health::Down));
    sleep(secs(30)).await; // t=91：90 时持续 60s
    assert_eq!(sink.for_service("ns/a").last(), Some(&Health::Down));

    h.bad.lock().unwrap().clear();
    sleep(secs(30)).await;
    assert_eq!(sink.for_service("ns/a").last(), Some(&Health::Up));
}

#[tokio::test(start_paused = true)]
async fn always_probe_ignores_not_ready_pods_during_rollout() {
    let sink = Arc::new(RecordingSink::default());
    let (service, mut v) = view("a", &[POD_A, POD_A2]);
    v.local_pods[1].ready = false; // 滚动更新中的新 Pod：未 Ready 且探测失败
    let h = start(Vec::new(), snapshot(vec![(service, v)]), vec![sink.clone()]);
    h.bad.lock().unwrap().insert(POD_A2.parse().unwrap());
    h.targets
        .send(Arc::new(vec![with_probe("a", 0, ProbeMode::Always)]))
        .unwrap();
    sleep(secs(95)).await;

    let reports = sink.for_service("ns/a");
    assert!(!reports.is_empty());
    assert!(reports.iter().all(|h| *h == Health::Up), "{reports:?}");
    let bad_ip: IpAddr = POD_A2.parse().unwrap();
    assert!(
        h.probes
            .lock()
            .unwrap()
            .iter()
            .all(|(_, a)| a.ip() != bad_ip)
    );
}

#[tokio::test(start_paused = true)]
async fn always_probe_worst_ready_pod_decides() {
    let sink = Arc::new(RecordingSink::default());
    let h = start(
        Vec::new(),
        snapshot(vec![view("a", &[POD_A, POD_A2])]),
        vec![sink.clone()],
    );
    h.bad.lock().unwrap().insert(POD_A2.parse().unwrap());
    h.targets
        .send(Arc::new(vec![with_probe("a", 0, ProbeMode::Always)]))
        .unwrap();
    sleep(secs(1)).await;
    assert_eq!(sink.for_service("ns/a"), vec![Health::Down]);
}

#[tokio::test(start_paused = true)]
async fn always_probe_hits_cluster_ip_on_service_port_and_emits_samples() {
    let sink = Arc::new(RecordingSink::default());
    let (service, mut v) = view("a", &[POD_A]);
    v.cluster_ip = Some("10.43.0.9".parse().unwrap());
    v.ports = vec![ServicePort {
        port: 443,
        target_port: 8443,
    }];
    let mut t = with_probe("a", 90, ProbeMode::Always);
    t.probe = Some(ProbeSpec {
        mode: ProbeMode::Always,
        ..ProbeSpec::new(ProbeKind::Tcp { port: 8443 })
    });
    let mut h = start(vec![t], snapshot(vec![(service, v)]), vec![sink.clone()]);
    sleep(secs(1)).await;

    let seen = h.probes.lock().unwrap().clone();
    assert!(seen.contains(&(EndpointKind::Pod, "10.0.0.1:8443".parse().unwrap())));
    assert!(
        seen.contains(&(EndpointKind::ClusterIp, "10.43.0.9:443".parse().unwrap())),
        "ClusterIP 必须用 Service 端口 443: {seen:?}"
    );

    let samples = h.samples.try_recv().expect("应有一批样本");
    let endpoints: HashSet<&str> = samples
        .iter()
        .filter(|s| s.name == "pawpulse_probe_up")
        .filter_map(|s| s.tags.get("endpoint").map(String::as_str))
        .collect();
    assert_eq!(endpoints, HashSet::from(["pod", "clusterip"]));
    assert!(samples.iter().any(|s| s.name == "pawpulse_target_health"));
}

#[tokio::test(start_paused = true)]
async fn readiness_only_target_emits_availability_samples_with_fresh_timestamps() {
    let sink = Arc::new(RecordingSink::default());
    let mut h = start(
        vec![target("a", 90)],
        snapshot(vec![view("a", &[POD_A, POD_A2])]),
        vec![sink],
    );
    sleep(secs(1)).await;
    let first = h.samples.try_recv().expect("首次评估应有样本");
    sleep(secs(600)).await;
    let mut last = None;
    while let Ok(batch) = h.samples.try_recv() {
        last = Some(batch);
    }
    let last = last.expect("之后每 15s 一批");

    let names: HashSet<&str> = last.iter().map(|s| s.name).collect();
    assert_eq!(
        names,
        HashSet::from([
            "pawpulse_target_health",
            "pawpulse_target_ready_pods",
            "pawpulse_target_desired_pods",
            "pawpulse_target_restarts_total",
            "pawpulse_target_readiness_probe",
        ]),
        "没有探测就没有 probe 指标"
    );
    let ready = last
        .iter()
        .find(|s| s.name == "pawpulse_target_ready_pods")
        .unwrap();
    assert_eq!(ready.value, 2.0);
    // 样本时间随评估推进：指标 sink 会丢弃 5 分钟前的样本，时间戳停在启动时刻就全丢了。
    let advanced = ready.at.duration_since(first[0].at).unwrap();
    assert!(advanced >= secs(590), "样本时间只前进了 {advanced:?}");
    for s in &last {
        assert_eq!(s.tags.get("cluster").map(String::as_str), Some("c1"));
        assert_eq!(s.tags.get("namespace").map(String::as_str), Some("ns"));
        assert_eq!(s.tags.get("service").map(String::as_str), Some("a"));
        assert!(!s.tags.contains_key("pod") && !s.tags.contains_key("ip"));
    }
}

#[tokio::test(start_paused = true)]
async fn removing_a_target_stops_only_that_target() {
    let sink = Arc::new(RecordingSink::default());
    let h = start(
        vec![target("a", 90), target("b", 90)],
        snapshot(vec![view("a", &[POD_A]), view("b", &[POD_B])]),
        vec![sink.clone()],
    );
    sleep(secs(1)).await;
    assert_eq!(sink.for_service("ns/a").len(), 1);
    assert_eq!(sink.for_service("ns/b").len(), 1);

    h.targets.send(Arc::new(vec![target("b", 90)])).unwrap();
    sleep(secs(130)).await;
    assert_eq!(sink.for_service("ns/a").len(), 1, "a 被移除后不应再上报");
    assert_eq!(sink.for_service("ns/b").len(), 3, "b 不应被打断");
}

#[tokio::test(start_paused = true)]
async fn target_without_local_pods_stops_reporting_and_is_not_down() {
    let sink = Arc::new(RecordingSink::default());
    let h = start(
        vec![target("a", 0), target("b", 0)],
        snapshot(vec![view("a", &[POD_A]), view("b", &[POD_B])]),
        vec![sink.clone()],
    );
    sleep(secs(1)).await;

    h.snapshot
        .send(snapshot(vec![view_elsewhere("a", 2), view("b", &[POD_B])]))
        .unwrap();
    sleep(secs(130)).await;
    assert_eq!(
        sink.for_service("ns/a"),
        vec![Health::Up],
        "Pod 都在别的节点上：不上报，也不判 Down"
    );
    assert_eq!(sink.for_service("ns/b").len(), 3);
}

/// KEDA 空闲缩到 0，默认策略：照常上报 Up，不探测，也不因为"没配 readinessProbe"报 Down。
#[tokio::test(start_paused = true)]
async fn scaled_to_zero_reports_up_by_default() {
    let sink = Arc::new(RecordingSink::default());
    let mut h = start(
        vec![scaled_to_zero_target("a", 0, ScaledToZero::Up)],
        snapshot(vec![view_keda_zero("a", None)]),
        vec![sink.clone()],
    );

    sleep(secs(1)).await;
    assert_eq!(sink.for_service("ns/a"), vec![Health::Up], "启动时已缩到 0");
    sleep(secs(120)).await;
    assert_eq!(sink.for_service("ns/a"), vec![Health::Up; 3], "心跳照常");
    assert_eq!(h.probe_count(), 0, "没有 Pod 可探测");
    let batch = h.samples.try_recv().unwrap();
    assert!(
        batch
            .iter()
            .all(|s| s.name != "pawpulse_target_readiness_probe"),
        "没有 Pod 时不上报 readinessProbe 合规指标"
    );
}

/// 运行中被缩到 0 再被唤醒：全程 Up；唤醒后新 Pod 还没就绪的那段时间由 down_after 容忍。
#[tokio::test(start_paused = true)]
async fn scale_to_zero_and_back_stays_up_within_tolerance() {
    let sink = Arc::new(RecordingSink::default());
    let h = start(
        vec![scaled_to_zero_target("a", 90, ScaledToZero::Up)],
        snapshot(vec![view("a", &[POD_A])]),
        vec![sink.clone()],
    );
    sleep(secs(1)).await;

    h.snapshot
        .send(snapshot(vec![view_keda_zero("a", None)]))
        .unwrap();
    sleep(secs(200)).await;
    h.snapshot
        .send(snapshot(vec![view_not_ready("a", &[POD_A])]))
        .unwrap();
    sleep(secs(40)).await; // 冷启动 40s，小于 down_after
    h.snapshot
        .send(snapshot(vec![view("a", &[POD_A])]))
        .unwrap();
    sleep(secs(60)).await;

    let seen = sink.for_service("ns/a");
    assert!(seen.len() >= 4, "缩到 0 期间心跳不能断：{seen:?}");
    assert!(seen.iter().all(|h| *h == Health::Up), "{seen:?}");
}

/// 策略为 down：缩到 0 持续 down_after 后报 Down 并说明原因；有 Pod 就绪后恢复。
#[tokio::test(start_paused = true)]
async fn scaled_to_zero_reports_down_when_configured() {
    let sink = Arc::new(RecordingSink::default());
    let h = start(
        vec![scaled_to_zero_target("a", 30, ScaledToZero::Down)],
        snapshot(vec![view("a", &[POD_A])]),
        vec![sink.clone()],
    );
    sleep(secs(1)).await;

    h.snapshot
        .send(snapshot(vec![view_keda_zero("a", None)]))
        .unwrap();
    sleep(secs(20)).await; // t=21：15s 首次看到，容忍期内
    assert_eq!(sink.for_service("ns/a"), vec![Health::Up]);
    sleep(secs(30)).await; // t=51：45s 时满 30s
    assert_eq!(sink.for_service("ns/a").last(), Some(&Health::Down));
    assert_eq!(
        sink.last_reason("ns/a").as_deref(),
        Some("scaled to zero: service has no backend pods")
    );
    assert_eq!(h.probe_count(), 0);

    h.snapshot
        .send(snapshot(vec![view("a", &[POD_A])]))
        .unwrap();
    sleep(secs(15)).await;
    assert_eq!(sink.for_service("ns/a").last(), Some(&Health::Up));
}

/// 没有后端 Pod、又不由 KEDA 伸缩（或没检测到 KEDA）：策略是 up 也按异常，持续 down_after 后报 Down。
#[tokio::test(start_paused = true)]
async fn no_pods_without_keda_reports_down() {
    let sink = Arc::new(RecordingSink::default());
    let h = start(
        vec![scaled_to_zero_target("a", 30, ScaledToZero::Up)],
        snapshot(vec![view("a", &[POD_A])]),
        vec![sink.clone()],
    );
    sleep(secs(1)).await;

    h.snapshot.send(snapshot(vec![view("a", &[])])).unwrap();
    sleep(secs(50)).await;
    assert_eq!(sink.for_service("ns/a").last(), Some(&Health::Down));
    assert_eq!(
        sink.last_reason("ns/a").as_deref(),
        Some("no backend pods: service is not scaled to zero by KEDA")
    );
    assert_eq!(h.probe_count(), 0);
}

/// KEDA 空闲缩到 0 时正常；之后 KEDA 认为该有 Pod 却一直没有：报 Down 并带上 KEDA 一侧的原因。
#[tokio::test(start_paused = true)]
async fn keda_fault_while_at_zero_reports_down() {
    let sink = Arc::new(RecordingSink::default());
    let h = start(
        vec![scaled_to_zero_target("a", 30, ScaledToZero::Up)],
        snapshot(vec![view_keda_zero("a", None)]),
        vec![sink.clone()],
    );
    sleep(secs(100)).await;
    assert!(sink.for_service("ns/a").iter().all(|h| *h == Health::Up));

    let why = "ScaledObject a is active but no pods exist";
    h.snapshot
        .send(snapshot(vec![view_keda_zero("a", Some(why))]))
        .unwrap();
    sleep(secs(50)).await;
    assert_eq!(sink.for_service("ns/a").last(), Some(&Health::Down));
    assert_eq!(
        sink.last_reason("ns/a"),
        Some(format!("no backend pods: {why}"))
    );

    // Pod 起来了
    h.snapshot
        .send(snapshot(vec![view("a", &[POD_A])]))
        .unwrap();
    sleep(secs(15)).await;
    assert_eq!(sink.for_service("ns/a").last(), Some(&Health::Up));
}

#[tokio::test(start_paused = true)]
async fn nothing_runs_before_first_sync() {
    let sink = Arc::new(RecordingSink::default());
    let h = start(vec![target("a", 0)], None, vec![sink.clone()]);
    sleep(secs(120)).await;
    assert!(
        sink.for_service("ns/a").is_empty(),
        "首次同步完成前保持 Unknown，不上报"
    );

    h.snapshot
        .send(snapshot(vec![view("a", &[POD_A])]))
        .unwrap();
    sleep(secs(1)).await;
    assert_eq!(sink.for_service("ns/a"), vec![Health::Up]);
}

#[tokio::test(start_paused = true)]
async fn failing_sink_does_not_block_other_sinks() {
    let bad = Arc::new(RecordingSink {
        fail: true,
        ..Default::default()
    });
    let good = Arc::new(RecordingSink::default());
    let _h = start(
        vec![target("a", 90)],
        snapshot(vec![view("a", &[POD_A])]),
        vec![bad.clone(), good.clone()],
    );
    sleep(secs(125)).await;
    assert_eq!(good.for_service("ns/a").len(), 3);
    assert_eq!(
        bad.for_service("ns/a").len(),
        3,
        "失败的 sink 之后仍会被调用"
    );
}

#[tokio::test(start_paused = true)]
async fn shutdown_stops_run_without_reporting_failure() {
    let sink = Arc::new(RecordingSink::default());
    let h = start(
        vec![target("a", 0)],
        snapshot(vec![view("a", &[POD_A])]),
        vec![sink.clone()],
    );
    sleep(secs(1)).await;
    h.shutdown.send(true).unwrap();
    tokio::time::timeout(secs(10), h.task)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        sink.for_service("ns/a"),
        vec![Health::Up],
        "退出时不发 Down"
    );
}

/// 强制要求 readinessProbe（D9）：Pod 全部 Ready 也判 Down，并上报专门的指标。
#[tokio::test(start_paused = true)]
async fn backend_without_readiness_probe_is_reported_down_with_reason_and_metric() {
    let sink = Arc::new(RecordingSink::default());
    let (service, mut v) = view("a", &[POD_A]);
    v.has_readiness_probe = false;
    let mut h = start(
        vec![target("a", 30)],
        snapshot(vec![(service, v)]),
        vec![sink.clone()],
    );

    sleep(secs(20)).await;
    assert!(
        sink.for_service("ns/a").is_empty(),
        "容忍期内保持 Unknown，不上报 Up"
    );
    sleep(secs(20)).await; // 0 首次评估，30 满 down_after
    assert_eq!(sink.for_service("ns/a"), vec![Health::Down]);
    assert_eq!(
        sink.last_reason("ns/a").as_deref(),
        Some("no readinessProbe configured on backend pods; ready 1/1; restarts 0")
    );
    let batch = h.samples.try_recv().unwrap();
    let m = batch
        .iter()
        .find(|s| s.name == "pawpulse_target_readiness_probe")
        .unwrap();
    assert_eq!(m.value, 0.0);

    // 业务补上探针后，下一次评估恢复 Up，指标变 1。
    h.snapshot
        .send(snapshot(vec![view("a", &[POD_A])]))
        .unwrap();
    sleep(secs(15)).await;
    assert_eq!(sink.for_service("ns/a").last(), Some(&Health::Up));
    let mut last = None;
    while let Ok(b) = h.samples.try_recv() {
        last = Some(b);
    }
    let last = last.unwrap();
    let m = last
        .iter()
        .find(|s| s.name == "pawpulse_target_readiness_probe")
        .unwrap();
    assert_eq!(m.value, 1.0);
}

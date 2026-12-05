//! `pawpulse run`：装配发现、配置、探测、状态机和 sink。
//!
//! 结构：
//! - 调度器（[`run_with`]）盯 targets 和 snapshot，为每个"本节点有 Pod，或已缩到 0 的 target"维持一个探测 task；
//! - 每个探测 task 独立循环：探测 → 状态机 → 样本 / 上报请求；
//! - 上报器单独一个 task，并发调用各 sink，互不阻塞，退出时最多等 5s。

use crate::{t, tf};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::IsTerminal;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use anyhow::Context;
use clap::{Args, ValueEnum};
use futures::future::{BoxFuture, join_all};
use tokio::sync::{mpsc, watch};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::{Instant, MissedTickBehavior, interval_at};
use tracing::{debug, error, info, warn};

use crate::collect::probe::results_to_samples;
use crate::model::{
    EndpointKind, Health, Heartbeats, MetricKind, NoPods, ProbeMode, ProbeResult, ProbeSpec,
    ProbeTimings, Sample, ServiceView, Sink, Snapshot, Tags, Target, TargetState,
};
use crate::state::{Observation, availability_from, availability_to_samples, step, transitioned};

/// Up 状态下心跳的上报周期。
pub const REPORT_INTERVAL: Duration = Duration::from_secs(60);
/// 指标 flush 与节点采样周期。
pub const METRICS_INTERVAL: Duration = Duration::from_secs(15);
/// 退出时等待在途 sink 请求的上限。
pub const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);
/// 调度器兜底巡检周期：重启意外结束的探测 task。
const RECONCILE_INTERVAL: Duration = Duration::from_secs(30);
const FIRST_SYNC_WARN_AFTER: Duration = Duration::from_secs(60);
const HEARTBEATS_RELOAD_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum LogFormat {
    Json,
    Text,
}

#[derive(Debug, Clone, Args)]
pub struct RunArgs {
    /// Name of this node. Injected by the downward API (spec.nodeName) in a cluster; defaults to the lowercased hostname on a host
    #[arg(long, env = "NODE_NAME")]
    pub node_name: Option<String>,
    /// IP of this node (downward API status.hostIP)
    #[arg(long, env = "NODE_IP")]
    pub node_ip: Option<IpAddr>,
    /// Namespace the agent runs in, used to find the targets ConfigMap
    #[arg(long, env = "POD_NAMESPACE", default_value = "pawpulse")]
    pub namespace: String,
    /// Cluster name, used as a metric tag
    #[arg(long, env = "CLUSTER")]
    pub cluster: String,
    #[arg(long, env = "TARGETS_CONFIGMAP", default_value = "pawpulse-targets")]
    pub targets_configmap: String,
    /// Read targets from a local file and hot-reload it (host mode); when unset, watch the ConfigMap above
    #[arg(long, env = "TARGETS_FILE")]
    pub targets_file: Option<PathBuf>,
    #[arg(
        long,
        env = "HEARTBEATS_FILE",
        default_value = "/etc/pawpulse/secret/heartbeats.yaml"
    )]
    pub heartbeats_file: PathBuf,
    #[arg(long, env = "LOG_FORMAT", value_enum, default_value = "json")]
    pub log_format: LogFormat,
}

/// 探测函数。生产环境是 [`crate::collect::probe_once`]，测试注入假实现。
pub type ProbeFn =
    Arc<dyn Fn(Target, EndpointKind, SocketAddr) -> BoxFuture<'static, ProbeResult> + Send + Sync>;

/// [`run_with`] 的全部外部依赖。
pub struct Deps {
    pub targets: watch::Receiver<Arc<Vec<Target>>>,
    pub snapshot: watch::Receiver<Option<Snapshot>>,
    pub probe: ProbeFn,
    /// 心跳类 sink（消费 `report_state`）。
    pub sinks: Vec<Arc<dyn Sink>>,
    /// 样本出口；满了就丢（指标允许丢，探测不能被拖慢）。
    pub samples: Option<mpsc::Sender<Vec<Sample>>>,
    /// 公共 tag：`cluster`、`node`。
    pub base_tags: Tags,
    /// 首次探测前加 0..interval 的抖动，避免所有目标同时打出。测试里关掉。
    pub jitter: bool,
    /// 变为 `true` 时退出。
    pub shutdown: watch::Receiver<bool>,
}

struct Running {
    target: Target,
    handle: JoinHandle<()>,
}

/// 调度主循环。`shutdown` 置位后返回；返回前等待在途上报最多 [`SHUTDOWN_GRACE`]。
pub async fn run_with(deps: Deps) {
    let Deps {
        mut targets,
        mut snapshot,
        probe,
        sinks,
        samples,
        base_tags,
        jitter,
        mut shutdown,
    } = deps;

    let (report_tx, report_rx) = mpsc::channel::<(Target, TargetState)>(256);
    let reporter = tokio::spawn(reporter_loop(report_rx, sinks));

    let clock = MonoClock::new();
    let mut running: HashMap<crate::model::ServiceRef, Running> = HashMap::new();
    let mut tick = interval_at(Instant::now() + RECONCILE_INTERVAL, RECONCILE_INTERVAL);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut targets_open = true;
    let mut snapshot_open = true;

    loop {
        let current_targets = targets.borrow_and_update().clone();
        let current_snapshot = snapshot.borrow_and_update().clone();
        reconcile(
            &mut running,
            &current_targets,
            current_snapshot,
            &TaskCtx {
                clock,
                snapshot: snapshot.clone(),
                probe: probe.clone(),
                report: report_tx.clone(),
                samples: samples.clone(),
                base_tags: base_tags.clone(),
                jitter,
            },
        );

        tokio::select! {
            r = targets.changed(), if targets_open => {
                if r.is_err() {
                    warn!("{}", t!("targets source closed, keeping the last config", "targets 配置源已关闭，沿用最后一份配置"));
                    targets_open = false;
                }
            }
            r = snapshot.changed(), if snapshot_open => {
                if r.is_err() {
                    warn!("{}", t!("discovery closed, keeping the last snapshot", "发现模块已关闭，沿用最后一份快照"));
                    snapshot_open = false;
                }
            }
            _ = tick.tick() => {}
            r = shutdown.changed() => {
                if r.is_err() || *shutdown.borrow() {
                    break;
                }
            }
        }
    }

    info!(
        targets = running.len(),
        "{}",
        t!(
            "shutdown signal received, stopping probes",
            "收到退出信号，停止探测"
        )
    );
    for (_, r) in running.drain() {
        r.handle.abort();
    }
    // 关闭上报通道：上报器收完队列后等待在途请求。退出时不发 /fail。
    drop(report_tx);
    if tokio::time::timeout(SHUTDOWN_GRACE + Duration::from_secs(1), reporter)
        .await
        .is_err()
    {
        warn!(
            "{}",
            t!(
                "reporter did not finish within the grace period",
                "上报器未在宽限期内结束"
            )
        );
    }
}

/// 单调时钟：启动时取一次墙上时间，之后按 tokio 的单调时钟推进。
/// `down_after` 是时间上的容忍，不能被 NTP 校时之类的系统时间跳变拉长或缩短；
/// 测试里暂停的 tokio 时钟也由此生效。
#[derive(Clone, Copy)]
struct MonoClock {
    base_wall: SystemTime,
    base_mono: Instant,
}

impl MonoClock {
    fn new() -> Self {
        Self {
            base_wall: SystemTime::now(),
            base_mono: Instant::now(),
        }
    }

    fn now(&self) -> SystemTime {
        self.base_wall + self.base_mono.elapsed()
    }
}

#[derive(Clone)]
struct TaskCtx {
    clock: MonoClock,
    snapshot: watch::Receiver<Option<Snapshot>>,
    probe: ProbeFn,
    report: mpsc::Sender<(Target, TargetState)>,
    samples: Option<mpsc::Sender<Vec<Sample>>>,
    base_tags: Tags,
    jitter: bool,
}

/// 让 `running` 与"应当运行的 target 集合"一致。
fn reconcile(
    running: &mut HashMap<crate::model::ServiceRef, Running>,
    targets: &[Target],
    snapshot: Option<Snapshot>,
    ctx: &TaskCtx,
) {
    // 尚未完成首次同步：不能把"还没同步"当成"没有 Pod"，保持现状。
    let Some(snapshot) = snapshot else { return };

    let desired: HashMap<_, _> = targets
        .iter()
        .filter(|t| snapshot.get(&t.service).is_some_and(should_evaluate))
        .map(|t| (t.service.clone(), t))
        .collect();

    running.retain(|service, r| {
        let keep = desired.get(service).is_some_and(|t| **t == r.target);
        if !keep {
            debug!(%service, "{}", t!("stopping probe task (target removed or changed, or its Pods are all on other nodes)", "停止探测 task（target 被移除、被修改，或 Pod 都在别的节点上）"));
            r.handle.abort();
        }
        keep
    });

    for (service, target) in desired {
        match running.get(&service) {
            Some(r) if !r.handle.is_finished() => {}
            existing => {
                if existing.is_some() {
                    error!(%service, "{}", t!("probe task ended unexpectedly, restarting", "探测 task 意外结束，重启"));
                } else {
                    info!(%service, "{}", t!("starting probe task", "启动探测 task"));
                }
                let handle = tokio::spawn(target_loop(target.clone(), ctx.clone()));
                running.insert(
                    service,
                    Running {
                        target: target.clone(),
                        handle,
                    },
                );
            }
        }
    }
}

/// 本节点是否负责评估这个 Service：本节点有它的 Pod，或者它在全集群没有后端 Pod。
///
/// 没有后端 Pod 时每个节点的 agent 都会上报：没有哪个节点"拥有"一个不存在的 Pod，
/// 而只让其中一个节点上报就得引入选主。Pod 都在别的节点上时仍然不评估。
fn should_evaluate(view: &ServiceView) -> bool {
    view.total_pods == 0 || !view.local_pods.is_empty()
}

/// 没有后端 Pod 的原因变化时记一条日志（进入、原因改变、恢复）。
fn log_no_pods(service: &crate::model::ServiceRef, target: &Target, no_pods: Option<NoPods<'_>>) {
    match no_pods {
        Some(NoPods::Idle) => info!(
            %service,
            report = target.scaled_to_zero.as_str(),
            "{}", t!("Service is scaled to zero by KEDA, reporting per the scaled_to_zero policy", "Service 被 KEDA 空闲缩到 0，按 scaled_to_zero 策略上报")
        ),
        Some(NoPods::Unmanaged) => warn!(
            %service,
            down_after = %humantime::format_duration(target.down_after),
            "{}", t!("Service has no backend Pods in the whole cluster and is not scaled by KEDA, treating as unhealthy", "Service 在全集群没有后端 Pod，且不由 KEDA 伸缩：按异常处理")
        ),
        Some(NoPods::Fault(why)) => warn!(
            %service,
            why,
            down_after = %humantime::format_duration(target.down_after),
            "{}", t!("Service has no backend Pods but KEDA says it should not be at zero, treating as unhealthy", "Service 没有后端 Pod，而 KEDA 的状态说明不该为零：按异常处理")
        ),
        None => {
            info!(%service, "{}", t!("Service has backend Pods again, resuming evaluation by ready backends", "Service 重新有了后端 Pod，恢复按就绪后端数判定"))
        }
    }
}

/// 单个 target 的评估循环。被 abort 即结束。
///
/// 每个评估周期：读本节点就绪后端数 →（按需）探测 → 状态机 → 样本 / 上报请求。
/// 探测什么时候跑见 [`ProbeMode`]。
async fn target_loop(target: Target, ctx: TaskCtx) {
    let service = target.service.clone();
    let mut tags = ctx.base_tags.clone();
    tags.insert("namespace", service.namespace.clone());
    tags.insert("service", service.name.clone());

    let eval_interval = target.eval_interval();
    let start = if ctx.jitter {
        Instant::now() + jitter_for(&service, eval_interval)
    } else {
        Instant::now()
    };
    let mut eval_tick = interval_at(start, eval_interval);
    eval_tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut report_tick = interval_at(Instant::now() + REPORT_INTERVAL, REPORT_INTERVAL);
    report_tick.set_missed_tick_behavior(MissedTickBehavior::Delay);

    let mut state = TargetState::initial(ctx.clock.now());
    let mut warned_probe_missing = false;
    // 上一轮"没有后端 Pod"的原因（owned，便于跨轮比较）。
    let mut last_no_pods: Option<Option<String>> = None;

    loop {
        tokio::select! {
            _ = eval_tick.tick() => {
                let view = ctx.snapshot.borrow().as_ref().and_then(|s| s.get(&service).cloned());
                let Some(view) = view.filter(should_evaluate) else {
                    // 调度器随后会停掉本 task；这一轮不评估。
                    continue;
                };
                let avail = availability_from(&view);

                // 没有后端 Pod：没有 Pod 可探测，也无从判断 readinessProbe，只看原因（见 NoPods）。
                let no_pods = view.no_pods();
                let scaled_to_zero = no_pods.is_some();
                let key = no_pods.map(|n| match n {
                    NoPods::Idle => "idle".to_owned(),
                    NoPods::Unmanaged => String::new(),
                    NoPods::Fault(why) => why.to_owned(),
                });
                if key != last_no_pods.clone().unwrap_or(None) {
                    log_no_pods(&service, &target, no_pods);
                    last_no_pods = Some(key);
                }

                // always：每轮都探测。on_failure：只在就绪后端为零时探测，用来说明原因。
                let round = match &target.probe {
                    Some(spec)
                        if !scaled_to_zero
                            && (spec.mode == ProbeMode::Always || avail.ready == 0) =>
                    {
                        Some(probe_round(&target, spec, &view, &ctx.probe).await)
                    }
                    _ => None,
                };
                // 强制要求后端配 readinessProbe：没配就按不健康处理，持续 down_after 后报 Down。
                let probe_missing = !scaled_to_zero && !view.has_readiness_probe;
                if !scaled_to_zero && probe_missing != warned_probe_missing {
                    if probe_missing {
                        error!(
                            %service,
                            down_after = %humantime::format_duration(target.down_after),
                            "{}", t!("backend Pods have no readinessProbe: Ready does not mean the app works, will be reported Down", "后端 Pod 没有配置 readinessProbe：Ready 不代表业务可用，将被判为 Down")
                        );
                    } else {
                        info!(%service, "{}", t!("backend Pods now have a readinessProbe", "后端 Pod 已配置 readinessProbe"));
                    }
                    warned_probe_missing = probe_missing;
                }
                let now = ctx.clock.now();
                let obs = Observation {
                    at: now,
                    avail: &avail,
                    probe: round.as_ref().map(|r| &r.worst),
                    probe_decides: target.probe_decides(),
                    readiness_probe_missing: probe_missing,
                    no_pods,
                    scaled_to_zero: target.scaled_to_zero,
                };
                let next = step(&state, &obs, target.down_after);
                let changed = transitioned(&state, &next);
                state = next;

                if let Some(tx) = &ctx.samples {
                    let mut samples = availability_to_samples(&state, &tags);
                    // 缩到 0 时没有 Pod，合规与否未知，不上报这一项。
                    if !scaled_to_zero {
                        samples.push(Sample {
                            name: "pawpulse_target_readiness_probe",
                            kind: MetricKind::Gauge,
                            value: if probe_missing { 0.0 } else { 1.0 },
                            tags: tags.clone(),
                            at: now,
                        });
                    }
                    if let Some(round) = &round {
                        samples.extend(results_to_samples(&round.worst, tags.clone()));
                        if let Some(r) = &round.cluster_ip {
                            samples.extend(results_to_samples(r, tags.clone()));
                        }
                    }
                    if tx.try_send(samples).is_err() {
                        debug!(%service, "{}", t!("sample channel full or closed, dropping this round of samples", "样本通道已满或已关闭，丢弃本轮样本"));
                    }
                }

                if changed {
                    info!(
                        %service,
                        health = ?state.health,
                        reason = state.reason.as_deref().unwrap_or(""),
                        "{}", t!("health state changed", "健康状态变化")
                    );
                    send_report(&ctx, &target, &state);
                    report_tick.reset();
                }
            }
            _ = report_tick.tick() => {
                if state.health != Health::Unknown {
                    send_report(&ctx, &target, &state);
                }
            }
        }
    }
}

fn send_report(ctx: &TaskCtx, target: &Target, state: &TargetState) {
    if ctx
        .report
        .try_send((target.clone(), state.clone()))
        .is_err()
    {
        warn!(service = %target.service, "{}", t!("report queue full, dropping this report", "上报队列已满，丢弃本次上报"));
    }
}

struct Round {
    /// 本节点各 Pod 探测结果中最差的一个，喂给状态机。
    worst: ProbeResult,
    /// ClusterIP 探测结果，只进指标。
    cluster_ip: Option<ProbeResult>,
}

/// 探测本节点的 Pod；`mode: always` 时再对 ClusterIP 探一次（headless 或找不到端口映射时跳过）。
///
/// 有 Ready 的 Pod 时只探测它们：滚动更新时未 Ready 的新 Pod 探测必然失败，但流量并不走它们。
/// 一个 Ready 的都没有时探测全部 Pod，结果用来说明失败原因。
async fn probe_round(
    target: &Target,
    spec: &ProbeSpec,
    view: &ServiceView,
    probe: &ProbeFn,
) -> Round {
    let port = spec.kind.port();
    let any_ready = view.local_pods.iter().any(|p| p.ready && p.ip.is_some());
    let pod_probes = view
        .local_pods
        .iter()
        .filter(|p| p.ready || !any_ready)
        .filter_map(|p| p.ip)
        .map(|ip| probe(target.clone(), EndpointKind::Pod, SocketAddr::new(ip, port)));
    // target 里的端口是 Pod 端口；ClusterIP 上要用映射回的 Service 端口。
    // ClusterIP 探测只产出指标，on_failure 模式下不需要。
    let cluster_addr = (spec.mode == ProbeMode::Always)
        .then(|| view.cluster_ip.zip(view.service_port_for(port)))
        .flatten()
        .map(|(ip, svc_port)| SocketAddr::new(ip, svc_port));
    let cluster_probe = async {
        match cluster_addr {
            Some(addr) => Some(probe(target.clone(), EndpointKind::ClusterIp, addr).await),
            None => None,
        }
    };
    let (pod_results, cluster_ip) = tokio::join!(join_all(pod_probes), cluster_probe);

    let worst = pod_results
        .into_iter()
        .reduce(worse)
        .unwrap_or_else(|| ProbeResult {
            // 有 Pod 但都还没分到 IP（Pending）：记为一次失败。
            service: target.service.clone(),
            endpoint: EndpointKind::Pod,
            addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port),
            at: SystemTime::now(),
            ok: false,
            http_status: None,
            timings: ProbeTimings::default(),
            error: Some("no pod ip assigned".into()),
        });
    Round { worst, cluster_ip }
}

/// 取两个结果里更差的：失败优先于成功；同为成功或同为失败时取耗时更长的。
fn worse(a: ProbeResult, b: ProbeResult) -> ProbeResult {
    match (a.ok, b.ok) {
        (false, true) => a,
        (true, false) => b,
        _ if b.timings.total > a.timings.total => b,
        _ => a,
    }
}

/// 由 service 名决定的稳定抖动，范围 `[0, interval)`。
fn jitter_for(service: &crate::model::ServiceRef, interval: Duration) -> Duration {
    let mut h = DefaultHasher::new();
    service.hash(&mut h);
    let ms = interval.as_millis().max(1) as u64;
    Duration::from_millis(h.finish() % ms)
}

/// 并发调用各 sink。单个 sink 失败只记日志，不影响其它 sink 和后续上报。
async fn reporter_loop(mut rx: mpsc::Receiver<(Target, TargetState)>, sinks: Vec<Arc<dyn Sink>>) {
    let mut inflight: JoinSet<()> = JoinSet::new();
    loop {
        tokio::select! {
            msg = rx.recv() => {
                let Some((target, state)) = msg else { break };
                let target = Arc::new(target);
                let state = Arc::new(state);
                for sink in &sinks {
                    let (sink, target, state) = (sink.clone(), target.clone(), state.clone());
                    inflight.spawn(async move {
                        if let Err(e) = sink.report_state(&target, &state).await {
                            warn!(sink = sink.name(), service = %target.service, error = %e, "{}", t!("report failed", "上报失败"));
                        }
                    });
                }
            }
            Some(r) = inflight.join_next(), if !inflight.is_empty() => {
                if let Err(e) = r && e.is_panic() {
                    error!("{}", t!("sink report task panicked", "sink 上报 task panic"));
                }
            }
        }
    }
    let drain = async { while inflight.join_next().await.is_some() {} };
    if tokio::time::timeout(SHUTDOWN_GRACE, drain).await.is_err() {
        warn!(
            remaining = inflight.len(),
            "{}",
            t!(
                "grace period over, abandoning in-flight reports",
                "宽限期结束，放弃在途上报"
            )
        );
        inflight.shutdown().await;
    }
}

// ---------- 生产环境装配 ----------

pub async fn run(args: RunArgs) -> anyhow::Result<()> {
    init_logging(args.log_format);
    // 空字符串（环境文件里留空的 `NODE_NAME=`）按未设置处理。
    let node_name = args
        .node_name
        .clone()
        .filter(|n| !n.trim().is_empty())
        .or_else(crate::host::hostname)
        .context(t!(
            "cannot determine the node name: pass --node-name or set NODE_NAME",
            "无法确定节点名：请用 --node-name 或环境变量 NODE_NAME 指定"
        ))?;
    info!(
        version = env!("CARGO_PKG_VERSION"),
        node = %node_name,
        cluster = %args.cluster,
        targets = %match &args.targets_file {
            Some(p) => format!("file:{}", p.display()),
            None => format!("configmap:{}/{}", args.namespace, args.targets_configmap),
        },
        "{}", t!("pawpulse starting", "pawpulse 启动")
    );

    let client = crate::host::kube_client(None).await?;
    let snapshot = crate::discovery::spawn_discovery(client.clone(), Some(node_name.clone()));
    let targets = match &args.targets_file {
        Some(path) => crate::config::spawn_targets_file_watch(path.clone()),
        None => crate::config::spawn_config_watch(client, &args.namespace, &args.targets_configmap),
    };

    let heartbeats = spawn_heartbeats_reload(args.heartbeats_file.clone());
    let http = reqwest::Client::builder()
        .user_agent(concat!("pawpulse/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(10))
        .build()?;
    let (sinks, metrics) = crate::sink::build_sinks(http, heartbeats);

    let mut base_tags = Tags::new();
    base_tags.insert("cluster", args.cluster.clone());
    base_tags.insert("node", node_name);

    let (sample_tx, sample_rx) = mpsc::channel::<Vec<Sample>>(1024);
    let metrics_task = tokio::spawn(metrics_loop(sample_rx, metrics, base_tags.clone()));

    // 首次同步迟迟不完成（多半是 RBAC 缺 list/watch）时进程不会报错退出，只是什么都不做；
    // 给一个明确的错误信号。
    let mut first_sync = snapshot.clone();
    tokio::spawn(async move {
        let synced = first_sync.wait_for(|s| s.is_some());
        if tokio::time::timeout(FIRST_SYNC_WARN_AFTER, synced)
            .await
            .is_err()
        {
            error!(
                waited_secs = FIRST_SYNC_WARN_AFTER.as_secs(),
                "{}",
                t!(
                    "cluster discovery has not finished its first sync: no probes or heartbeats until it does, check RBAC and apiserver connectivity",
                    "集群发现仍未完成首次同步：在此之前不会有任何探测和心跳，请检查 RBAC 与 apiserver 连通性"
                )
            );
        }
    });

    let (shutdown_tx, shutdown) = watch::channel(false);
    tokio::spawn(async move {
        wait_for_signal().await;
        let _ = shutdown_tx.send(true);
    });

    let probe: ProbeFn = Arc::new(|target, endpoint, addr| {
        Box::pin(async move { crate::collect::probe_once(&target, endpoint, addr).await })
    });

    run_with(Deps {
        targets,
        snapshot,
        probe,
        sinks,
        samples: Some(sample_tx),
        base_tags,
        jitter: true,
        shutdown,
    })
    .await;

    metrics_task.abort();
    info!("{}", t!("pawpulse exiting", "pawpulse 退出"));
    Ok(())
}

fn init_logging(format: LogFormat) {
    use tracing_subscriber::{EnvFilter, fmt};
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    // 颜色只给终端：写进 journald 或容器日志的转义序列只会变成乱码。
    let builder = fmt()
        .with_env_filter(filter)
        .with_ansi(std::io::stderr().is_terminal())
        .with_writer(std::io::stderr);
    let result = match format {
        LogFormat::Json => builder.json().try_init(),
        LogFormat::Text => builder.try_init(),
    };
    if let Err(e) = result {
        eprintln!(
            "{}",
            tf!("failed to initialize logging: {e}", "初始化日志失败: {e}")
        );
    }
}

async fn wait_for_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    _ = term.recv() => {}
                    _ = tokio::signal::ctrl_c() => {}
                }
            }
            Err(e) => {
                warn!(error = %e, "{}", t!("cannot listen for SIGTERM, listening for Ctrl-C only", "无法监听 SIGTERM，仅监听 Ctrl-C"));
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

/// 加载心跳文件并每 60s 按 mtime 检查重载。文件缺失或无效时保留上一份（初始为空）。
fn spawn_heartbeats_reload(path: PathBuf) -> watch::Receiver<Arc<Heartbeats>> {
    let mut mtime = file_mtime(&path);
    let initial = match crate::config::load_heartbeats(&path) {
        Ok(hb) => {
            info!(
                targets = hb.urls.len(),
                metrics = hb.metrics.is_some(),
                "{}",
                t!("heartbeats file loaded", "已加载心跳文件")
            );
            hb
        }
        Err(e) => {
            warn!(error = %e, "{}", t!("heartbeats file unavailable, not sending heartbeats for now", "心跳文件不可用，暂不上报心跳"));
            Heartbeats::default()
        }
    };
    let (tx, rx) = watch::channel(Arc::new(initial));
    tokio::spawn(async move {
        let mut tick = interval_at(
            Instant::now() + HEARTBEATS_RELOAD_INTERVAL,
            HEARTBEATS_RELOAD_INTERVAL,
        );
        loop {
            tick.tick().await;
            let now = file_mtime(&path);
            if now == mtime {
                continue;
            }
            match crate::config::load_heartbeats(&path) {
                Ok(hb) => {
                    info!(
                        targets = hb.urls.len(),
                        "{}",
                        t!("heartbeats file reloaded", "心跳文件已重载")
                    );
                    mtime = now;
                    if tx.send(Arc::new(hb)).is_err() {
                        break;
                    }
                }
                // 不更新 mtime：下一轮继续重试，直到文件有效。
                Err(e) => {
                    error!(error = %e, "{}", t!("heartbeats file reload failed, keeping the old config", "心跳文件重载失败，保留旧配置"))
                }
            }
        }
    });
    rx
}

fn file_mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// 汇集样本进指标 sink，并每 15s 采一次节点负载、flush 一次。
async fn metrics_loop(
    mut rx: mpsc::Receiver<Vec<Sample>>,
    metrics: Arc<crate::sink::BetterStackMetrics>,
    base_tags: Tags,
) {
    let mut tick = interval_at(Instant::now() + METRICS_INTERVAL, METRICS_INTERVAL);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut last_dropped = 0u64;
    loop {
        tokio::select! {
            batch = rx.recv() => {
                let Some(batch) = batch else { break };
                if let Err(e) = metrics.push_samples(&batch).await {
                    warn!(error = %e, "{}", t!("failed to queue metrics", "指标入队失败"));
                }
            }
            _ = tick.tick() => {
                let node = crate::collect::node::sample_node(&base_tags);
                if let Err(e) = metrics.push_samples(&node).await {
                    warn!(error = %e, "{}", t!("failed to queue node metrics", "节点指标入队失败"));
                }
                if let Err(e) = metrics.flush().await {
                    warn!(error = %e, "{}", t!("failed to push metrics", "指标推送失败"));
                }
                let dropped = metrics.dropped();
                if dropped != last_dropped {
                    warn!(dropped_total = dropped, "{}", t!("metric samples were dropped", "有指标样本被丢弃"));
                    last_dropped = dropped;
                }
            }
        }
    }
}

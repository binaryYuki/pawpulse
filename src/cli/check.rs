//! `pawpulse check`：上线前体检。校验 targets 和心跳文件、两者是否对得上，以及集群连通性。
//!
//! 守护进程遇到配置问题只记日志、不退出（避免一次手误让监控整体下线），代价是问题不显眼。
//! 这个命令把这些问题一次列出来，有失败项时以非零状态退出，适合改完配置后或在 CI 里跑。

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::bail;
use clap::Args;
use k8s_openapi::api::core::v1::{Pod, Service};
use kube::Api;
use kube::api::ListParams;

use crate::cli::style;
use crate::config::{load_heartbeats, load_targets_file, parse_targets};
use crate::discovery::keda;
use crate::host::{self, HostEnv, Settings};
use crate::model::{Heartbeats, ServiceRef, SinkKind, Target};
use crate::{t, tf};

const CLUSTER_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Args)]
pub struct CheckArgs {
    /// The daemon's environment file; CLUSTER, KUBECONFIG, TARGETS_FILE and the like are taken from it
    #[arg(long, default_value = host::ENV_FILE)]
    pub env_file: PathBuf,
    /// Targets file (default: TARGETS_FILE from the environment file, otherwise the ConfigMap in the cluster)
    #[arg(long)]
    pub targets_file: Option<PathBuf>,
    /// Heartbeats file (default: HEARTBEATS_FILE from the environment file)
    #[arg(long)]
    pub heartbeats_file: Option<PathBuf>,
    #[arg(long)]
    pub kubeconfig: Option<PathBuf>,
    /// Validate local files only; do not connect to the cluster
    #[arg(long)]
    pub offline: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Ok,
    Info,
    Warn,
    Fail,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub level: Level,
    pub text: String,
}

impl Item {
    pub fn new(level: Level, text: impl Into<String>) -> Self {
        Self {
            level,
            text: text.into(),
        }
    }
}

/// 纯函数：targets 与心跳文件各自是否有效，以及两者是否对得上。
/// `Err` 里是已经可以直接展示的错误文本。
pub fn check_config(
    targets: &Result<Vec<Target>, String>,
    heartbeats: &Result<Heartbeats, String>,
) -> Vec<Item> {
    let mut items = Vec::new();
    match targets {
        Ok(t) if t.is_empty() => items.push(Item::new(
            Level::Warn,
            t!(
                "targets file is empty: the daemon will not monitor any Service (generate it with `pawpulse discover`)",
                "targets 为空：守护进程不会监控任何服务（用 `pawpulse discover` 生成）"
            ),
        )),
        Ok(t) => items.push(Item::new(
            Level::Ok,
            tf!("targets valid, {} in total", "targets 有效，共 {} 个", t.len()),
        )),
        Err(e) => items.push(Item::new(Level::Fail, tf!("targets invalid: {e}", "targets 无效：{e}"))),
    }
    match heartbeats {
        Ok(hb) => items.push(Item::new(
            Level::Ok,
            tf!(
                "heartbeats file valid, covers {} Services",
                "心跳文件有效，覆盖 {} 个服务",
                hb.urls.len()
            ),
        )),
        Err(e) => items.push(Item::new(
            Level::Fail,
            tf!("heartbeats file invalid: {e}", "心跳文件无效：{e}"),
        )),
    }
    let (Ok(targets), Ok(hb)) = (targets, heartbeats) else {
        return items;
    };

    // 缺 URL 时运行时只记一条 warn、不上报：监控静默失效，所以这里算失败。
    for t in targets {
        for sink in &t.sinks {
            if hb.url(&t.service, *sink).is_none() {
                items.push(Item::new(
                    Level::Fail,
                    tf!(
                        "{} has no {} heartbeat URL, its status will not be reported",
                        "{} 缺少 {} 的心跳 URL，状态不会上报",
                        t.service,
                        sink.as_str()
                    ),
                ));
            }
        }
    }
    // 没有 token，gatus sink 的每次推送都会失败：同样算失败。
    if hb.gatus().is_none() && targets.iter().any(|t| t.sinks.contains(&SinkKind::Gatus)) {
        items.push(Item::new(
            Level::Fail,
            t!(
                "targets use the gatus sink, but the heartbeats file has no gatus.token",
                "有 target 用了 gatus sink，但心跳文件里没有 gatus.token"
            ),
        ));
    }
    let known: HashSet<&ServiceRef> = targets.iter().map(|t| &t.service).collect();
    let mut orphans: Vec<&ServiceRef> = hb.urls.keys().filter(|s| !known.contains(s)).collect();
    orphans.sort();
    for s in orphans {
        items.push(Item::new(
            Level::Warn,
            tf!(
                "{s} is in the heartbeats file but not in targets, so it is unused",
                "心跳文件里的 {s} 不在 targets 中，不会被用到"
            ),
        ));
    }
    items.push(match hb.metrics() {
        Some(m) => Item::new(
            Level::Ok,
            tf!(
                "metrics push configured ({})",
                "指标推送已配置（{}）",
                m.host
            ),
        ),
        None => Item::new(
            Level::Info,
            t!(
                "metrics push (metrics.betterstack) not configured, heartbeats only",
                "未配置指标推送（metrics.betterstack），只上报心跳"
            ),
        ),
    });
    items
}

/// 连集群核对：apiserver 可达、节点名对得上、target 的 Service 都存在。
pub async fn check_cluster(
    client: &kube::Client,
    node_name: Option<&str>,
    targets: &[Target],
) -> Vec<Item> {
    let mut items = Vec::new();
    match client.apiserver_version().await {
        Ok(v) => items.push(Item::new(
            Level::Ok,
            tf!(
                "apiserver reachable ({})",
                "apiserver 可达（{}）",
                v.git_version
            ),
        )),
        Err(e) => {
            items.push(Item::new(
                Level::Fail,
                tf!("apiserver unreachable: {e}", "apiserver 不可达：{e}"),
            ));
            return items;
        }
    }

    // 节点名对不上时守护进程认为"本节点没有任何 Pod"，什么都不报也不出错，必须在这里拦住。
    // 用 Pod 的 spec.nodeName 反查，而不是读 Node 对象：最小权限的 ServiceAccount 没有 nodes 权限。
    if let Some(node) = node_name {
        let params = ListParams::default()
            .fields(&format!("spec.nodeName={node}"))
            .limit(1);
        match Api::<Pod>::all(client.clone()).list(&params).await {
            Ok(list) if list.items.is_empty() => items.push(Item::new(
                Level::Fail,
                tf!(
                    "no Pod in the cluster is scheduled on node `{node}`: NODE_NAME most likely differs from the name in `kubectl get nodes`",
                    "集群里没有调度到节点 `{node}` 的 Pod：NODE_NAME 很可能和 `kubectl get nodes` 里的名字不一致"
                ),
            )),
            Ok(_) => items.push(Item::new(
                Level::Ok,
                tf!(
                    "node name `{node}` matches the cluster",
                    "节点名 `{node}` 与集群一致"
                ),
            )),
            Err(e) => items.push(Item::new(
                Level::Fail,
                tf!("cannot list Pods: {e}", "无法 list Pod：{e}"),
            )),
        }
    }

    match Api::<Service>::all(client.clone())
        .list(&ListParams::default())
        .await
    {
        Ok(list) => {
            let existing: HashSet<ServiceRef> = list
                .items
                .iter()
                .filter_map(|s| {
                    Some(ServiceRef::new(
                        s.metadata.namespace.clone()?,
                        s.metadata.name.clone()?,
                    ))
                })
                .collect();
            let missing: Vec<&Target> = targets
                .iter()
                .filter(|t| !existing.contains(&t.service))
                .collect();
            for t in &missing {
                items.push(Item::new(
                    Level::Warn,
                    tf!(
                        "Service {} not found in the cluster",
                        "集群里找不到 Service {}",
                        t.service
                    ),
                ));
            }
            if missing.is_empty() && !targets.is_empty() {
                items.push(Item::new(
                    Level::Ok,
                    t!("all target Services exist", "所有 target 的 Service 都存在"),
                ));
            }
        }
        Err(e) => items.push(Item::new(
            Level::Fail,
            tf!("cannot list Services: {e}", "无法 list Service：{e}"),
        )),
    }

    // KEDA 支持是自动启用的：这里说明它现在是开是关，以及关着意味着什么。
    items.push(match keda::detect(client).await {
        Ok(()) => Item::new(
            Level::Ok,
            t!(
                "KEDA HTTP Add-on detected: Services it scales are reported per scaled_to_zero when idle and scaled to zero",
                "检测到 KEDA HTTP Add-on：由它伸缩的 Service 空闲缩到 0 时按 scaled_to_zero 上报"
            ),
        ),
        Err(keda::Absent::NotInstalled) => Item::new(
            Level::Info,
            t!(
                "KEDA HTTP Add-on not detected: a Service with no backend Pods is always reported unhealthy",
                "未检测到 KEDA HTTP Add-on：Service 没有后端 Pod 时一律按异常处理"
            ),
        ),
        Err(keda::Absent::Forbidden) => Item::new(
            Level::Warn,
            t!(
                "Not allowed to read keda.sh / http.keda.sh objects, so KEDA support is off: a Service with no backend Pods is always reported unhealthy. If KEDA is installed in the cluster, re-apply PawPulse's RBAC manifest; otherwise ignore this",
                "无权读取 keda.sh / http.keda.sh 的对象，KEDA 支持未启用：Service 没有后端 Pod 时一律按异常处理。             集群装了 KEDA 的话请重新 apply PawPulse 的 RBAC 清单；没装可以忽略"
            ),
        ),
        Err(keda::Absent::Unreachable) => {
            Item::new(
            Level::Warn,
            t!(
                "could not reach the apiserver while detecting KEDA, unconfirmed",
                "检测 KEDA 时访问 apiserver 出错，未能确认"
            ),
        )
        }
    });
    items
}

/// 从 ConfigMap 读 targets（未使用本地文件时）。
pub async fn load_targets_configmap(
    client: &kube::Client,
    namespace: &str,
    name: &str,
) -> Result<Vec<Target>, String> {
    use k8s_openapi::api::core::v1::ConfigMap;
    // 带 metadata.name 的 list：最小权限的 Role 用 resourceNames 限定，只放行这种请求。
    let params = ListParams::default().fields(&format!("metadata.name={name}"));
    let list = Api::<ConfigMap>::namespaced(client.clone(), namespace)
        .list(&params)
        .await
        .map_err(|e| {
            tf!(
                "failed to read ConfigMap {namespace}/{name}: {e}",
                "读取 ConfigMap {namespace}/{name} 失败：{e}"
            )
        })?;
    let cm = list.items.into_iter().next().ok_or_else(|| {
        tf!(
            "ConfigMap {namespace}/{name} does not exist",
            "ConfigMap {namespace}/{name} 不存在"
        )
    })?;
    let yaml = cm
        .data
        .as_ref()
        .and_then(|d| d.get(crate::config::TARGETS_KEY))
        .ok_or_else(|| {
            tf!(
                "ConfigMap is missing the {} key",
                "ConfigMap 缺少 {} 键",
                crate::config::TARGETS_KEY
            )
        })?;
    parse_targets(yaml).map_err(|e| e.to_string())
}

fn print(item: &Item) {
    match item.level {
        Level::Ok => style::ok(&item.text),
        Level::Info => eprintln!("{} {}", style::paint("·", style::DIM), item.text),
        Level::Warn => style::warn(&item.text),
        Level::Fail => style::fail(&item.text),
    }
}

fn section(title: &str) {
    eprintln!("\n{}", style::bold(&style::paint(title, style::BRAND)));
}

/// 体检过程中产生的输出。命令行边跑边打印，面板收集起来一次返回。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Emit {
    Section(&'static str),
    /// 分组下的说明文字（不是检查项）。
    Note(String),
    Item(Item),
}

/// 跑一遍完整体检。`settings` 由调用方解析好（命令行参数的覆盖也在调用方做）。
pub async fn collect(settings: &Settings, offline: bool, emit: &mut (dyn FnMut(Emit) + Send)) {
    let item = |emit: &mut (dyn FnMut(Emit) + Send), level: Level, text: String| {
        emit(Emit::Item(Item::new(level, text)));
    };

    emit(Emit::Section(t!("Environment", "环境")));
    match (&settings.env.error, settings.env.loaded) {
        (Some(e), _) => item(
            emit,
            Level::Warn,
            tf!(
                "cannot read environment file {} ({e}), probably needs sudo; using the current process environment instead",
                "读不了环境文件 {}（{e}），多半需要 sudo；改用当前进程的环境变量",
                settings.env.path.display()
            ),
        ),
        (None, true) => item(
            emit,
            Level::Ok,
            tf!(
                "environment file {}",
                "环境文件 {}",
                settings.env.path.display()
            ),
        ),
        (None, false) => item(
            emit,
            Level::Info,
            tf!(
                "no environment file {}, using the current process environment",
                "没有环境文件 {}，使用当前进程的环境变量",
                settings.env.path.display()
            ),
        ),
    }
    match &settings.cluster {
        Some(c) => item(emit, Level::Ok, tf!("cluster name {c}", "集群名 {c}")),
        None => item(
            emit,
            Level::Fail,
            t!(
                "CLUSTER is not set, `pawpulse run` cannot start",
                "未设置 CLUSTER，`pawpulse run` 无法启动"
            )
            .into(),
        ),
    }
    match &settings.node_name {
        Some(n) => item(emit, Level::Ok, tf!("node name {n}", "节点名 {n}")),
        None => item(
            emit,
            Level::Fail,
            t!(
                "cannot determine the node name, set NODE_NAME",
                "无法确定节点名，请设置 NODE_NAME"
            )
            .into(),
        ),
    }
    // 只在由 systemd 管理的宿主机上有意义：单元去掉了全部 capability。
    if settings.env.loaded && cfg!(target_os = "linux") {
        let files = [
            settings.kubeconfig.as_deref(),
            settings.targets_file.as_deref(),
            Some(settings.heartbeats_file.as_path()),
        ];
        for path in files.into_iter().flatten() {
            if let Err(e) = host::daemon_can_read(path) {
                item(emit, Level::Fail, e);
            }
        }
    }

    // 集群连接：离线模式跳过；ConfigMap 模式下 targets 也要靠它。
    let client = if offline {
        None
    } else {
        let connect = host::kube_client(settings.kubeconfig.as_deref());
        match tokio::time::timeout(CLUSTER_TIMEOUT, connect).await {
            Ok(Ok(c)) => Some(c),
            Ok(Err(e)) => {
                item(emit, Level::Fail, format!("{e:#}"));
                None
            }
            Err(_) => {
                item(
                    emit,
                    Level::Fail,
                    t!("timed out connecting to the cluster", "连接集群超时").into(),
                );
                None
            }
        }
    };

    emit(Emit::Section(t!("Configuration", "配置")));
    emit(Emit::Note(tf!(
        "targets     {}\nheartbeats  {}",
        "targets  {}\n心跳     {}",
        settings.targets_source(),
        settings.heartbeats_file.display()
    )));
    let targets: Result<Vec<Target>, String> = match (&settings.targets_file, &client) {
        (Some(path), _) => load_targets_file(path).map_err(|e| e.to_string()),
        (None, Some(client)) => {
            let load =
                load_targets_configmap(client, &settings.namespace, &settings.targets_configmap);
            tokio::time::timeout(CLUSTER_TIMEOUT, load)
                .await
                .unwrap_or_else(|_| {
                    Err(t!("timed out reading the ConfigMap", "读取 ConfigMap 超时").into())
                })
        }
        (None, None) => Err(t!(
            "no local targets file, and cannot reach the cluster to read the ConfigMap",
            "没有本地 targets 文件，又连不上集群读 ConfigMap"
        )
        .into()),
    };
    let heartbeats = load_heartbeats(&settings.heartbeats_file).map_err(|e| e.to_string());
    for found in check_config(&targets, &heartbeats) {
        emit(Emit::Item(found));
    }

    if let Some(client) = &client {
        emit(Emit::Section(t!("Cluster", "集群")));
        let empty = Vec::new();
        let check = check_cluster(
            client,
            settings.node_name.as_deref(),
            targets.as_ref().unwrap_or(&empty),
        );
        match tokio::time::timeout(CLUSTER_TIMEOUT * 2, check).await {
            Ok(found) => found.into_iter().for_each(|i| emit(Emit::Item(i))),
            Err(_) => item(
                emit,
                Level::Fail,
                t!("cluster check timed out", "集群检查超时").into(),
            ),
        }
    }
}

pub async fn run(args: CheckArgs) -> anyhow::Result<()> {
    let mut settings = Settings::resolve(HostEnv::load(&args.env_file));
    if let Some(p) = args.targets_file {
        settings.targets_file = Some(p);
    }
    if let Some(p) = args.heartbeats_file {
        settings.heartbeats_file = p;
    }
    if let Some(p) = args.kubeconfig {
        settings.kubeconfig = Some(p);
    } else if settings.kubeconfig.is_none() {
        settings.kubeconfig = host::find_kubeconfig(None, &settings.env);
    }

    let (mut fails, mut warns) = (0, 0);
    let mut emit = |e: Emit| match e {
        Emit::Section(title) => section(title),
        Emit::Note(text) => {
            for line in text.lines() {
                eprintln!("{}", style::paint(&format!("  {line}"), style::DIM));
            }
        }
        Emit::Item(item) => {
            match item.level {
                Level::Fail => fails += 1,
                Level::Warn => warns += 1,
                _ => {}
            }
            print(&item);
        }
    };
    collect(&settings, args.offline, &mut emit).await;

    eprintln!();
    if fails > 0 {
        bail!(tf!(
            "check failed: {fails} failure(s), {warns} warning(s)",
            "检查未通过：{fails} 项失败，{warns} 项警告"
        ));
    }
    if warns > 0 {
        style::warn(&tf!(
            "check passed with {warns} warning(s)",
            "检查通过，但有 {warns} 项警告"
        ));
    } else {
        style::ok(t!("all checks passed", "检查全部通过"));
    }
    Ok(())
}

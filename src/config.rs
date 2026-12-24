//! targets 解析校验、ConfigMap 热加载、心跳文件加载。T01 实现。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use k8s_openapi::api::core::v1::ConfigMap;
use kube::Api;
use kube::runtime::WatchStreamExt;
use kube::runtime::watcher::{self, Event};
use serde::Deserialize;
use tokio::sync::watch;

use crate::model::{
    ConfigError, DEFAULT_DOWN_AFTER, DEFAULT_INTERVAL, DEFAULT_TIMEOUT, GatusSettings, Heartbeats,
    MIN_INTERVAL, MetricsEndpoint, ProbeKind, ProbeMode, ProbeSpec, ScaledToZero, Scheme,
    SecretString, ServiceRef, SinkKind, Target,
};
use crate::{t, tf};

/// ConfigMap 里存放 targets 的 data key。
pub const TARGETS_KEY: &str = "targets.yaml";

// ---------------------------------------------------------------------------
// targets 解析
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFile {
    targets: Vec<RawTarget>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTarget {
    service: String,
    probe: Option<RawProbe>,
    #[serde(default, with = "humantime_serde")]
    down_after: Option<Duration>,
    scaled_to_zero: Option<ScaledToZero>,
    #[serde(default)]
    sinks: Vec<SinkKind>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum RawProbeType {
    Http,
    Tcp,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawProbe {
    #[serde(rename = "type")]
    kind: RawProbeType,
    /// 用 u32 接收，便于对 0 和超范围给出明确的错误信息。
    port: u32,
    path: Option<String>,
    scheme: Option<Scheme>,
    #[serde(default, with = "humantime_serde")]
    interval: Option<Duration>,
    #[serde(default, with = "humantime_serde")]
    timeout: Option<Duration>,
    mode: Option<ProbeMode>,
}

/// 解析并校验 `targets.yaml`。错误信息带 `targets[i] (ns/name)` 前缀。
pub fn parse_targets(yaml: &str) -> Result<Vec<Target>, ConfigError> {
    let raw: RawFile =
        serde_yaml_ng::from_str(yaml).map_err(|e| ConfigError::Parse(e.to_string()))?;

    let mut seen: HashMap<ServiceRef, usize> = HashMap::new();
    let mut out = Vec::with_capacity(raw.targets.len());
    for (i, t) in raw.targets.into_iter().enumerate() {
        let service: ServiceRef = t
            .service
            .parse()
            .map_err(|e| ConfigError::Invalid(format!("targets[{i}]: {e}")))?;
        let bad = |msg: String| ConfigError::Invalid(format!("targets[{i}] ({service}): {msg}"));

        if let Some(first) = seen.insert(service.clone(), i) {
            return Err(bad(tf!(
                "duplicate service, already listed in targets[{first}]",
                "service 重复，已在 targets[{first}] 出现"
            )));
        }
        let mut target =
            build_target(service.clone(), t.probe, t.down_after, t.sinks).map_err(bad)?;
        target.scaled_to_zero = t.scaled_to_zero.unwrap_or_default();
        out.push(target);
    }
    Ok(out)
}

/// 校验单个 target 的字段，错误返回不含前缀的原因。
fn build_target(
    service: ServiceRef,
    probe: Option<RawProbe>,
    down_after: Option<Duration>,
    sinks: Vec<SinkKind>,
) -> Result<Target, String> {
    let probe = probe.map(build_probe).transpose()?;

    if sinks.is_empty() {
        return Err(t!("at least 1 sink is required", "sinks 至少需要 1 个").to_owned());
    }
    let mut seen = HashSet::new();
    let sinks: Vec<SinkKind> = sinks.into_iter().filter(|s| seen.insert(*s)).collect();

    Ok(Target {
        service,
        probe,
        down_after: down_after.unwrap_or(DEFAULT_DOWN_AFTER),
        scaled_to_zero: ScaledToZero::default(),
        sinks,
    })
}

fn build_probe(p: RawProbe) -> Result<ProbeSpec, String> {
    let port = u16::try_from(p.port)
        .ok()
        .filter(|p| *p != 0)
        .ok_or_else(|| {
            tf!(
                "probe.port {} must be between 1 and 65535",
                "probe.port {} 必须在 1–65535 之间",
                p.port
            )
        })?;

    let kind = match p.kind {
        RawProbeType::Http => {
            let path = p.path.unwrap_or_else(|| "/".to_owned());
            if !path.starts_with('/') {
                return Err(tf!(
                    "probe.path `{path}` must start with `/`",
                    "probe.path `{path}` 必须以 `/` 开头"
                ));
            }
            ProbeKind::Http {
                port,
                path,
                scheme: p.scheme.unwrap_or_default(),
            }
        }
        RawProbeType::Tcp => {
            if p.path.is_some() {
                return Err(t!(
                    "probe.path is not supported for tcp probes",
                    "tcp 探测不支持 probe.path"
                )
                .to_owned());
            }
            if p.scheme.is_some() {
                return Err(t!(
                    "probe.scheme is not supported for tcp probes",
                    "tcp 探测不支持 probe.scheme"
                )
                .to_owned());
            }
            ProbeKind::Tcp { port }
        }
    };

    let interval = p.interval.unwrap_or(DEFAULT_INTERVAL);
    if interval < MIN_INTERVAL {
        return Err(tf!(
            "interval {} must not be less than {}",
            "interval {} 不得小于 {}",
            humantime::format_duration(interval),
            humantime::format_duration(MIN_INTERVAL)
        ));
    }
    let timeout = p.timeout.unwrap_or(DEFAULT_TIMEOUT);
    if timeout.is_zero() {
        return Err(t!("timeout must be greater than 0", "timeout 必须大于 0").to_owned());
    }
    if timeout >= interval {
        return Err(tf!(
            "timeout {} must be less than interval {}",
            "timeout {} 必须小于 interval {}",
            humantime::format_duration(timeout),
            humantime::format_duration(interval)
        ));
    }

    Ok(ProbeSpec {
        kind,
        mode: p.mode.unwrap_or_default(),
        interval,
        timeout,
    })
}

/// 从文件内容里取出 targets 正文：既接受 ConfigMap 清单，也接受纯 targets.yaml。
pub fn extract_targets_yaml(text: &str) -> Result<String, String> {
    let value: serde_yaml_ng::Value = serde_yaml_ng::from_str(text)
        .map_err(|e| tf!("not valid YAML: {e}", "不是合法的 YAML: {e}"))?;
    match value.get("data").and_then(|d| d.get(TARGETS_KEY)) {
        Some(inner) => inner.as_str().map(str::to_owned).ok_or_else(|| {
            tf!(
                "data.\"{TARGETS_KEY}\" is not a string",
                "data.\"{TARGETS_KEY}\" 不是字符串"
            )
        }),
        None => Ok(text.to_owned()),
    }
}

/// 读取并解析本地 targets 文件（ConfigMap 清单或纯 targets.yaml，即 `discover` 的输出）。
pub fn load_targets_file(path: &Path) -> Result<Vec<Target>, ConfigError> {
    let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Io {
        path: path.display().to_string(),
        source,
    })?;
    let inner = extract_targets_yaml(&text).map_err(ConfigError::Parse)?;
    parse_targets(&inner)
}

// ---------------------------------------------------------------------------
// 心跳文件
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawHeartbeatsFile {
    #[serde(default)]
    heartbeats: HashMap<String, HashMap<SinkKind, String>>,
    metrics: Option<RawMetrics>,
    gatus: Option<RawGatus>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawGatus {
    token: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMetrics {
    betterstack: Option<RawMetricsEndpoint>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMetricsEndpoint {
    host: String,
    token: String,
}

/// 读取并解析心跳文件。错误信息不含文件内容（serde 的类型错误会回显原值，可能是 URL/token）。
pub fn load_heartbeats(path: &Path) -> Result<Heartbeats, ConfigError> {
    let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Io {
        path: path.display().to_string(),
        source,
    })?;
    parse_heartbeats(&text)
}

/// `load_heartbeats` 的纯文本版本。
pub fn parse_heartbeats(yaml: &str) -> Result<Heartbeats, ConfigError> {
    let raw: RawHeartbeatsFile = serde_yaml_ng::from_str(yaml).map_err(|e| {
        // 不使用 e 的文本：可能回显密钥原文，只保留位置。
        let loc = e
            .location()
            .map(|l| {
                tf!(
                    " (line {}, column {})",
                    "（第 {} 行，第 {} 列）",
                    l.line(),
                    l.column()
                )
            })
            .unwrap_or_default();
        ConfigError::Parse(tf!(
            "invalid heartbeats file{loc}; content is not shown for security",
            "心跳文件格式错误{loc}；出于安全不回显内容"
        ))
    })?;

    let mut urls: HashMap<ServiceRef, HashMap<SinkKind, SecretString>> = HashMap::new();
    for (key, sinks) in raw.heartbeats {
        let service: ServiceRef = key
            .parse()
            .map_err(|e| ConfigError::Invalid(format!("heartbeats: {e}")))?;
        let mut m = HashMap::new();
        for (sink, url) in sinks {
            if url.trim().is_empty() {
                return Err(ConfigError::Invalid(tf!(
                    "heartbeats[{service}].{}: URL must not be empty",
                    "heartbeats[{service}].{}: URL 不能为空",
                    sink.as_str()
                )));
            }
            m.insert(sink, SecretString::new(url.trim()));
        }
        urls.insert(service, m);
    }

    let metrics = match raw.metrics.and_then(|m| m.betterstack) {
        Some(m) => {
            if m.host.trim().is_empty() || m.token.trim().is_empty() {
                return Err(ConfigError::Invalid(
                    t!(
                        "metrics.betterstack: host and token must not be empty",
                        "metrics.betterstack: host 和 token 不能为空"
                    )
                    .to_owned(),
                ));
            }
            Some(MetricsEndpoint {
                // 块标量（`|`）会带上尾部换行，进了 Authorization 头就是非法值。
                host: m.host.trim().to_owned(),
                token: SecretString::new(m.token.trim()),
            })
        }
        None => None,
    };

    let gatus = match raw.gatus {
        Some(g) => {
            if g.token.trim().is_empty() {
                return Err(ConfigError::Invalid(
                    t!("gatus: token must not be empty", "gatus: token 不能为空").to_owned(),
                ));
            }
            Some(GatusSettings {
                token: SecretString::new(g.token.trim()),
            })
        }
        None => None,
    };

    Ok(Heartbeats {
        urls,
        metrics,
        gatus,
    })
}

/// 把心跳配置渲染回文件。键按字典序输出，保证重复写入结果稳定。
///
/// 这是面板改 URL 时用的：整份文件重写，原文件里的注释不会保留。
pub fn render_heartbeats(hb: &Heartbeats) -> String {
    use std::collections::BTreeMap;

    #[derive(serde::Serialize)]
    struct Endpoint<'a> {
        host: &'a str,
        token: &'a str,
    }
    #[derive(serde::Serialize)]
    struct Metrics<'a> {
        betterstack: Endpoint<'a>,
    }
    #[derive(serde::Serialize)]
    struct Gatus<'a> {
        token: &'a str,
    }
    #[derive(serde::Serialize)]
    struct File<'a> {
        heartbeats: BTreeMap<String, BTreeMap<&'static str, &'a str>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        metrics: Option<Metrics<'a>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        gatus: Option<Gatus<'a>>,
    }

    let file = File {
        heartbeats: hb
            .urls
            .iter()
            .filter(|(_, sinks)| !sinks.is_empty())
            .map(|(service, sinks)| {
                let sinks = sinks
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.expose()))
                    .collect();
                (service.to_string(), sinks)
            })
            .collect(),
        metrics: hb.metrics.as_ref().map(|m| Metrics {
            betterstack: Endpoint {
                host: &m.host,
                token: m.token.expose(),
            },
        }),
        gatus: hb.gatus.as_ref().map(|g| Gatus {
            token: g.token.expose(),
        }),
    };
    let body = serde_yaml_ng::to_string(&file).unwrap_or_else(|_| "heartbeats: {}\n".to_owned());
    format!(
        "{}\n{body}",
        t!(
            "# Heartbeat URL for each target. Keys are namespace/service and must match targets.",
            "# 每个 target 的心跳 URL。键是 命名空间/服务名，必须与 targets 一致。"
        )
    )
}

// ---------------------------------------------------------------------------
// 热加载
// ---------------------------------------------------------------------------

/// 一段 YAML 文本对当前配置的处理决定。
#[derive(Debug)]
pub enum ReloadDecision {
    /// 解析校验通过且与当前不同，应发布。
    Update(Vec<Target>),
    /// 解析校验通过，但与当前相同，无需发布。
    Unchanged,
    /// 校验失败，保留当前配置。
    Reject(ConfigError),
}

/// 纯函数：给定当前配置和新 YAML 文本，决定是否更新。不依赖 kube。
pub fn decide_reload(current: &[Target], yaml: &str) -> ReloadDecision {
    match parse_targets(yaml) {
        Ok(new) if new == current => ReloadDecision::Unchanged,
        Ok(new) => ReloadDecision::Update(new),
        Err(e) => ReloadDecision::Reject(e),
    }
}

/// 把一段 YAML 文本应用到 watch 通道：通过校验且有变化才发布。
/// 返回 `Ok(true)` 表示已发布新值；失败时记 error 日志、保留旧值并返回错误。
pub fn apply_targets_yaml(
    tx: &watch::Sender<Arc<Vec<Target>>>,
    yaml: &str,
) -> Result<bool, ConfigError> {
    // 先算出决定并释放读锁，再 send_replace（否则同线程持读锁取写锁会死锁）。
    let decision = decide_reload(&tx.borrow(), yaml);
    match decision {
        ReloadDecision::Update(new) => {
            tracing::info!(
                count = new.len(),
                "{}",
                t!("targets updated", "targets 配置已更新")
            );
            // send_replace：没有接收者时也要保存新值。
            tx.send_replace(Arc::new(new));
            Ok(true)
        }
        ReloadDecision::Unchanged => Ok(false),
        ReloadDecision::Reject(e) => {
            tracing::error!(
                error = %e,
                "{}",
                t!(
                    "targets failed validation, keeping the last valid config",
                    "targets 配置校验失败，保留上一份有效配置"
                )
            );
            Err(e)
        }
    }
}

/// 处理一个 ConfigMap 对象：取出 `targets.yaml` 并应用。
fn apply_config_map(tx: &watch::Sender<Arc<Vec<Target>>>, cm: &ConfigMap) {
    match cm.data.as_ref().and_then(|d| d.get(TARGETS_KEY)) {
        Some(yaml) => {
            // 错误已在 apply_targets_yaml 内记录。
            let _ = apply_targets_yaml(tx, yaml);
        }
        None => {
            tracing::error!(
                key = TARGETS_KEY,
                "{}",
                t!(
                    "ConfigMap has no targets key, keeping the last valid config",
                    "ConfigMap 缺少 targets 键，保留上一份有效配置"
                )
            );
        }
    }
}

/// watch 指定 ConfigMap；只有解析校验通过的配置才会发布。初值为空列表。
pub fn spawn_config_watch(
    client: kube::Client,
    namespace: &str,
    name: &str,
) -> watch::Receiver<Arc<Vec<Target>>> {
    let (tx, rx) = watch::channel(Arc::new(Vec::new()));
    let api: Api<ConfigMap> = Api::namespaced(client, namespace);
    let cfg = watcher::Config::default().fields(&format!("metadata.name={name}"));
    let name = name.to_owned();

    tokio::spawn(async move {
        let mut stream = std::pin::pin!(watcher::watcher(api, cfg).default_backoff());
        while let Some(ev) = stream.next().await {
            match ev {
                Ok(Event::Apply(cm)) | Ok(Event::InitApply(cm)) => apply_config_map(&tx, &cm),
                Ok(Event::Delete(_)) => {
                    tracing::warn!(
                        configmap = %name,
                        "{}",
                        t!(
                            "ConfigMap was deleted, keeping the last valid config",
                            "ConfigMap 已被删除，保留上一份有效配置"
                        )
                    );
                }
                Ok(Event::Init) | Ok(Event::InitDone) => {}
                Err(e) => {
                    tracing::warn!(
                        configmap = %name,
                        error = %e,
                        "{}",
                        t!(
                            "ConfigMap watch failed, backing off",
                            "ConfigMap watch 出错，退避重试"
                        )
                    );
                }
            }
            if tx.is_closed() {
                break;
            }
        }
    });
    rx
}

/// 本地 targets 文件的检查周期。
pub const TARGETS_FILE_RELOAD_INTERVAL: Duration = Duration::from_secs(10);

/// 宿主机模式：从本地文件读 targets，按 mtime 每 10s 检查一次并热加载。
///
/// 语义与 [`spawn_config_watch`] 一致：初值为空列表，只有解析校验通过的配置才会发布，
/// 文件缺失或无效时保留上一份有效配置并持续重试。必须在 tokio 运行时内调用。
pub fn spawn_targets_file_watch(path: PathBuf) -> watch::Receiver<Arc<Vec<Target>>> {
    let (tx, rx) = watch::channel(Arc::new(Vec::new()));
    // mtime 之外也比大小：两次写入落在同一个时间戳刻度里时 mtime 不变，只看它会漏掉改动。
    let mtime = |p: &Path| {
        std::fs::metadata(p)
            .and_then(|m| Ok((m.modified()?, m.len())))
            .ok()
    };

    // 首次加载同步完成，调用方拿到 rx 时已经是文件里的内容。
    let mut seen = mtime(&path);
    let mut healthy = apply_targets_file(&tx, &path);

    tokio::spawn(async move {
        let mut tick = tokio::time::interval(TARGETS_FILE_RELOAD_INTERVAL);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        tick.tick().await;
        loop {
            tick.tick().await;
            if tx.is_closed() {
                break;
            }
            let now = mtime(&path);
            // 上次失败时不看 mtime，继续重试到文件有效为止。
            if healthy && now == seen {
                continue;
            }
            seen = now;
            healthy = apply_targets_file(&tx, &path);
        }
    });
    rx
}

/// 读文件并应用到通道。返回是否读取并校验成功（错误已记日志）。
fn apply_targets_file(tx: &watch::Sender<Arc<Vec<Target>>>, path: &Path) -> bool {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => {
            tracing::error!(
                path = %path.display(),
                error = %e,
                "{}",
                t!(
                    "cannot read targets file, keeping the last valid config",
                    "读取 targets 文件失败，保留上一份有效配置"
                )
            );
            return false;
        }
    };
    match extract_targets_yaml(&text) {
        Ok(inner) => apply_targets_yaml(tx, &inner).is_ok(),
        Err(e) => {
            tracing::error!(
                path = %path.display(),
                error = %e,
                "{}",
                t!(
                    "invalid targets file, keeping the last valid config",
                    "targets 文件格式错误，保留上一份有效配置"
                )
            );
            false
        }
    }
}

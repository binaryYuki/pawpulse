//! 面板的 JSON 接口。字段含义以 `web/src/api/types.ts` 为准，两边要一起改。

use crate::{t, tf};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use axum::http::header::{self, HeaderMap, HeaderValue};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};

use super::{AppState, Cluster, SESSION_COOKIE, auth, session_cookie};
use crate::cli::check::{self, Emit, Level};
use crate::cli::discover::{build_targets, render_targets, rows};
use crate::cli::home::{probe_spec_text, probe_text};
use crate::cli::service::{self, DaemonStatus};
use crate::cli::target::plan_scaled_to_zero;
use crate::cli::tunnel;
use crate::cli::upgrade;
use crate::config::{
    extract_targets_yaml, load_heartbeats, load_targets_file, parse_heartbeats, parse_targets,
    render_heartbeats,
};
use crate::host::{PANEL_UNIT, Settings, TUNNEL_UNIT, UNIT_NAME};
use crate::model::{
    ConfigError, Heartbeats, ScaledToZero, SecretString, ServiceRef, SinkKind, Snapshot, Target,
};
use crate::state::availability_from;

const ALL_SINKS: [SinkKind; 3] = [SinkKind::Betterstack, SinkKind::Pulsetic, SinkKind::Gatus];
const MAX_URL_LEN: usize = 2048;
const MAX_LOG_LINES: u32 = 1000;

// ---------------------------------------------------------------------------
// 错误
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }

    fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }

    fn internal(message: impl Into<String>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, message)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(serde_json::json!({ "error": self.message })),
        )
            .into_response()
    }
}

pub(super) type ApiResult<T> = Result<T, ApiError>;

/// 在阻塞线程池里执行（systemctl、journalctl 这类）。
pub(super) async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> ApiResult<T> {
    tokio::task::spawn_blocking(f).await.map_err(|_| {
        ApiError::internal(t!("background task ended unexpectedly", "后台任务异常结束"))
    })
}

// ---------------------------------------------------------------------------
// 登录
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct LoginBody {
    token: String,
}

fn cookie(value: &str, max_age: u64, secure: bool) -> HeaderValue {
    let secure = if secure { "; Secure" } else { "" };
    let text = format!(
        "{SESSION_COOKIE}={value}; Path=/; HttpOnly; SameSite=Strict; Max-Age={max_age}{secure}"
    );
    HeaderValue::from_str(&text).unwrap_or_else(|_| HeaderValue::from_static(""))
}

/// 经过 tunnel 时浏览器看到的是 https，cookie 要带 Secure；本机直连（SSH 转发）是 http，带了反而存不下。
fn via_https(headers: &HeaderMap) -> bool {
    headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("https"))
}

/// 当前界面语言。登录页在有会话之前就要用它，所以放行（见 `guard`）；只暴露 `en` 或 `cn`。
pub async fn lang() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "lang": crate::i18n::lang().as_str() }))
}

pub async fn login(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<LoginBody>,
) -> ApiResult<Response> {
    let now = Instant::now();
    if !state.throttle.allowed(now) {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            t!(
                "too many attempts, try again in a minute",
                "尝试次数过多，请一分钟后再试"
            ),
        ));
    }
    let token = body.token.trim().to_owned();
    let path = state.login_file.clone();
    let ok = blocking(move || auth::consume_login_token(&path, &token, auth::unix_now())).await?;
    if !ok {
        state.throttle.record_failure(now);
        tracing::warn!(
            "{}",
            t!(
                "panel login failed: token is invalid, already used, or expired",
                "面板登录失败：token 无效、已用过或已过期"
            )
        );
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            t!(
                "the login link is invalid, already used, or expired. Run sudo pawpulse tunnel token on the server to generate a new one",
                "登录链接无效、已经用过或已过期。请在服务器上运行 sudo pawpulse tunnel token 重新生成"
            ),
        ));
    }
    let session = state
        .sessions
        .create(now)
        .map_err(|e| ApiError::internal(e.to_string()))?;
    tracing::info!(
        "{}",
        t!(
            "panel login succeeded, new session created",
            "面板登录成功，已建立新会话"
        )
    );
    let cookie = cookie(&session, auth::SESSION_TTL.as_secs(), via_https(&headers));
    Ok((StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response())
}

pub async fn logout(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Some(token) = session_cookie(&headers) {
        state.sessions.revoke(token);
    }
    let cleared = cookie("", 0, via_https(&headers));
    (StatusCode::NO_CONTENT, [(header::SET_COOKIE, cleared)]).into_response()
}

pub async fn session() -> StatusCode {
    StatusCode::NO_CONTENT
}

// ---------------------------------------------------------------------------
// 共用
// ---------------------------------------------------------------------------

#[derive(Serialize)]
pub struct UnitView {
    state: &'static str,
    detail: Option<String>,
}

impl From<DaemonStatus> for UnitView {
    fn from(status: DaemonStatus) -> Self {
        let (state, detail) = match status {
            DaemonStatus::Active { since } => ("active", since),
            DaemonStatus::Inactive(s) => ("inactive", Some(s)),
            DaemonStatus::Failed => ("failed", None),
            DaemonStatus::NotInstalled => ("not_installed", None),
            DaemonStatus::Unsupported => ("unsupported", None),
        };
        Self { state, detail }
    }
}

#[derive(Serialize)]
pub struct ClusterView {
    state: &'static str,
    error: Option<String>,
}

/// 集群连接状态，以及（同步完成时）某一份快照。
pub(super) fn cluster_view(
    cluster: &Cluster,
    pick: impl Fn(&Cluster) -> Option<Snapshot>,
) -> (ClusterView, Option<Snapshot>) {
    let view = |state, error| ClusterView { state, error };
    match cluster {
        Cluster::Connecting => (view("connecting", None), None),
        Cluster::Failed(e) => (view("failed", Some(e.clone())), None),
        Cluster::Ready { .. } => match pick(cluster) {
            Some(s) => (view("synced", None), Some(s)),
            // 已连上但首次 list 还没完成。
            None => (view("connecting", None), None),
        },
    }
}

pub(super) fn local_snapshot(cluster: &Cluster) -> Option<Snapshot> {
    match cluster {
        Cluster::Ready { local, .. } => local.borrow().clone(),
        _ => None,
    }
}

pub(super) fn full_snapshot(cluster: &Cluster) -> Option<Snapshot> {
    match cluster {
        Cluster::Ready { all, .. } => all.borrow().clone(),
        _ => None,
    }
}

fn configmap_mode() -> &'static str {
    t!(
        "the daemon takes its targets from a ConfigMap; the panel can only manage a local targets file",
        "守护进程的 targets 来自 ConfigMap，面板只能管理本地的 targets 文件"
    )
}

pub(super) fn load_targets(settings: &Settings) -> Result<Vec<Target>, String> {
    match &settings.targets_file {
        Some(path) => load_targets_file(path).map_err(|e| e.to_string()),
        None => Err(configmap_mode().into()),
    }
}

/// 文件不存在算空配置：首次使用时还没有人写过它。
pub(super) fn absent_as_default<T: Default>(result: Result<T, ConfigError>) -> Result<T, String> {
    match result {
        Err(ConfigError::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
            Ok(T::default())
        }
        other => other.map_err(|e| e.to_string()),
    }
}

// ---------------------------------------------------------------------------
// 总览
// ---------------------------------------------------------------------------

#[derive(Serialize)]
pub struct SinkStatus {
    sink: SinkKind,
    configured: bool,
}

#[derive(Serialize)]
pub struct TargetView {
    service: String,
    probe: Option<String>,
    down_after_secs: u64,
    /// 缩到 0 时上报正常（up）还是异常（down）。
    scaled_to_zero: ScaledToZero,
    sinks: Vec<SinkStatus>,
    found: Option<bool>,
    ready: Option<u32>,
    pods: Option<u32>,
    /// 全集群的后端 Pod 数；0 即已缩到 0。未同步或 Service 不存在时为 null。
    cluster_pods: Option<u32>,
    /// 负责伸缩它的 KEDA `ScaledObject` 名；不由 KEDA 伸缩（或没检测到 KEDA）时为 null。
    keda: Option<String>,
    /// 由 KEDA 伸缩、但按 KEDA 的状态此刻不该没有 Pod 时的原因。
    zero_fault: Option<String>,
}

#[derive(Serialize)]
pub struct TunnelView {
    mode: Option<&'static str>,
    state: &'static str,
    url: Option<String>,
}

#[derive(Serialize)]
pub struct Overview {
    version: &'static str,
    cluster: Option<String>,
    node_name: Option<String>,
    kubeconfig: Option<String>,
    targets_source: String,
    heartbeats_file: String,
    daemon: UnitView,
    cluster_state: ClusterView,
    targets_error: Option<String>,
    heartbeats_error: Option<String>,
    targets: Vec<TargetView>,
    tunnel: TunnelView,
}

pub async fn overview(State(state): State<Arc<AppState>>) -> ApiResult<Json<Overview>> {
    let settings = state.settings();
    let cluster = state.cluster();
    let (cluster_state, local) = cluster_view(&cluster, local_snapshot);
    let all = full_snapshot(&cluster);
    let targets = load_targets(&settings);
    let heartbeats = absent_as_default(load_heartbeats(&settings.heartbeats_file));
    let (daemon, tunnel) = blocking(|| (service::unit_status(UNIT_NAME), tunnel::info())).await?;

    let hb = heartbeats.as_ref().ok();
    let views = targets
        .as_deref()
        .unwrap_or_default()
        .iter()
        .map(|t| {
            let availability = local
                .as_ref()
                .map(|s| s.get(&t.service).map(availability_from).unwrap_or_default());
            let keda = all
                .as_ref()
                .and_then(|s| s.get(&t.service))
                .and_then(|v| v.keda.clone());
            TargetView {
                keda: keda.as_ref().map(|k| k.scaled_object.clone()),
                zero_fault: keda.and_then(|k| k.zero_fault),
                service: t.service.to_string(),
                probe: t.probe.as_ref().map(|_| probe_text(t)),
                down_after_secs: t.down_after.as_secs(),
                scaled_to_zero: t.scaled_to_zero,
                cluster_pods: all
                    .as_ref()
                    .and_then(|s| s.get(&t.service))
                    .map(|v| u32::try_from(v.total_pods).unwrap_or(u32::MAX)),
                sinks: t
                    .sinks
                    .iter()
                    .map(|sink| SinkStatus {
                        sink: *sink,
                        configured: hb.is_some_and(|hb| hb.url(&t.service, *sink).is_some()),
                    })
                    .collect(),
                found: all.as_ref().map(|s| s.contains_key(&t.service)),
                ready: availability.as_ref().map(|a| a.ready),
                pods: availability.as_ref().map(|a| a.desired),
            }
        })
        .collect();

    Ok(Json(Overview {
        version: env!("CARGO_PKG_VERSION"),
        cluster: settings.cluster.clone(),
        node_name: settings.node_name.clone(),
        kubeconfig: settings
            .kubeconfig
            .as_ref()
            .map(|p| p.display().to_string()),
        targets_source: settings.targets_source(),
        heartbeats_file: settings.heartbeats_file.display().to_string(),
        daemon: daemon.into(),
        cluster_state,
        targets_error: targets.err(),
        heartbeats_error: heartbeats.err(),
        targets: views,
        tunnel: TunnelView {
            mode: tunnel.config.as_ref().map(|c| c.mode.as_str()),
            state: UnitView::from(tunnel.tunnel).state,
            url: tunnel.url,
        },
    }))
}

// ---------------------------------------------------------------------------
// 选择服务
// ---------------------------------------------------------------------------

#[derive(Serialize)]
pub struct PortView {
    port: u16,
    target_port: u16,
}

#[derive(Serialize)]
pub struct ServiceItem {
    service: String,
    ports: Vec<PortView>,
    pods: usize,
    workload: String,
    probe: Option<String>,
    missing_readiness_probe: bool,
    selected: bool,
}

#[derive(Serialize)]
pub struct Services {
    cluster_state: ClusterView,
    items: Vec<ServiceItem>,
}

pub async fn services(State(state): State<Arc<AppState>>) -> Json<Services> {
    let settings = state.settings();
    let (cluster_state, snapshot) = cluster_view(&state.cluster(), full_snapshot);
    let selected: HashSet<ServiceRef> = load_targets(&settings)
        .unwrap_or_default()
        .into_iter()
        .map(|t| t.service)
        .collect();
    let items = snapshot
        .map(|s| rows(&s))
        .unwrap_or_default()
        .into_iter()
        .map(|row| ServiceItem {
            selected: selected.contains(&row.service),
            service: row.service.to_string(),
            ports: row
                .ports
                .iter()
                .map(|p| PortView {
                    port: p.port,
                    target_port: p.target_port,
                })
                .collect(),
            pods: row.pods,
            workload: row.workload,
            probe: row.probe.as_ref().map(probe_spec_text),
            missing_readiness_probe: row.missing_readiness_probe,
        })
        .collect();
    Json(Services {
        cluster_state,
        items,
    })
}

#[derive(Deserialize)]
pub struct TargetsBody {
    services: Vec<String>,
    sinks: Vec<SinkKind>,
}

/// 由选中的服务生成 targets 文件内容。纯函数：已有条目原样保留，生成后回读自检。
pub fn plan_targets(
    snapshot: &HashMap<ServiceRef, crate::model::ServiceView>,
    services: &[String],
    sinks: &[SinkKind],
    existing: &[Target],
) -> Result<(String, usize), String> {
    if sinks.is_empty() {
        return Err(t!(
            "select at least one sink (betterstack / pulsetic / gatus)",
            "至少选择一个上报目标（betterstack / pulsetic / gatus）"
        )
        .into());
    }
    let selected = services
        .iter()
        .map(|s| s.parse::<ServiceRef>().map_err(|e| e.to_string()))
        .collect::<Result<Vec<_>, _>>()?;
    let targets = build_targets(snapshot, &selected, existing, sinks)?;
    let text = render_targets(&targets);
    let reparsed = extract_targets_yaml(&text)
        .and_then(|inner| parse_targets(&inner).map_err(|e| e.to_string()))
        .map_err(|e| tf!("self-check failed: {e}", "自检失败：{e}"))?;
    if reparsed != targets {
        return Err(t!("self-check failed: the generated targets do not match what was intended after re-reading", "自检失败：生成的 targets 回读后与预期不一致").into());
    }
    Ok((text, targets.len()))
}

pub async fn put_targets(
    State(state): State<Arc<AppState>>,
    Json(body): Json<TargetsBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let settings = state.settings();
    let Some(path) = settings.targets_file.clone() else {
        return Err(ApiError::bad_request(configmap_mode()));
    };
    let Some(snapshot) = full_snapshot(&state.cluster()) else {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            t!(
                "the cluster has not finished syncing, save again in a moment",
                "集群还没有同步完成，稍后再保存"
            ),
        ));
    };
    // 现有文件坏了就不覆盖：里面可能有手写的探测配置，交给人在服务器上处理。
    let existing = absent_as_default(load_targets_file(&path)).map_err(|e| {
        ApiError::bad_request(tf!(
            "the existing {} is invalid, fix it on the server first: {e}",
            "现有的 {} 无效，请先在服务器上修复：{e}",
            path.display()
        ))
    })?;
    let (text, count) = plan_targets(&snapshot, &body.services, &body.sinks, &existing)
        .map_err(ApiError::bad_request)?;
    blocking(move || service::write_file(&path, &text, 0o644))
        .await?
        .map_err(|e| ApiError::internal(e.to_string()))?;
    tracing::info!(
        count,
        "{}",
        t!("targets updated from the panel", "面板更新了 targets")
    );
    Ok(Json(serde_json::json!({ "count": count })))
}

#[derive(Deserialize)]
pub struct ScaledToZeroBody {
    service: String,
    scaled_to_zero: ScaledToZero,
}

/// 设置一个已纳管服务缩到 0 时上报正常还是异常。
pub async fn put_scaled_to_zero(
    State(state): State<Arc<AppState>>,
    Json(body): Json<ScaledToZeroBody>,
) -> ApiResult<StatusCode> {
    let Some(path) = state.settings().targets_file else {
        return Err(ApiError::bad_request(configmap_mode()));
    };
    let service: ServiceRef = body
        .service
        .parse()
        .map_err(|e: crate::model::ServiceRefParseError| ApiError::bad_request(e.to_string()))?;
    let policy = body.scaled_to_zero;
    let target = service.clone();
    let changed = blocking(move || -> Result<bool, ApiError> {
        let text = std::fs::read_to_string(&path).map_err(|e| {
            ApiError::bad_request(tf!(
                "failed to read {}: {e}",
                "读取 {} 失败：{e}",
                path.display()
            ))
        })?;
        match plan_scaled_to_zero(&text, &target, policy).map_err(ApiError::bad_request)? {
            None => Ok(false),
            Some(new) => service::write_file(&path, &new, 0o644)
                .map(|()| true)
                .map_err(|e| ApiError::internal(e.to_string())),
        }
    })
    .await??;
    if changed {
        tracing::info!(%service, scaled_to_zero = policy.as_str(), "{}", t!("scaled-to-zero policy changed from the panel", "面板修改了缩到 0 时的上报策略"));
    }
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------
// 心跳 URL
// ---------------------------------------------------------------------------

/// 打码：只留主机名和末尾 4 个字符，够人认出是哪一条，又不足以拿去上报。
pub fn mask_url(url: &str) -> String {
    let host = reqwest::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_else(|| "?".to_owned());
    let tail: String = {
        let chars: Vec<char> = url.chars().collect();
        chars[chars.len().saturating_sub(4)..].iter().collect()
    };
    format!("{host}/…{tail}")
}

#[derive(Serialize)]
pub struct HeartbeatSink {
    sink: SinkKind,
    required: bool,
    configured: bool,
    masked: Option<String>,
}

#[derive(Serialize)]
pub struct HeartbeatItem {
    service: String,
    in_targets: bool,
    sinks: Vec<HeartbeatSink>,
}

#[derive(Serialize)]
pub struct MetricsView {
    configured: bool,
    host: Option<String>,
}

/// `gatus.token` 只在文件里改，面板只告诉有没有。
#[derive(Serialize)]
pub struct GatusView {
    configured: bool,
}

#[derive(Serialize)]
pub struct HeartbeatsView {
    error: Option<String>,
    items: Vec<HeartbeatItem>,
    metrics: MetricsView,
    gatus: GatusView,
}

pub async fn heartbeats(State(state): State<Arc<AppState>>) -> Json<HeartbeatsView> {
    let settings = state.settings();
    let targets = load_targets(&settings).unwrap_or_default();
    let loaded = absent_as_default(load_heartbeats(&settings.heartbeats_file));
    let empty = Heartbeats::default();
    let hb = loaded.as_ref().unwrap_or(&empty);

    // 每个服务要展示哪些 sink：targets 要求的，加上文件里已经有的。
    let mut wanted: BTreeMap<&ServiceRef, (bool, Vec<SinkKind>)> = BTreeMap::new();
    for t in &targets {
        wanted.insert(&t.service, (true, t.sinks.clone()));
    }
    for service in hb.urls.keys() {
        wanted.entry(service).or_insert((false, Vec::new()));
    }
    let mut items: Vec<HeartbeatItem> = wanted
        .into_iter()
        .map(|(service, (in_targets, required))| HeartbeatItem {
            service: service.to_string(),
            in_targets,
            sinks: ALL_SINKS
                .into_iter()
                .filter_map(|sink| {
                    let url = hb.url(service, sink);
                    let required = required.contains(&sink);
                    (required || url.is_some()).then(|| HeartbeatSink {
                        sink,
                        required,
                        configured: url.is_some(),
                        masked: url.map(|u| mask_url(u.expose())),
                    })
                })
                .collect(),
        })
        .collect();
    items.sort_by(|a, b| (!a.in_targets, &a.service).cmp(&(!b.in_targets, &b.service)));

    Json(HeartbeatsView {
        metrics: MetricsView {
            configured: hb.metrics.is_some(),
            host: hb.metrics.as_ref().map(|m| m.host.clone()),
        },
        gatus: GatusView {
            configured: hb.gatus.is_some(),
        },
        error: loaded.err(),
        items,
    })
}

#[derive(Deserialize)]
pub struct HeartbeatBody {
    service: String,
    sink: SinkKind,
    url: Option<String>,
}

/// 校验要保存的心跳 URL。
pub fn validate_heartbeat_url(url: &str) -> Result<String, String> {
    let url = url.trim();
    if url.len() > MAX_URL_LEN {
        return Err(t!("URL is too long", "URL 太长").into());
    }
    let parsed =
        reqwest::Url::parse(url).map_err(|_| t!("not a valid URL", "不是有效的 URL").to_owned())?;
    if !matches!(parsed.scheme(), "https" | "http") || parsed.host_str().is_none() {
        return Err(t!(
            "the heartbeat URL must start with https:// or http://",
            "心跳 URL 必须以 https:// 或 http:// 开头"
        )
        .into());
    }
    Ok(url.to_owned())
}

/// 改一条心跳 URL 后的新文件内容。纯函数；`url` 为 `None` 表示清除。
pub fn plan_heartbeat(
    mut hb: Heartbeats,
    service: &str,
    sink: SinkKind,
    url: Option<&str>,
) -> Result<String, String> {
    let service: ServiceRef = service
        .parse()
        .map_err(|e: crate::model::ServiceRefParseError| e.to_string())?;
    match url {
        Some(url) => {
            let url = validate_heartbeat_url(url)?;
            hb.urls
                .entry(service)
                .or_default()
                .insert(sink, SecretString::new(url));
        }
        None => {
            if let Some(sinks) = hb.urls.get_mut(&service) {
                sinks.remove(&sink);
            }
        }
    }
    hb.urls.retain(|_, sinks| !sinks.is_empty());
    let text = render_heartbeats(&hb);
    match parse_heartbeats(&text) {
        Ok(reparsed) if reparsed == hb => Ok(text),
        _ => Err(t!("self-check failed: the generated heartbeats file does not match what was intended after re-reading", "自检失败：生成的心跳文件回读后与预期不一致").into()),
    }
}

pub async fn put_heartbeat(
    State(state): State<Arc<AppState>>,
    Json(body): Json<HeartbeatBody>,
) -> ApiResult<StatusCode> {
    let path = state.settings().heartbeats_file;
    // 现有文件解析不了就不动它，否则会把别的条目一起冲掉。
    let current = absent_as_default(load_heartbeats(&path)).map_err(|e| {
        ApiError::bad_request(tf!(
            "the existing {} is invalid, fix it on the server first: {e}",
            "现有的 {} 无效，请先在服务器上修复：{e}",
            path.display()
        ))
    })?;
    let text = plan_heartbeat(current, &body.service, body.sink, body.url.as_deref())
        .map_err(ApiError::bad_request)?;
    let action = if body.url.is_some() {
        t!("set", "设置")
    } else {
        t!("cleared", "清除")
    };
    blocking(move || service::write_file(&path, &text, 0o600))
        .await?
        .map_err(|e| ApiError::internal(e.to_string()))?;
    tracing::info!(
        service = %body.service,
        sink = body.sink.as_str(),
        "{}",
        tf!(
            "heartbeat URL {action} from the panel",
            "面板{action}了心跳 URL"
        )
    );
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------
// 体检
// ---------------------------------------------------------------------------

#[derive(Serialize)]
pub struct CheckItem {
    level: &'static str,
    text: String,
}

#[derive(Serialize)]
pub struct CheckSection {
    title: String,
    items: Vec<CheckItem>,
}

#[derive(Serialize)]
pub struct CheckReport {
    failed: usize,
    sections: Vec<CheckSection>,
}

/// 把体检的输出流整理成分组报告。分组下的说明文字作为 info 条目。
pub fn build_report(events: Vec<Emit>) -> CheckReport {
    let mut sections: Vec<CheckSection> = Vec::new();
    let mut failed = 0;
    for event in events {
        let item = match event {
            Emit::Section(title) => {
                sections.push(CheckSection {
                    title: title.to_owned(),
                    items: Vec::new(),
                });
                continue;
            }
            Emit::Note(text) => CheckItem {
                level: "info",
                text,
            },
            Emit::Item(item) => CheckItem {
                level: match item.level {
                    Level::Ok => "ok",
                    Level::Info => "info",
                    Level::Warn => "warn",
                    Level::Fail => {
                        failed += 1;
                        "fail"
                    }
                },
                text: item.text,
            },
        };
        if let Some(section) = sections.last_mut() {
            section.items.push(item);
        }
    }
    CheckReport { failed, sections }
}

pub async fn check(State(state): State<Arc<AppState>>) -> Json<CheckReport> {
    let settings = state.settings();
    let mut events = Vec::new();
    check::collect(&settings, false, &mut |e| events.push(e)).await;
    Json(build_report(events))
}

// ---------------------------------------------------------------------------
// 守护进程与日志
// ---------------------------------------------------------------------------

pub async fn daemon_action(UrlPath(action): UrlPath<String>) -> ApiResult<StatusCode> {
    let verb = match action.as_str() {
        "start" => "start",
        "stop" => "stop",
        "restart" => "restart",
        _ => {
            return Err(ApiError::new(
                StatusCode::NOT_FOUND,
                t!("no such action", "没有这个操作"),
            ));
        }
    };
    blocking(move || service::systemctl_captured(&[verb, UNIT_NAME]))
        .await?
        .map_err(ApiError::internal)?;
    tracing::info!(
        action = verb,
        "{}",
        t!("daemon controlled from the panel", "面板操作了守护进程")
    );
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct LogsQuery {
    unit: Option<String>,
    lines: Option<u32>,
    /// 上一次返回的游标；给了就只取它之后的新日志。
    after: Option<String>,
}

#[derive(Serialize, Debug, PartialEq, Eq)]
pub struct LogsPage {
    lines: Vec<String>,
    /// 下次请求带上它。没有新日志时原样返回请求里的游标。
    cursor: Option<String>,
}

/// 拆开 `journalctl --show-cursor` 的输出：正文各行，以及末尾的 `-- cursor: …`。
pub fn parse_journal(output: &str, previous: Option<String>) -> LogsPage {
    let mut lines: Vec<String> = output.lines().map(str::to_owned).collect();
    let cursor = match lines.last().and_then(|l| l.strip_prefix("-- cursor: ")) {
        Some(c) => {
            let c = c.trim().to_owned();
            lines.pop();
            Some(c)
        }
        None => previous,
    };
    // journalctl 在没有任何条目时会打印 "-- No entries --"。
    lines.retain(|l| l != "-- No entries --");
    LogsPage { lines, cursor }
}

/// 日志用轮询而不是长连接（SSE）：Cloudflare 的临时地址（quick tunnel）不转发 SSE，
/// 轮询在两种 tunnel 模式和 SSH 转发下都一样能用，也不用为每个浏览器标签常驻一个 journalctl。
pub async fn logs(Query(query): Query<LogsQuery>) -> ApiResult<Json<LogsPage>> {
    let unit = match query.unit.as_deref().unwrap_or("daemon") {
        "daemon" => UNIT_NAME,
        "tunnel" => TUNNEL_UNIT,
        "panel" => PANEL_UNIT,
        "upgrade" => upgrade::UPGRADE_UNIT,
        _ => {
            return Err(ApiError::bad_request(t!(
                "unit must be daemon, tunnel, panel or upgrade",
                "unit 只能是 daemon、tunnel、panel 或 upgrade"
            )));
        }
    };
    let after = query.after.filter(|c| !c.is_empty());
    if after
        .as_ref()
        .is_some_and(|c| c.len() > 512 || c.starts_with('-'))
    {
        return Err(ApiError::bad_request(t!("invalid cursor", "游标无效")));
    }
    let mut command = tokio::process::Command::new("journalctl");
    command
        .args(["-u", unit, "-o", "short-iso", "--no-pager", "--show-cursor"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    match &after {
        Some(cursor) => command.arg(format!("--after-cursor={cursor}")),
        None => command.args([
            "-n",
            &query.lines.unwrap_or(200).min(MAX_LOG_LINES).to_string(),
        ]),
    };
    let output = tokio::time::timeout(Duration::from_secs(10), command.output())
        .await
        .map_err(|_| ApiError::internal(t!("timed out reading logs", "读取日志超时")))?
        .map_err(|e| {
            ApiError::new(
                StatusCode::NOT_IMPLEMENTED,
                tf!("cannot run journalctl: {e}", "无法执行 journalctl：{e}"),
            )
        })?;
    let mut page = parse_journal(&String::from_utf8_lossy(&output.stdout), after);
    // 一次轮询之间攒下的日志极多时只留最新的一段，游标仍指向末尾。
    let excess = page.lines.len().saturating_sub(MAX_LOG_LINES as usize);
    page.lines.drain(..excess);
    Ok(Json(page))
}

// ---------------------------------------------------------------------------
// Tunnel
// ---------------------------------------------------------------------------

/// 关闭 tunnel 和面板自己。先把响应发回去再动手，否则浏览器收不到结果。
pub async fn tunnel_off(State(state): State<Arc<AppState>>) -> StatusCode {
    tracing::warn!(
        "{}",
        t!(
            "panel asked to shut down the tunnel, the panel is about to stop",
            "面板请求关闭 tunnel，面板即将停止"
        )
    );
    let login_file = state.login_file.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let _ = tokio::task::spawn_blocking(move || {
            let _ = auth::revoke_login_token(Path::new(&login_file));
            // --no-block：面板在停自己，不能等这条命令返回。
            let _ = service::systemctl_captured(&[
                "disable",
                "--now",
                "--no-block",
                TUNNEL_UNIT,
                PANEL_UNIT,
            ]);
        })
        .await;
    });
    StatusCode::NO_CONTENT
}

// ---------------------------------------------------------------------------
// 升级
// ---------------------------------------------------------------------------

#[derive(Serialize)]
pub struct UpgradeView {
    /// 面板进程自己的版本（不带 v）。
    current: &'static str,
    /// 最新发布的 tag。查询失败，或用了镜像地址（事先不知道版本）时为 null。
    latest: Option<String>,
    /// 现在点"升级版本"有没有意义。
    available: bool,
    /// idle / running / failed：上一次从面板发起的升级的状态。
    state: &'static str,
    /// 查不到最新版本的原因。
    error: Option<String>,
}

/// 最新版本的查询结果缓存：页面每次打开都会问，不必每次都去 GitHub。
static LATEST: std::sync::Mutex<Option<(Instant, Result<String, String>)>> =
    std::sync::Mutex::new(None);
const LATEST_TTL: Duration = Duration::from_secs(600);
const LATEST_ERROR_TTL: Duration = Duration::from_secs(60);

async fn latest_cached(fresh: bool) -> Result<String, String> {
    let cached = LATEST.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some((at, result)) = cached {
        let ttl = if result.is_ok() {
            LATEST_TTL
        } else {
            LATEST_ERROR_TTL
        };
        if !fresh && at.elapsed() < ttl {
            return result;
        }
    }
    let result = upgrade::latest_tag().await.map_err(|e| format!("{e:#}"));
    *LATEST.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), result.clone()));
    result
}

fn upgrade_state(status: &DaemonStatus) -> &'static str {
    match status {
        DaemonStatus::Active { .. } => "running",
        DaemonStatus::Inactive(s) if s == "activating" || s == "deactivating" => "running",
        DaemonStatus::Failed => "failed",
        _ => "idle",
    }
}

async fn upgrade_view(fresh: bool) -> ApiResult<UpgradeView> {
    let status = blocking(|| service::unit_status(upgrade::UPGRADE_UNIT)).await?;
    let state = upgrade_state(&status);
    // 镜像地址下事先不知道版本：允许直接升级，由命令自己比较。
    let (latest, available, error) = if upgrade::mirror().is_some() {
        (None, true, None)
    } else {
        match latest_cached(fresh).await {
            Ok(tag) => {
                let newer = upgrade::is_newer(upgrade::CURRENT, &tag) == Some(true);
                (Some(tag), newer, None)
            }
            Err(e) => (None, false, Some(e)),
        }
    };
    Ok(UpgradeView {
        current: upgrade::CURRENT,
        latest,
        available: available && state != "running" && service::has_systemd(),
        state,
        error,
    })
}

pub async fn upgrade_status() -> ApiResult<Json<UpgradeView>> {
    Ok(Json(upgrade_view(false).await?))
}

/// 升级到最新发布的版本。不接受版本号或地址：面板被人拿到也只能装官方最新版。
pub async fn upgrade_start() -> ApiResult<StatusCode> {
    let view = upgrade_view(true).await?;
    if view.state == "running" {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            t!("an upgrade is already in progress", "升级正在进行"),
        ));
    }
    if !view.available {
        return Err(ApiError::bad_request(match view.error {
            Some(e) => tf!(
                "cannot determine the latest version: {e}",
                "无法确认最新版本：{e}"
            ),
            None => t!("already on the latest version", "已经是最新版本").to_owned(),
        }));
    }
    blocking(upgrade::start_detached)
        .await?
        .map_err(ApiError::internal)?;
    tracing::info!(from = upgrade::CURRENT, to = ?view.latest, "{}", t!("upgrade started from the panel", "面板发起了版本升级"));
    Ok(StatusCode::ACCEPTED)
}

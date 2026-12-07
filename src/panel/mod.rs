//! `pawpulse panel`：Web 管理面板。只监听回环地址，对外的入口是 Cloudflare Tunnel
//! （见 [`crate::cli::tunnel`]）或 SSH 端口转发。
//!
//! 前端是 `web/` 下的单页应用，构建产物（`web/dist`）提交在仓库里并直接编进二进制，
//! 所以构建这个 crate 不需要 Node。

pub mod api;
pub mod auth;
pub mod cluster;
pub mod dashboard;

use crate::{t, tf};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use anyhow::Context;
use axum::Router;
use axum::extract::{Request, State};
use axum::http::header::{self, HeaderValue};
use axum::http::{Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use clap::Args;
use tokio::sync::watch;

use crate::host::{self, HostEnv, Settings};
use crate::model::Snapshot;

pub const SESSION_COOKIE: &str = "pawpulse_session";
pub const CSRF_HEADER: &str = "x-pawpulse-csrf";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_RETRY: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Args)]
pub struct PanelArgs {
    /// Listen address; must be a loopback address
    #[arg(long, env = "PAWPULSE_PANEL_LISTEN", default_value = host::PANEL_LISTEN)]
    pub listen: SocketAddr,
    /// File holding the pending login token
    #[arg(long, default_value = host::LOGIN_TOKEN_FILE, hide = true)]
    pub login_file: PathBuf,
    /// The daemon's environment file
    #[arg(long, default_value = host::ENV_FILE, hide = true)]
    pub env_file: PathBuf,
}

/// 面板自己到集群的连接。和守护进程各连各的：面板可以在守护进程没装、没起时使用。
#[derive(Clone)]
pub enum Cluster {
    Connecting,
    Failed(String),
    Ready {
        /// 集群视图按需 list 时用。
        client: kube::Client,
        /// 只含本节点的 Pod：和守护进程判定用的口径一致。
        local: watch::Receiver<Option<Snapshot>>,
        /// 全集群：选择服务时用。
        all: watch::Receiver<Option<Snapshot>>,
    },
}

pub struct AppState {
    pub env_file: PathBuf,
    pub login_file: PathBuf,
    pub sessions: auth::Sessions,
    pub throttle: auth::Throttle,
    pub cluster: RwLock<Cluster>,
    /// 各 target 最近一小时的状态，给仪表盘的时间线用。只在内存里。
    pub history: Mutex<dashboard::History>,
    /// 集群视图最近一次取回的结果。
    pub cluster_cache: cluster::Cache,
}

impl AppState {
    pub fn new(env_file: PathBuf, login_file: PathBuf) -> Self {
        Self {
            env_file,
            login_file,
            sessions: auth::Sessions::default(),
            throttle: auth::Throttle::default(),
            cluster: RwLock::new(Cluster::Connecting),
            history: Mutex::default(),
            cluster_cache: cluster::Cache::default(),
        }
    }

    /// 每次请求都重新解析：环境文件和配置文件随时可能被命令行改掉。
    pub fn settings(&self) -> Settings {
        Settings::resolve(HostEnv::load(&self.env_file))
    }

    pub fn cluster(&self) -> Cluster {
        self.cluster
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn set_cluster(&self, cluster: Cluster) {
        *self.cluster.write().unwrap_or_else(|e| e.into_inner()) = cluster;
    }
}

/// 连上集群为止一直重试；连上后启动发现模块，之后由 watcher 自己维持。
async fn connect_cluster(state: Arc<AppState>) {
    loop {
        let settings = state.settings();
        let connect = host::kube_client(settings.kubeconfig.as_deref());
        let error = match tokio::time::timeout(CONNECT_TIMEOUT, connect).await {
            Ok(Ok(client)) => {
                let local = crate::discovery::spawn_discovery(client.clone(), settings.node_name);
                let all = crate::discovery::spawn_discovery(client.clone(), None);
                state.set_cluster(Cluster::Ready { client, local, all });
                return;
            }
            Ok(Err(e)) => format!("{e:#}")
                .lines()
                .next()
                .unwrap_or_default()
                .to_owned(),
            Err(_) => t!("timed out connecting to the cluster", "连接集群超时").to_owned(),
        };
        tracing::warn!(%error, "{}", t!("failed to connect to the cluster, will retry", "连接集群失败，稍后重试"));
        state.set_cluster(Cluster::Failed(error));
        tokio::time::sleep(CONNECT_RETRY).await;
    }
}

// ---------------------------------------------------------------------------
// 静态资源
// ---------------------------------------------------------------------------

const INDEX_HTML: &[u8] = include_bytes!("../../web/dist/index.html");
/// 路径 → (Content-Type, 内容)。文件名固定，见 web/vite.config.ts。
const ASSETS: &[(&str, &str, &[u8])] = &[
    (
        "/assets/app.js",
        "text/javascript; charset=utf-8",
        include_bytes!("../../web/dist/assets/app.js"),
    ),
    (
        "/assets/app.css",
        "text/css; charset=utf-8",
        include_bytes!("../../web/dist/assets/app.css"),
    ),
];

async fn static_file(request: Request) -> Response {
    if request.method() != Method::GET && request.method() != Method::HEAD {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let path = request.uri().path();
    if path.starts_with("/api/") {
        return api::ApiError::new(
            StatusCode::NOT_FOUND,
            t!("no such endpoint", "没有这个接口"),
        )
        .into_response();
    }
    if let Some((_, content_type, body)) = ASSETS.iter().find(|(p, ..)| *p == path) {
        // 文件名不带 hash，靠 index.html 里的 ?v= 换版本；这里让浏览器每次都重新验证。
        return (
            [
                (header::CONTENT_TYPE, *content_type),
                (header::CACHE_CONTROL, "no-cache"),
            ],
            *body,
        )
            .into_response();
    }
    if path.starts_with("/assets/") {
        return StatusCode::NOT_FOUND.into_response();
    }
    // 其余路径都是前端路由，交给单页应用。
    (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        INDEX_HTML,
    )
        .into_response()
}

// ---------------------------------------------------------------------------
// 中间件
// ---------------------------------------------------------------------------

/// 请求里的会话 cookie。
pub fn session_cookie(headers: &axum::http::HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|pair| pair.trim().strip_prefix(SESSION_COOKIE)?.strip_prefix('='))
}

/// `/api/` 下的访问控制：
/// - 除登录外都要有效会话；
/// - 所有会改状态的请求必须带自定义请求头。浏览器不会让别的站点带着自定义头发跨站请求
///   （要先过 CORS 预检，而这里从不放行），配合 SameSite=Strict 的 cookie 防 CSRF。
async fn guard(State(state): State<Arc<AppState>>, request: Request, next: Next) -> Response {
    let path = request.uri().path();
    if path.starts_with("/api/") {
        let safe = matches!(*request.method(), Method::GET | Method::HEAD);
        if !safe && request.headers().get(CSRF_HEADER).is_none() {
            return api::ApiError::new(
                StatusCode::FORBIDDEN,
                t!(
                    "missing X-PawPulse-CSRF header",
                    "缺少 X-PawPulse-CSRF 请求头"
                ),
            )
            .into_response();
        }
        let authed = session_cookie(request.headers())
            .is_some_and(|token| state.sessions.valid(token, Instant::now()));
        // 登录页在有会话之前就要知道界面语言；只放行 GET，只返回 en/cn。
        let public =
            (path == "/api/login") || (path == "/api/lang" && *request.method() == Method::GET);
        if !public && !authed {
            return api::ApiError::new(
                StatusCode::UNAUTHORIZED,
                t!(
                    "not logged in or the session has expired",
                    "未登录或会话已过期"
                ),
            )
            .into_response();
        }
    }
    let is_api = path.starts_with("/api/");
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    for (name, value) in [
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; \
             frame-ancestors 'none'; base-uri 'none'; form-action 'self'",
        ),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::X_FRAME_OPTIONS, "DENY"),
        (header::REFERRER_POLICY, "no-referrer"),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    if is_api {
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    response
}

pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/api/lang", get(api::lang))
        .route("/api/login", post(api::login))
        .route("/api/logout", post(api::logout))
        .route("/api/session", get(api::session))
        .route("/api/overview", get(api::overview))
        .route("/api/dashboard", get(dashboard::dashboard))
        .route("/api/cluster", get(cluster::overview))
        .route("/api/services", get(api::services))
        .route("/api/targets", put(api::put_targets))
        .route("/api/targets/scaled-to-zero", put(api::put_scaled_to_zero))
        .route(
            "/api/heartbeats",
            get(api::heartbeats).put(api::put_heartbeat),
        )
        .route("/api/check", post(api::check))
        .route("/api/daemon/{action}", post(api::daemon_action))
        .route("/api/logs", get(api::logs))
        .route("/api/tunnel/off", post(api::tunnel_off))
        .route(
            "/api/upgrade",
            get(api::upgrade_status).post(api::upgrade_start),
        )
        .fallback(static_file)
        .layer(middleware::from_fn_with_state(state.clone(), guard))
        .with_state(state)
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = term.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

pub async fn run(args: PanelArgs) -> anyhow::Result<()> {
    use std::io::IsTerminal;
    if !args.listen.ip().is_loopback() {
        return Err(anyhow::anyhow!(tf!(
            "the panel only listens on loopback addresses (got {}). To reach it from elsewhere, use `pawpulse tunnel` or SSH port forwarding",
            "面板只允许监听回环地址（给的是 {}）。要从别处访问，请用 `pawpulse tunnel` 或 SSH 端口转发",
            args.listen
        )));
    }
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_ansi(std::io::stderr().is_terminal())
        .with_writer(std::io::stderr)
        .try_init();

    let state = Arc::new(AppState::new(args.env_file, args.login_file));
    tokio::spawn(connect_cluster(state.clone()));
    tokio::spawn(dashboard::sample_loop(state.clone()));

    let listener = tokio::net::TcpListener::bind(args.listen)
        .await
        .with_context(|| tf!("cannot listen on {}", "无法监听 {}", args.listen))?;
    tracing::info!(listen = %args.listen, "{}", t!("panel started", "面板已启动"));
    if std::io::stderr().is_terminal() {
        eprintln!(
            "{}",
            t!(
                "login needs a one-time token: run sudo pawpulse tunnel token in another terminal",
                "登录需要一次性 token：另开一个终端运行 sudo pawpulse tunnel token"
            )
        );
    }
    axum::serve(listener, router(state))
        .with_graceful_shutdown(shutdown_signal())
        .await
        .context(t!(
            "the panel server exited unexpectedly",
            "面板服务异常退出"
        ))
}

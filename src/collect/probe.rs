//! HTTP / TCP 探测（T04）。
//!
//! 按 decisions D5：`TcpStream` 自连量连接耗时，hyper 低层 `client::conn::http1`
//! 量 TTFB 和总耗时；不用 reqwest。所有耗时都是"从探测开始算起的累计值"，
//! 因此恒有 `connect <= ttfb <= total`。

use std::net::SocketAddr;
use std::pin::pin;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use bytes::Bytes;
use http_body_util::{BodyExt, Empty};
use hyper::Request;
use hyper::header::{HOST, USER_AGENT};
use hyper_util::rt::TokioIo;
use rustls::DigitallySignedStruct;
use rustls::SignatureScheme;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{
    CryptoProvider, WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature,
};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

use crate::model::{
    EndpointKind, MetricKind, ProbeKind, ProbeResult, ProbeTimings, Sample, Scheme, Tags, Target,
};

/// 响应 body 最多读取的字节数，超出直接断开。
const MAX_BODY_BYTES: usize = 64 * 1024;

/// 收到响应头后最多再花这么久读 body。
const MAX_BODY_DRAIN: Duration = Duration::from_secs(1);

const USER_AGENT_VALUE: &str = concat!("pawpulse/", env!("CARGO_PKG_VERSION"));

/// 对一个地址做一次探测。任何错误都折算进 `ProbeResult`，不返回 Err、不 panic。
pub async fn probe_once(target: &Target, endpoint: EndpointKind, addr: SocketAddr) -> ProbeResult {
    let at = SystemTime::now();
    let start = Instant::now();
    let mut progress = Progress::default();

    let Some(spec) = target.probe.as_ref() else {
        // 调用方只应对配置了 probe 的 target 调用；防御性地返回一次失败而不是 panic。
        return ProbeResult {
            service: target.service.clone(),
            endpoint,
            addr,
            at,
            ok: false,
            http_status: None,
            timings: ProbeTimings::default(),
            error: Some("no probe configured".to_owned()),
        };
    };

    let outcome = tokio::time::timeout(
        spec.timeout,
        run_probe(target, &spec.kind, addr, start, &mut progress),
    )
    .await;

    let (ok, error, total) = match outcome {
        Ok(Ok(())) => (true, None, start.elapsed()),
        Ok(Err(msg)) => (false, Some(msg), start.elapsed()),
        // 响应头已在 timeout 内收到且状态码合格：按契约即为成功，body 读不完不算失败。
        Err(_)
            if progress
                .http_status
                .is_some_and(|s| (200..=399).contains(&s)) =>
        {
            (true, None, start.elapsed())
        }
        Err(_) => (
            false,
            Some(format!(
                "timeout after {}",
                humantime::format_duration(spec.timeout)
            )),
            spec.timeout,
        ),
    };

    ProbeResult {
        service: target.service.clone(),
        endpoint,
        addr,
        at,
        ok,
        http_status: progress.http_status,
        timings: ProbeTimings {
            dns: None,
            connect: progress.connect,
            ttfb: progress.ttfb,
            total,
        },
        error,
    }
}

/// 探测过程中逐步记下的中间结果；超时丢弃探测 future 后仍可读取。
#[derive(Default)]
struct Progress {
    connect: Option<Duration>,
    ttfb: Option<Duration>,
    http_status: Option<u16>,
}

/// 成功返回 `Ok(())`；失败返回简短可读的错误文本。
async fn run_probe(
    target: &Target,
    kind: &ProbeKind,
    addr: SocketAddr,
    start: Instant,
    progress: &mut Progress,
) -> Result<(), String> {
    let stream = TcpStream::connect(addr).await.map_err(connect_error_text)?;
    progress.connect = Some(start.elapsed());

    match kind {
        // 连上即成功，随后立刻关闭（drop）。
        ProbeKind::Tcp { .. } => Ok(()),
        ProbeKind::Http { path, scheme, .. } => {
            let host = format!("{}.{}.svc", target.service.name, target.service.namespace);
            let _ = stream.set_nodelay(true);
            match scheme {
                Scheme::Http => {
                    http_exchange(TokioIo::new(stream), &host, path, start, progress).await
                }
                Scheme::Https => {
                    let tls = tls_handshake(stream, &host, addr).await?;
                    http_exchange(TokioIo::new(tls), &host, path, start, progress).await
                }
            }
        }
    }
}

/// 在已建立的连接上发一个 `GET path`，记录 TTFB 与状态码。
async fn http_exchange<T>(
    io: T,
    host: &str,
    path: &str,
    start: Instant,
    progress: &mut Progress,
) -> Result<(), String>
where
    T: hyper::rt::Read + hyper::rt::Write + Unpin,
{
    let request = Request::builder()
        .method("GET")
        .uri(path)
        .header(HOST, host)
        .header(USER_AGENT, USER_AGENT_VALUE)
        .body(Empty::<Bytes>::new())
        .map_err(|e| format!("invalid request: {e}"))?;

    let (mut sender, conn) = hyper::client::conn::http1::handshake(io)
        .await
        .map_err(hyper_error_text)?;
    let mut conn = pin!(conn);

    // 请求流程：发请求 → 收到响应头记 ttfb → 读（至多 64 KiB）body → 判定。
    let flow = async {
        let response = sender
            .send_request(request)
            .await
            .map_err(hyper_error_text)?;
        progress.ttfb = Some(start.elapsed());
        let status = response.status().as_u16();
        progress.http_status = Some(status);

        // 状态码已经决定结果；body 只是礼貌性地读掉，限量且限时（慢 body、SSE 不拖住探测）。
        let mut body = response.into_body();
        let drain = async {
            let mut read = 0usize;
            while let Some(frame) = body.frame().await {
                let Ok(frame) = frame else { break };
                if let Some(data) = frame.data_ref() {
                    read += data.len();
                    if read > MAX_BODY_BYTES {
                        break;
                    }
                }
            }
        };
        let _ = tokio::time::timeout(MAX_BODY_DRAIN, drain).await;

        if (200..=399).contains(&status) {
            Ok(())
        } else {
            Err(format!("http {status}"))
        }
    };
    let mut flow = pin!(flow);

    // 同时驱动连接；连接先结束（如服务端发完 `Connection: close`）不代表失败，
    // 失败信息由请求流程自己返回。
    let mut conn_done = false;
    loop {
        tokio::select! {
            res = &mut flow => return res,
            _ = &mut conn, if !conn_done => conn_done = true,
        }
    }
}

/// rustls 握手，接受任意证书（目标是 Pod IP，无法校验）。
async fn tls_handshake(
    stream: TcpStream,
    host: &str,
    addr: SocketAddr,
) -> Result<tokio_rustls::client::TlsStream<TcpStream>, String> {
    let config = match tls_config() {
        Ok(c) => Arc::clone(c),
        Err(e) => return Err(format!("tls setup failed: {e}")),
    };
    let server_name = ServerName::try_from(host.to_owned())
        .unwrap_or_else(|_| ServerName::IpAddress(addr.ip().into()));
    TlsConnector::from(config)
        .connect(server_name, stream)
        .await
        .map_err(|e| format!("tls handshake failed: {e}"))
}

fn tls_config() -> Result<&'static Arc<rustls::ClientConfig>, &'static str> {
    static CONFIG: OnceLock<Result<Arc<rustls::ClientConfig>, String>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            // 显式指定 provider（aws-lc-rs，rustls 默认 feature），不依赖进程级默认。
            let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
            let verifier = Arc::new(AcceptAnyCert::new(&provider));
            rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .map_err(|e| e.to_string())
                .map(|b| {
                    Arc::new(
                        b.dangerous()
                            .with_custom_certificate_verifier(verifier)
                            .with_no_client_auth(),
                    )
                })
        })
        .as_ref()
        .map_err(|e| e.as_str())
}

/// 不校验证书链和主机名，但仍校验握手签名。仅用于探测 Pod IP。
#[derive(Debug)]
struct AcceptAnyCert {
    algs: WebPkiSupportedAlgorithms,
}

impl AcceptAnyCert {
    fn new(provider: &CryptoProvider) -> Self {
        Self {
            algs: provider.signature_verification_algorithms,
        }
    }
}

impl ServerCertVerifier for AcceptAnyCert {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.algs)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.algs)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algs.supported_schemes()
    }
}

fn connect_error_text(e: std::io::Error) -> String {
    use std::io::ErrorKind::*;
    match e.kind() {
        ConnectionRefused => "connection refused".into(),
        ConnectionReset => "connection reset".into(),
        TimedOut => "connect timed out".into(),
        HostUnreachable | NetworkUnreachable => "host unreachable".into(),
        _ => format!("connect failed: {e}"),
    }
}

fn hyper_error_text(e: hyper::Error) -> String {
    if e.is_incomplete_message() || e.is_closed() {
        "connection closed before response".into()
    } else if e.is_timeout() {
        "timeout".into()
    } else {
        format!("http error: {e}")
    }
}

/// 把一次探测结果折算成 `contracts.md` §5 的三个 `pawpulse_probe_*` 指标。
///
/// `tags` 是调用方给的公共 tag（`cluster`、`node`、`namespace`、`service`），
/// 本函数补充 `endpoint`，时长指标再补 `phase`。
/// - `pawpulse_probe_up`：0/1；
/// - `pawpulse_probe_duration_seconds`：`connect`/`ttfb` 仅在有值时产出，`total` 始终产出；
/// - `pawpulse_probe_http_status`：仅在收到状态码时产出。
pub fn results_to_samples(result: &ProbeResult, tags: Tags) -> Vec<Sample> {
    let mut base = tags;
    base.insert("endpoint", result.endpoint.as_str().to_owned());

    let sample = |name: &'static str, value: f64, tags: Tags| Sample {
        name,
        kind: MetricKind::Gauge,
        value,
        tags,
        at: result.at,
    };
    let duration = |phase: &str, d: Duration| {
        let mut t = base.clone();
        t.insert("phase", phase.to_owned());
        sample("pawpulse_probe_duration_seconds", d.as_secs_f64(), t)
    };

    let mut out = vec![sample(
        "pawpulse_probe_up",
        if result.ok { 1.0 } else { 0.0 },
        base.clone(),
    )];
    if let Some(d) = result.timings.connect {
        out.push(duration("connect", d));
    }
    if let Some(d) = result.timings.ttfb {
        out.push(duration("ttfb", d));
    }
    out.push(duration("total", result.timings.total));
    if let Some(status) = result.http_status {
        out.push(sample(
            "pawpulse_probe_http_status",
            f64::from(status),
            base,
        ));
    }
    out
}

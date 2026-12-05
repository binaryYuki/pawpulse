//! T04 探测测试：只连 127.0.0.1 上自己起的监听。

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use pawpulse::collect::probe::{probe_once, results_to_samples};
use pawpulse::model::{
    EndpointKind, MetricKind, ProbeKind, ProbeResult, ProbeSpec, Scheme, ServiceRef, SinkKind,
    Tags, Target,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn target(probe: ProbeKind, timeout: Duration) -> Target {
    Target {
        service: ServiceRef::new("mx-space", "mx-server"),
        probe: Some(ProbeSpec {
            timeout,
            ..ProbeSpec::new(probe)
        }),
        down_after: Duration::from_secs(90),
        scaled_to_zero: Default::default(),
        sinks: vec![SinkKind::Betterstack],
    }
}

fn http_target(port: u16, p: &str, timeout: Duration) -> Target {
    target(
        ProbeKind::Http {
            port,
            path: p.into(),
            scheme: Scheme::Http,
        },
        timeout,
    )
}

fn addr_of(server: &MockServer) -> SocketAddr {
    *server.address()
}

/// 一个会被"未监听"测试使用的端口：先绑定再释放。
async fn free_port() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    l.local_addr().unwrap().port()
}

async fn probe_http(server: &MockServer, p: &str) -> ProbeResult {
    let addr = addr_of(server);
    probe_once(
        &http_target(addr.port(), p, Duration::from_secs(5)),
        EndpointKind::Pod,
        addr,
    )
    .await
}

#[tokio::test]
async fn collect_probe_http_200_ok_with_ordered_timings() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/ping"))
        .respond_with(ResponseTemplate::new(200).set_body_string("pong"))
        .mount(&server)
        .await;

    let r = probe_http(&server, "/ping").await;
    assert!(r.ok, "{:?}", r.error);
    assert_eq!(r.http_status, Some(200));
    assert_eq!(r.error, None);
    assert_eq!(r.endpoint, EndpointKind::Pod);
    assert_eq!(r.service, ServiceRef::new("mx-space", "mx-server"));
    let connect = r.timings.connect.expect("connect");
    let ttfb = r.timings.ttfb.expect("ttfb");
    assert!(
        connect <= ttfb && ttfb <= r.timings.total,
        "{:?}",
        r.timings
    );
    assert_eq!(r.timings.dns, None);
}

#[tokio::test]
async fn collect_probe_http_302_is_ok_and_not_followed() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/old"))
        .respond_with(ResponseTemplate::new(302).insert_header("location", "/new"))
        .expect(1)
        .mount(&server)
        .await;

    let r = probe_http(&server, "/old").await;
    assert!(r.ok, "{:?}", r.error);
    assert_eq!(r.http_status, Some(302));
    // wiremock 在 drop 时校验 expect(1)：/new 没有 mock，若被跟随会得到 404 而非 302。
}

#[tokio::test]
async fn collect_probe_http_503_is_failure() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;

    let r = probe_http(&server, "/").await;
    assert!(!r.ok);
    assert_eq!(r.http_status, Some(503));
    assert!(r.error.as_deref().unwrap().contains("503"), "{:?}", r.error);
    assert!(r.timings.connect.is_some() && r.timings.ttfb.is_some());
}

#[tokio::test]
async fn collect_probe_http_400_boundary_is_failure() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(400))
        .mount(&server)
        .await;
    let r = probe_http(&server, "/").await;
    assert!(!r.ok);
    assert_eq!(r.http_status, Some(400));
}

#[tokio::test]
async fn collect_probe_http_sends_expected_host_path_and_user_agent() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v3/ping"))
        .and(header("host", "mx-server.mx-space.svc"))
        .and(header(
            "user-agent",
            concat!("pawpulse/", env!("CARGO_PKG_VERSION")),
        ))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;

    let r = probe_http(&server, "/api/v3/ping").await;
    // 若 Host/路径/UA 不匹配，wiremock 返回 404，这里会失败。
    assert!(r.ok, "{:?} status={:?}", r.error, r.http_status);
    assert_eq!(r.http_status, Some(200));
}

#[tokio::test]
async fn collect_probe_http_timeout_when_server_never_responds() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        // 接受连接后读掉请求但永不应答，并保持连接。
        let mut held = Vec::new();
        while let Ok((mut s, _)) = listener.accept().await {
            let mut buf = [0u8; 1024];
            let _ = s.read(&mut buf).await;
            held.push(s);
        }
    });

    let timeout = Duration::from_millis(300);
    let started = Instant::now();
    let r = probe_once(
        &http_target(addr.port(), "/", timeout),
        EndpointKind::Pod,
        addr,
    )
    .await;
    let elapsed = started.elapsed();

    assert!(!r.ok);
    assert!(
        r.error.as_deref().unwrap().contains("timeout"),
        "{:?}",
        r.error
    );
    assert_eq!(r.timings.total, timeout);
    assert!(r.timings.connect.is_some(), "超时前已经连上");
    assert_eq!(r.timings.ttfb, None);
    assert!(
        elapsed >= timeout && elapsed < Duration::from_secs(3),
        "{elapsed:?}"
    );
}

#[tokio::test]
async fn collect_probe_http_connection_refused() {
    let port = free_port().await;
    let addr: SocketAddr = ([127, 0, 0, 1], port).into();
    let r = probe_once(
        &http_target(port, "/", Duration::from_secs(2)),
        EndpointKind::Pod,
        addr,
    )
    .await;
    assert!(!r.ok);
    assert_eq!(r.timings.connect, None);
    assert_eq!(r.timings.ttfb, None);
    assert_eq!(r.http_status, None);
    assert!(
        r.error.as_deref().unwrap().contains("connection refused"),
        "{:?}",
        r.error
    );
}

#[tokio::test]
async fn collect_probe_http_server_closes_immediately() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((s, _)) = listener.accept().await {
            drop(s);
        }
    });

    let started = Instant::now();
    let r = probe_once(
        &http_target(addr.port(), "/", Duration::from_secs(5)),
        EndpointKind::Pod,
        addr,
    )
    .await;
    assert!(!r.ok);
    assert!(r.error.is_some());
    assert_eq!(r.http_status, None);
    assert!(r.timings.connect.is_some());
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "应立即失败而非等到超时"
    );
}

#[tokio::test]
async fn collect_probe_http_large_body_is_truncated_not_hung() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf).await;
                let total = 8 * 1024 * 1024;
                let head = format!("HTTP/1.1 200 OK\r\ncontent-length: {total}\r\n\r\n");
                if s.write_all(head.as_bytes()).await.is_err() {
                    return;
                }
                let chunk = vec![b'x'; 16 * 1024];
                // 服务端在客户端断开后写失败即退出。
                for _ in 0..(total / chunk.len()) {
                    if s.write_all(&chunk).await.is_err() {
                        return;
                    }
                }
            });
        }
    });

    let r = probe_once(
        &http_target(addr.port(), "/", Duration::from_secs(5)),
        EndpointKind::Pod,
        addr,
    )
    .await;
    assert!(r.ok, "{:?}", r.error);
    assert_eq!(r.http_status, Some(200));
}

#[tokio::test]
async fn collect_probe_tcp_listening_is_ok() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let r = probe_once(
        &target(ProbeKind::Tcp { port: addr.port() }, Duration::from_secs(2)),
        EndpointKind::ClusterIp,
        addr,
    )
    .await;
    assert!(r.ok, "{:?}", r.error);
    assert_eq!(r.endpoint, EndpointKind::ClusterIp);
    assert!(r.timings.connect.is_some());
    assert_eq!(r.timings.ttfb, None);
    assert_eq!(r.http_status, None);
    assert!(r.timings.connect.unwrap() <= r.timings.total);
}

#[tokio::test]
async fn collect_probe_tcp_not_listening_fails() {
    let port = free_port().await;
    let addr: SocketAddr = ([127, 0, 0, 1], port).into();
    let r = probe_once(
        &target(ProbeKind::Tcp { port }, Duration::from_secs(2)),
        EndpointKind::Pod,
        addr,
    )
    .await;
    assert!(!r.ok);
    assert_eq!(r.timings.connect, None);
    assert!(
        r.error.as_deref().unwrap().contains("connection refused"),
        "{:?}",
        r.error
    );
}

fn base_tags() -> Tags {
    let mut t = Tags::new();
    t.insert("cluster", "c1".to_owned());
    t.insert("node", "n1".to_owned());
    t.insert("namespace", "mx-space".to_owned());
    t.insert("service", "mx-server".to_owned());
    t
}

#[tokio::test]
async fn collect_probe_samples_for_http_result() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    let r = probe_http(&server, "/").await;
    let samples = results_to_samples(&r, base_tags());

    let names: Vec<_> = samples.iter().map(|s| s.name).collect();
    assert_eq!(
        names,
        [
            "pawpulse_probe_up",
            "pawpulse_probe_duration_seconds",
            "pawpulse_probe_duration_seconds",
            "pawpulse_probe_duration_seconds",
            "pawpulse_probe_http_status",
        ]
    );
    assert!(
        samples
            .iter()
            .all(|s| s.kind == MetricKind::Gauge && s.at == r.at)
    );
    assert!(samples.iter().all(
        |s| s.tags.get("endpoint").map(String::as_str) == Some("pod")
            && s.tags.get("cluster").map(String::as_str) == Some("c1")
    ));
    assert_eq!(samples[0].value, 1.0);
    let phases: Vec<_> = samples[1..4]
        .iter()
        .map(|s| s.tags["phase"].as_str())
        .collect();
    assert_eq!(phases, ["connect", "ttfb", "total"]);
    assert_eq!(samples[4].value, 200.0);
    assert!(!samples[0].tags.contains_key("phase"));
}

#[tokio::test]
async fn collect_probe_samples_for_refused_result() {
    let port = free_port().await;
    let addr: SocketAddr = ([127, 0, 0, 1], port).into();
    let r = probe_once(
        &target(ProbeKind::Tcp { port }, Duration::from_secs(2)),
        EndpointKind::ClusterIp,
        addr,
    )
    .await;
    let samples = results_to_samples(&r, base_tags());
    // 只有 up=0 和 total；没有 connect/ttfb/http_status。
    assert_eq!(samples.len(), 2);
    assert_eq!(samples[0].name, "pawpulse_probe_up");
    assert_eq!(samples[0].value, 0.0);
    assert_eq!(samples[0].tags["endpoint"], "clusterip");
    assert_eq!(samples[1].tags["phase"], "total");
}

/// R1 回归：响应头在 timeout 内到达且状态码合格即成功，body 迟迟不结束（慢 chunk、SSE）不算失败。
#[tokio::test]
async fn collect_probe_http_slow_body_after_200_is_ok() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        if let Ok((mut s, _)) = listener.accept().await {
            let mut buf = [0u8; 1024];
            let _ = s.read(&mut buf).await;
            let _ = s
                .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n")
                .await;
            // 不发结束 chunk，保持连接挂起。
            tokio::time::sleep(Duration::from_secs(30)).await;
        }
    });

    let t = http_target(addr.port(), "/stream", Duration::from_secs(3));
    let started = Instant::now();
    let r = probe_once(&t, EndpointKind::Pod, addr).await;
    assert!(r.ok, "应判成功: {r:?}");
    assert_eq!(r.http_status, Some(200));
    assert_eq!(r.error, None);
    assert!(
        started.elapsed() < Duration::from_millis(2500),
        "不应等满 timeout"
    );
}

/// R1 回归：body 排空的时间上限比整体 timeout 还长时，整体超时也不能把已收到的 200 判成失败。
#[tokio::test]
async fn collect_probe_http_200_then_overall_timeout_is_still_ok() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        if let Ok((mut s, _)) = listener.accept().await {
            let mut buf = [0u8; 1024];
            let _ = s.read(&mut buf).await;
            let _ = s
                .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n")
                .await;
            tokio::time::sleep(Duration::from_secs(30)).await;
        }
    });

    let t = http_target(addr.port(), "/stream", Duration::from_millis(300));
    let r = probe_once(&t, EndpointKind::Pod, addr).await;
    assert!(r.ok, "应判成功: {r:?}");
    assert_eq!(r.http_status, Some(200));
}

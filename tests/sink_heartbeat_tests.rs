//! 心跳 sink 测试：全部指向 wiremock，不访问真实端点。

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use pawpulse::model::*;
use pawpulse::sink::{BetterStackHeartbeat, PulseticHeartbeat};
use tokio::sync::watch;
use wiremock::matchers::{body_string, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const TOKEN: &str = "supersecrettok";

fn svc() -> ServiceRef {
    ServiceRef::new("mx-space", "mx-server")
}

fn target(sinks: Vec<SinkKind>) -> Target {
    Target {
        service: svc(),
        probe: None,
        down_after: Duration::from_secs(90),
        scaled_to_zero: Default::default(),
        sinks,
    }
}

fn state(health: Health, reason: Option<&str>) -> TargetState {
    let mut s = TargetState::initial(SystemTime::now());
    s.health = health;
    s.reason = reason.map(str::to_owned);
    s
}

fn heartbeats(server: &MockServer, with_service: bool) -> watch::Receiver<Arc<Heartbeats>> {
    let mut hb = Heartbeats::default();
    if with_service {
        let url = format!("{}/api/v1/heartbeat/{TOKEN}", server.uri());
        let m = hb.urls.entry(svc()).or_default();
        m.insert(SinkKind::Betterstack, SecretString::new(url.clone()));
        m.insert(SinkKind::Pulsetic, SecretString::new(url));
    }
    let (tx, rx) = watch::channel(Arc::new(hb));
    std::mem::forget(tx); // 保持通道存活
    rx
}

fn bs(server: &MockServer, with_service: bool) -> BetterStackHeartbeat {
    BetterStackHeartbeat::new(reqwest::Client::new(), heartbeats(server, with_service))
        .with_retry_base(Duration::from_millis(5))
}

fn pt(server: &MockServer, with_service: bool) -> PulseticHeartbeat {
    PulseticHeartbeat::new(reqwest::Client::new(), heartbeats(server, with_service))
        .with_retry_base(Duration::from_millis(5))
}

async fn request_count(server: &MockServer) -> usize {
    server
        .received_requests()
        .await
        .map(|r| r.len())
        .unwrap_or(0)
}

#[tokio::test]
async fn betterstack_up_sends_one_get() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("/api/v1/heartbeat/{TOKEN}")))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    let r = bs(&server, true)
        .report_state(
            &target(vec![SinkKind::Betterstack]),
            &state(Health::Up, None),
        )
        .await;
    assert!(r.is_ok());
}

#[tokio::test]
async fn betterstack_down_posts_fail_with_reason() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(format!("/api/v1/heartbeat/{TOKEN}/fail")))
        .and(header("content-type", "text/plain; charset=utf-8"))
        .and(body_string("HTTP 500, 120ms, ready 0/1"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    let r = bs(&server, true)
        .report_state(
            &target(vec![SinkKind::Betterstack]),
            &state(Health::Down, Some("HTTP 500, 120ms, ready 0/1")),
        )
        .await;
    assert!(r.is_ok());
}

#[tokio::test]
async fn pulsetic_up_gets_and_down_sends_nothing() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    let sink = pt(&server, true);
    let t = target(vec![SinkKind::Pulsetic]);
    sink.report_state(&t, &state(Health::Up, None))
        .await
        .unwrap();
    sink.report_state(&t, &state(Health::Down, Some("x")))
        .await
        .unwrap();
    assert_eq!(request_count(&server).await, 1);
}

#[tokio::test]
async fn unknown_sends_nothing() {
    let server = MockServer::start().await;
    let t = target(vec![SinkKind::Betterstack, SinkKind::Pulsetic]);
    bs(&server, true)
        .report_state(&t, &state(Health::Unknown, None))
        .await
        .unwrap();
    pt(&server, true)
        .report_state(&t, &state(Health::Unknown, None))
        .await
        .unwrap();
    assert_eq!(request_count(&server).await, 0);
}

#[tokio::test]
async fn retries_5xx_then_succeeds() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(503))
        .up_to_n_times(2)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200))
        .with_priority(2)
        .mount(&server)
        .await;
    let r = bs(&server, true)
        .report_state(
            &target(vec![SinkKind::Betterstack]),
            &state(Health::Up, None),
        )
        .await;
    assert!(r.is_ok());
    assert_eq!(request_count(&server).await, 3);
}

#[tokio::test]
async fn persistent_5xx_gives_up_after_four_requests_without_leaking_token() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;
    let err = bs(&server, true)
        .report_state(
            &target(vec![SinkKind::Betterstack]),
            &state(Health::Up, None),
        )
        .await
        .unwrap_err();
    assert_eq!(request_count(&server).await, 4);
    assert_eq!(err.status, Some(503));
    let text = format!("{err} {err:?}");
    assert!(!text.contains(TOKEN), "{text}");
    assert!(!text.contains("http://"), "{text}");
    assert!(text.contains("betterstack") && text.contains("mx-space/mx-server"));
}

#[tokio::test]
async fn client_error_is_not_retried() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    let err = pt(&server, true)
        .report_state(&target(vec![SinkKind::Pulsetic]), &state(Health::Up, None))
        .await
        .unwrap_err();
    assert_eq!(err.status, Some(404));
    assert_eq!(request_count(&server).await, 1);
}

#[tokio::test]
async fn network_error_is_retried_and_leaks_no_url() {
    // 端口 1 无监听：连接被拒绝
    let (tx, rx) = watch::channel(Arc::new({
        let mut hb = Heartbeats::default();
        hb.urls.entry(svc()).or_default().insert(
            SinkKind::Betterstack,
            SecretString::new(format!("http://127.0.0.1:1/{TOKEN}")),
        );
        hb
    }));
    let sink = BetterStackHeartbeat::new(reqwest::Client::new(), rx)
        .with_retry_base(Duration::from_millis(1));
    let err = sink
        .report_state(
            &target(vec![SinkKind::Betterstack]),
            &state(Health::Up, None),
        )
        .await
        .unwrap_err();
    drop(tx);
    assert_eq!(err.status, None);
    let text = format!("{err}");
    assert!(
        !text.contains(TOKEN) && !text.contains("127.0.0.1"),
        "{text}"
    );
}

#[tokio::test]
async fn unlisted_sink_or_missing_url_sends_nothing() {
    let server = MockServer::start().await;
    // target 未列该 sink
    bs(&server, true)
        .report_state(&target(vec![SinkKind::Pulsetic]), &state(Health::Up, None))
        .await
        .unwrap();
    pt(&server, true)
        .report_state(
            &target(vec![SinkKind::Betterstack]),
            &state(Health::Up, None),
        )
        .await
        .unwrap();
    // 心跳文件里没有该 service
    let both = target(vec![SinkKind::Betterstack, SinkKind::Pulsetic]);
    bs(&server, false)
        .report_state(&both, &state(Health::Up, None))
        .await
        .unwrap();
    bs(&server, false)
        .report_state(&both, &state(Health::Down, Some("x")))
        .await
        .unwrap();
    pt(&server, false)
        .report_state(&both, &state(Health::Up, None))
        .await
        .unwrap();
    assert_eq!(request_count(&server).await, 0);
}

#[tokio::test]
async fn long_reason_is_truncated_on_char_boundary() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    let reason = "界".repeat(1000); // 3000 字节
    bs(&server, true)
        .report_state(
            &target(vec![SinkKind::Betterstack]),
            &state(Health::Down, Some(&reason)),
        )
        .await
        .unwrap();
    let reqs = server.received_requests().await.unwrap();
    assert_eq!(reqs.len(), 1);
    let body = std::str::from_utf8(&reqs[0].body).expect("body 必须是合法 UTF-8");
    assert!(body.len() <= 2000 && !body.is_empty());
    assert!(body.chars().all(|c| c == '界'));
}

#[tokio::test]
async fn heartbeat_reload_takes_effect() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/new"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    let (tx, rx) = watch::channel(Arc::new(Heartbeats::default()));
    let sink = BetterStackHeartbeat::new(reqwest::Client::new(), rx);
    let t = target(vec![SinkKind::Betterstack]);
    sink.report_state(&t, &state(Health::Up, None))
        .await
        .unwrap(); // 无 URL，跳过
    let mut hb = Heartbeats::default();
    hb.urls.entry(svc()).or_default().insert(
        SinkKind::Betterstack,
        SecretString::new(format!("{}/new/", server.uri())),
    );
    tx.send(Arc::new(hb)).unwrap();
    sink.report_state(&t, &state(Health::Up, None))
        .await
        .unwrap();
}

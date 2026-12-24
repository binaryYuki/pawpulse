//! gatus sink 测试：全部指向 wiremock，不访问真实端点。

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use pawpulse::model::*;
use pawpulse::sink::GatusHeartbeat;
use pawpulse::sink::gatus::MAX_ERROR_BYTES;
use tokio::sync::watch;
use wiremock::matchers::{header, method, path, query_param, query_param_is_missing};
use wiremock::{Mock, MockServer, ResponseTemplate};

const TOKEN: &str = "gatus-supersecret";
const PUSH_PATH: &str = "/api/v1/endpoints/pawpulse_mx-space-mx-server/external";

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

fn heartbeats_with(url: Option<String>, token: Option<&str>) -> watch::Receiver<Arc<Heartbeats>> {
    let mut hb = Heartbeats::default();
    if let Some(url) = url {
        hb.urls
            .entry(svc())
            .or_default()
            .insert(SinkKind::Gatus, SecretString::new(url));
    }
    hb.gatus = token.map(|t| GatusSettings {
        token: SecretString::new(t),
    });
    let (tx, rx) = watch::channel(Arc::new(hb));
    std::mem::forget(tx); // 保持通道存活
    rx
}

fn gatus_with(url: Option<String>, token: Option<&str>) -> GatusHeartbeat {
    GatusHeartbeat::new(reqwest::Client::new(), heartbeats_with(url, token))
        .with_retry_base(Duration::from_millis(5))
}

fn gatus(server: &MockServer) -> GatusHeartbeat {
    gatus_with(Some(format!("{}{PUSH_PATH}", server.uri())), Some(TOKEN))
}

async fn request_count(server: &MockServer) -> usize {
    server
        .received_requests()
        .await
        .map(|r| r.len())
        .unwrap_or(0)
}

#[tokio::test]
async fn up_posts_success_with_bearer_token() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(PUSH_PATH))
        .and(query_param("success", "true"))
        .and(query_param_is_missing("error"))
        .and(header("authorization", format!("Bearer {TOKEN}").as_str()))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    let r = gatus(&server)
        .report_state(&target(vec![SinkKind::Gatus]), &state(Health::Up, None))
        .await;
    assert!(r.is_ok(), "{r:?}");
}

#[tokio::test]
async fn down_posts_failure_with_encoded_reason() {
    let server = MockServer::start().await;
    // query_param 比较的是解码后的值：空格、逗号、斜杠和中文都要原样回来。
    Mock::given(method("POST"))
        .and(path(PUSH_PATH))
        .and(query_param("success", "false"))
        .and(query_param("error", "HTTP 500, ready 0/1 & 节点不可达"))
        .and(header("authorization", format!("Bearer {TOKEN}").as_str()))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    let r = gatus(&server)
        .report_state(
            &target(vec![SinkKind::Gatus]),
            &state(Health::Down, Some("HTTP 500, ready 0/1 & 节点不可达")),
        )
        .await;
    assert!(r.is_ok(), "{r:?}");
}

#[tokio::test]
async fn down_without_reason_sends_no_error_param() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(PUSH_PATH))
        .and(query_param("success", "false"))
        .and(query_param_is_missing("error"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    gatus(&server)
        .report_state(&target(vec![SinkKind::Gatus]), &state(Health::Down, None))
        .await
        .unwrap();
}

#[tokio::test]
async fn unknown_or_unlisted_sends_nothing() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    let sink = gatus(&server);
    sink.report_state(
        &target(vec![SinkKind::Gatus]),
        &state(Health::Unknown, None),
    )
    .await
    .unwrap();
    // target 没选 gatus
    sink.report_state(
        &target(vec![SinkKind::Betterstack]),
        &state(Health::Down, Some("x")),
    )
    .await
    .unwrap();
    // 心跳文件里没有这个 service 的 gatus URL：只记 warn，不报错
    gatus_with(None, Some(TOKEN))
        .report_state(&target(vec![SinkKind::Gatus]), &state(Health::Up, None))
        .await
        .unwrap();
    assert_eq!(request_count(&server).await, 0);
}

#[tokio::test]
async fn missing_token_is_an_error_and_sends_nothing() {
    let server = MockServer::start().await;
    let url = format!("{}{PUSH_PATH}", server.uri());
    let err = gatus_with(Some(url.clone()), None)
        .report_state(&target(vec![SinkKind::Gatus]), &state(Health::Up, None))
        .await
        .unwrap_err();
    assert_eq!(err.sink, "gatus");
    assert_eq!(err.status, None);
    assert!(err.message.contains("gatus.token"), "{}", err.message);
    assert!(!err.to_string().contains(&url));
    assert_eq!(request_count(&server).await, 0);
}

#[tokio::test]
async fn invalid_url_is_an_error_that_leaks_nothing() {
    let secret_url = format!("not a url {TOKEN}");
    let err = gatus_with(Some(secret_url), Some(TOKEN))
        .report_state(&target(vec![SinkKind::Gatus]), &state(Health::Up, None))
        .await
        .unwrap_err();
    assert_eq!(err.status, None);
    let shown = format!("{err} {err:?}");
    assert!(!shown.contains(TOKEN), "{shown}");
}

#[tokio::test]
async fn rejected_token_is_not_retried_and_not_leaked() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(401))
        .expect(1)
        .mount(&server)
        .await;
    let err = gatus(&server)
        .report_state(&target(vec![SinkKind::Gatus]), &state(Health::Up, None))
        .await
        .unwrap_err();
    assert_eq!(err.status, Some(401));
    let shown = format!("{err} {err:?}");
    assert!(!shown.contains(TOKEN), "{shown}");
    assert!(!shown.contains(PUSH_PATH), "{shown}");
}

#[tokio::test]
async fn server_error_is_retried() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(503))
        .up_to_n_times(2)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(query_param("success", "true"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    gatus(&server)
        .report_state(&target(vec![SinkKind::Gatus]), &state(Health::Up, None))
        .await
        .unwrap();
    assert_eq!(request_count(&server).await, 3);
}

#[tokio::test]
async fn long_reason_is_truncated_on_char_boundary() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    let reason = "界".repeat(1000); // 3000 字节
    gatus(&server)
        .report_state(
            &target(vec![SinkKind::Gatus]),
            &state(Health::Down, Some(&reason)),
        )
        .await
        .unwrap();
    let reqs = server.received_requests().await.unwrap();
    assert_eq!(reqs.len(), 1);
    let error = reqs[0]
        .url
        .query_pairs()
        .find(|(k, _)| k == "error")
        .map(|(_, v)| v.into_owned())
        .expect("error 参数");
    assert!(error.len() <= MAX_ERROR_BYTES && !error.is_empty());
    assert!(error.chars().all(|c| c == '界'));
}

#[tokio::test]
async fn reload_picks_up_url_and_token() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/new"))
        .and(header("authorization", "Bearer rotated"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    let (tx, rx) = watch::channel(Arc::new(Heartbeats::default()));
    let sink = GatusHeartbeat::new(reqwest::Client::new(), rx);
    let t = target(vec![SinkKind::Gatus]);
    sink.report_state(&t, &state(Health::Up, None))
        .await
        .unwrap(); // 无 URL，跳过
    let mut hb = Heartbeats::default();
    hb.urls.entry(svc()).or_default().insert(
        SinkKind::Gatus,
        SecretString::new(format!("{}/new", server.uri())),
    );
    hb.gatus = Some(GatusSettings {
        token: SecretString::new("rotated"),
    });
    tx.send(Arc::new(hb)).unwrap();
    sink.report_state(&t, &state(Health::Up, None))
        .await
        .unwrap();
}

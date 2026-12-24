//! 指标 sink 测试：全部指向 wiremock。

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use pawpulse::model::*;
use pawpulse::sink::{BetterStackMetrics, build_sinks};
use tokio::sync::watch;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn sink_for(server: Option<&MockServer>) -> (BetterStackMetrics, watch::Sender<Arc<Heartbeats>>) {
    let hb = Heartbeats {
        metrics: server.map(|s| MetricsEndpoint {
            host: s.uri(),
            token: SecretString::new("tok-metrics"),
        }),
        ..Default::default()
    };
    let (tx, rx) = watch::channel(Arc::new(hb));
    (BetterStackMetrics::new(reqwest::Client::new(), rx), tx)
}

fn sample(name: &'static str, kind: MetricKind, value: f64) -> Sample {
    let mut tags = Tags::new();
    tags.insert("cluster", "cluster1".into());
    tags.insert("node", "n1".into());
    Sample {
        name,
        kind,
        value,
        tags,
        at: SystemTime::now(),
    }
}

fn many(n: usize) -> Vec<Sample> {
    (0..n)
        .map(|i| sample("pawpulse_probe_up", MetricKind::Gauge, i as f64))
        .collect()
}

async fn bodies(server: &MockServer) -> Vec<String> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|r| String::from_utf8(r.body.clone()).unwrap())
        .collect()
}

#[tokio::test]
async fn one_batch_one_post_with_f1_format() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/metrics"))
        .and(header("authorization", "Bearer tok-metrics"))
        .and(header("content-type", "application/x-ndjson"))
        .respond_with(ResponseTemplate::new(202))
        .expect(1)
        .mount(&server)
        .await;
    let (sink, _tx) = sink_for(Some(&server));
    sink.push_samples(&[
        sample("pawpulse_probe_up", MetricKind::Gauge, 1.0),
        sample("pawpulse_target_restarts_total", MetricKind::Counter, 3.0),
    ])
    .await
    .unwrap();
    assert_eq!(sink.buffered(), 2); // 未满 500 不发
    sink.flush().await.unwrap();
    assert_eq!(sink.buffered(), 0);

    let b = bodies(&server).await;
    let lines: Vec<serde_json::Value> = b[0]
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0]["name"], "pawpulse_probe_up");
    assert_eq!(lines[0]["gauge"]["value"], 1.0);
    assert!(lines[0].get("counter").is_none());
    assert_eq!(lines[0]["tags"]["cluster"], "cluster1");
    assert!(lines[0]["dt"].is_u64());
    assert_eq!(lines[1]["counter"]["value"], 3.0);
    assert!(lines[1].get("gauge").is_none());
}

#[tokio::test]
async fn reaching_500_triggers_send() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(202))
        .expect(1)
        .mount(&server)
        .await;
    let (sink, _tx) = sink_for(Some(&server));
    sink.push_samples(&many(500)).await.unwrap();
    assert_eq!(sink.buffered(), 0);
    assert_eq!(bodies(&server).await[0].lines().count(), 500);
}

#[tokio::test]
async fn server_error_retains_then_resends() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(503))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(202))
        .with_priority(2)
        .mount(&server)
        .await;
    let (sink, _tx) = sink_for(Some(&server));
    sink.push_samples(&many(3)).await.unwrap();
    let err = sink.flush().await.unwrap_err();
    assert_eq!(err.status, Some(503));
    assert_eq!(sink.buffered(), 3);
    sink.flush().await.unwrap();
    assert_eq!(sink.buffered(), 0);
    assert_eq!(bodies(&server).await.len(), 2);
    assert_eq!(sink.dropped(), 0);
}

#[tokio::test]
async fn forbidden_discards_without_retry() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(403))
        .expect(1)
        .mount(&server)
        .await;
    let (sink, _tx) = sink_for(Some(&server));
    sink.push_samples(&many(4)).await.unwrap();
    let err = sink.flush().await.unwrap_err();
    assert_eq!(err.status, Some(403));
    assert!(!format!("{err}").contains("tok-metrics"));
    assert_eq!(sink.buffered(), 0);
    assert_eq!(sink.dropped(), 4);
}

#[tokio::test]
async fn payload_too_large_splits_in_half() {
    let server = MockServer::start().await;
    // 第一次（整批 4 条）返回 413，之后成功
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(413))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(202))
        .with_priority(2)
        .mount(&server)
        .await;
    let (sink, _tx) = sink_for(Some(&server));
    sink.push_samples(&many(4)).await.unwrap();
    sink.flush().await.unwrap();
    let b = bodies(&server).await;
    assert_eq!(b.len(), 3);
    assert_eq!(b[0].lines().count(), 4);
    assert_eq!(b[1].lines().count(), 2);
    assert_eq!(b[2].lines().count(), 2);
    assert_eq!(sink.buffered(), 0);
    assert_eq!(sink.dropped(), 0);
}

#[tokio::test]
async fn buffer_overflow_drops_oldest_and_counts() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;
    let (sink, _tx) = sink_for(Some(&server));
    // 一次塞 10_100 条：达到 500 会触发发送（503，保留），最终缓冲应恰为 10_000 条
    sink.push_samples(&many(10_100)).await.ok();
    assert_eq!(sink.buffered(), 10_000);
    assert_eq!(sink.dropped(), 100);
}

#[tokio::test]
async fn expired_samples_are_dropped() {
    let server = MockServer::start().await;
    let (sink, _tx) = sink_for(Some(&server));
    let mut old = sample("pawpulse_probe_up", MetricKind::Gauge, 1.0);
    old.at = SystemTime::now() - Duration::from_secs(600);
    sink.push_samples(&[old]).await.unwrap();
    assert_eq!(sink.buffered(), 0);
    assert_eq!(sink.dropped(), 1);
}

#[tokio::test]
async fn no_metrics_config_is_noop() {
    let server = MockServer::start().await;
    let (sink, _tx) = sink_for(None);
    sink.push_samples(&many(600)).await.unwrap();
    sink.flush().await.unwrap();
    assert_eq!(sink.buffered(), 0);
    assert_eq!(server.received_requests().await.unwrap().len(), 0);
}

#[tokio::test]
async fn build_sinks_assembles_expected_sinks() {
    // 不发请求，仅验证 build_sinks 的装配
    let (tx, rx) = watch::channel(Arc::new(Heartbeats::default()));
    let (sinks, metrics) = build_sinks(reqwest::Client::new(), rx);
    drop(tx);
    let names: Vec<_> = sinks.iter().map(|s| s.name()).collect();
    assert_eq!(names, ["betterstack", "pulsetic", "gatus"]);
    assert_eq!(metrics.dropped(), 0);
}

#[tokio::test]
async fn tag_keys_are_within_contract() {
    // 契约 §5 允许的 tag 键
    let allowed: BTreeSet<&str> = [
        "cluster",
        "node",
        "namespace",
        "service",
        "endpoint",
        "phase",
        "window",
        "resource",
        "kind",
        "state",
        "direction",
    ]
    .into_iter()
    .collect();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(202))
        .mount(&server)
        .await;
    let (sink, _tx) = sink_for(Some(&server));
    let mut s = sample("pawpulse_probe_duration_seconds", MetricKind::Gauge, 0.1);
    for k in ["namespace", "service", "endpoint", "phase"] {
        s.tags.insert(k, "x".into());
    }
    sink.push_samples(&[s]).await.unwrap();
    sink.flush().await.unwrap();
    for body in bodies(&server).await {
        for line in body.lines() {
            let v: serde_json::Value = serde_json::from_str(line).unwrap();
            for k in v["tags"].as_object().unwrap().keys() {
                assert!(allowed.contains(k.as_str()), "未在契约中的 tag: {k}");
                assert!(k != "pod" && k != "ip");
            }
        }
    }
}

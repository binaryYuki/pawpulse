//! 首页在 Pod 里按 `s` / `l` 时的 API 请求，用 wiremock 冒充 apiserver。

use pawpulse::cli::remote::{api_logs, api_status};
use serde_json::json;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const PODS: &str = "/api/v1/namespaces/pawpulse/pods";
const SETS: &str = "/apis/apps/v1/namespaces/pawpulse/daemonsets";

async fn server() -> (MockServer, kube::Client) {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    pawpulse::i18n::set(pawpulse::i18n::Lang::Cn);
    let server = MockServer::start().await;
    let config = kube::Config::new(server.uri().parse().unwrap());
    let client = kube::Client::try_from(config).unwrap();
    let pod = |name: &str, node: &str, ready: bool, state: serde_json::Value| {
        json!({
            "metadata": { "name": name, "creationTimestamp": "2026-12-01T00:00:00Z" },
            "spec": { "nodeName": node, "containers": [{ "name": "pawpulse" }] },
            "status": { "phase": "Running", "containerStatuses": [{
                "name": "pawpulse", "image": "x", "imageID": "x",
                "ready": ready, "restartCount": 7, "state": state,
            }] },
        })
    };
    let pods = json!({ "apiVersion": "v1", "kind": "PodList", "metadata": {}, "items": [
        pod("pawpulse-b", "node-b", false, json!({ "waiting": { "reason": "CrashLoopBackOff" } })),
        pod("pawpulse-a", "node-a", true, json!({ "running": {} })),
    ] });
    Mock::given(method("GET"))
        .and(path(PODS))
        .and(query_param(
            "labelSelector",
            "app.kubernetes.io/name=pawpulse",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(pods))
        .mount(&server)
        .await;
    (server, client)
}

fn forbidden() -> ResponseTemplate {
    ResponseTemplate::new(403).set_body_json(json!({
        "apiVersion": "v1", "kind": "Status", "metadata": {}, "status": "Failure",
        "message": "denied by rbac", "reason": "Forbidden", "code": 403,
    }))
}

async fn mount(server: &MockServer, at: &str, response: ResponseTemplate) {
    Mock::given(method("GET"))
        .and(path(at))
        .respond_with(response)
        .mount(server)
        .await;
}

#[tokio::test]
async fn status_lists_the_daemonset_and_pods_by_node() {
    let (server, client) = server().await;
    let sets = json!({ "apiVersion": "apps/v1", "kind": "DaemonSetList", "metadata": {}, "items": [{
        "metadata": { "name": "pawpulse" },
        "status": { "currentNumberScheduled": 2, "desiredNumberScheduled": 2,
                    "numberMisscheduled": 0, "numberReady": 1, "updatedNumberScheduled": 2,
                    "numberAvailable": 1 },
    }] });
    mount(
        &server,
        SETS,
        ResponseTemplate::new(200).set_body_json(sets),
    )
    .await;

    let result = api_status(&client, "pawpulse").await;
    println!("{}", result.lines.join("\n"));
    assert!(result.ok);
    assert!(result.lines[0].contains("就绪 1/2"));
    assert!(result.lines[2].starts_with("NODE"));
    assert!(result.lines[3].starts_with("node-a  pawpulse-a  1/1"));
    assert!(result.lines[4].contains("0/1") && result.lines[4].contains("CrashLoopBackOff"));
}

#[tokio::test]
async fn status_still_shows_pods_when_daemonsets_are_forbidden() {
    let (server, client) = server().await;
    mount(&server, SETS, forbidden()).await;
    let result = api_status(&client, "pawpulse").await;
    assert!(!result.ok);
    assert!(result.lines[0].contains("role.yaml"));
    assert!(result.lines.iter().any(|l| l.contains("pawpulse-a")));
}

#[tokio::test]
async fn logs_are_merged_by_time_and_errors_come_last() {
    let (server, client) = server().await;
    let log = |s: &str| ResponseTemplate::new(200).set_body_string(s);
    let a = format!("{PODS}/pawpulse-a/log");
    let b = format!("{PODS}/pawpulse-b/log");
    mount(
        &server,
        &a,
        log("2026-12-24T01:00:00Z one\n2026-12-24T01:00:02Z three\n"),
    )
    .await;
    mount(&server, &b, log("2026-12-24T01:00:00.5Z two\n")).await;
    let result = api_logs(&client, "pawpulse").await;
    assert!(result.ok);
    assert_eq!(
        result.lines,
        ["[pawpulse-a] one", "[pawpulse-b] two", "[pawpulse-a] three"]
    );

    server.reset().await;
    let (server, client) = self::server().await;
    mount(&server, &a, log("2026-12-24T01:00:00Z one\n")).await;
    mount(&server, &b, forbidden()).await;
    let result = api_logs(&client, "pawpulse").await;
    assert!(!result.ok);
    assert_eq!(result.lines[0], "[pawpulse-a] one");
    assert!(result.lines[1].starts_with("pawpulse-b") && result.lines[1].contains("role.yaml"));
}

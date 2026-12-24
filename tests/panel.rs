//! 管理面板与 tunnel：纯函数，以及起一个真实监听端口走 HTTP 的登录 / 访问控制 / 读写配置。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use pawpulse::cli::check::{Emit, Item, Level};
use pawpulse::cli::tunnel::{
    Mode, cloudflared_asset, find_quick_url, login_url, normalize_hostname, normalize_token,
    parse_tunnel_config, render_panel_unit, render_tunnel_env, render_tunnel_unit,
};
use pawpulse::config::{parse_heartbeats, parse_targets, render_heartbeats};
use pawpulse::model::{ServiceRef, SinkKind};
use pawpulse::panel::api::{build_report, mask_url, parse_journal, plan_heartbeat, plan_targets};
use pawpulse::panel::auth::{
    LOGIN_TTL, SESSION_TTL, Sessions, Throttle, consume_login_token, issue_login_token,
    render_login_record, unix_now, verify_login_record,
};
use pawpulse::panel::{AppState, router};

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("pawpulse-panel-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// ---------------------------------------------------------------------------
// tunnel 的纯函数
// ---------------------------------------------------------------------------

/// 形似 Cloudflare tunnel token 的假值。运行时拼出来，免得源码里出现一整串像密钥的字面量。
fn fake_token() -> String {
    format!("eyJ{}", "Abc123".repeat(12))
}

#[test]
fn token_accepts_bare_value_or_whole_install_command() {
    let token = fake_token();
    let token = token.as_str();
    assert_eq!(normalize_token(token).unwrap(), token);
    assert_eq!(
        normalize_token(&format!("  sudo cloudflared service install {token}\n")).unwrap(),
        token
    );
    assert!(normalize_token("").is_err());
    assert!(normalize_token("short").is_err());
    // 值会原样写进 systemd 的环境文件，不能带引号、换行之外的怪字符。
    assert!(normalize_token(&format!("{token}\"; rm -rf /")).is_err());
    assert!(normalize_token(&format!("{token}$(id)")).is_err());
}

#[test]
fn hostname_is_normalized_and_validated() {
    assert_eq!(
        normalize_hostname(" https://PawPulse.Example.com/login ").unwrap(),
        "pawpulse.example.com"
    );
    for bad in [
        "",
        "localhost",
        "a b.example.com",
        "-x.example.com",
        "x..com",
        "a.com;id",
    ] {
        assert!(normalize_hostname(bad).is_err(), "{bad} 应该被拒绝");
    }
}

#[test]
fn tunnel_env_round_trips_without_exposing_token_in_config() {
    let listen = "127.0.0.1:7781".parse().unwrap();
    let token = fake_token();
    let text = render_tunnel_env(Mode::Token, Some(&token), Some("p.example.com"), listen);
    assert!(text.contains(&format!("TUNNEL_TOKEN={token}\n")));
    let config = parse_tunnel_config(&text).unwrap();
    assert_eq!(config.mode, Mode::Token);
    assert_eq!(config.hostname.as_deref(), Some("p.example.com"));
    assert_eq!(config.listen, "127.0.0.1:7781");

    let quick = render_tunnel_env(Mode::Quick, None, None, listen);
    assert!(!quick.contains("TUNNEL_TOKEN"));
    assert_eq!(parse_tunnel_config(&quick).unwrap().mode, Mode::Quick);
    assert!(parse_tunnel_config("# 空文件\n").is_none());
}

#[test]
fn units_keep_panel_local_and_cloudflared_unprivileged() {
    let listen = "127.0.0.1:7781".parse().unwrap();
    let panel = render_panel_unit(
        "/usr/local/bin/pawpulse",
        "/etc/pawpulse/tunnel.env",
        "/etc/pawpulse",
    );
    assert!(panel.contains("ExecStart=/usr/local/bin/pawpulse panel\n"));
    assert!(panel.contains("ProtectSystem=strict\n"));
    assert!(panel.contains("ReadWritePaths=/etc/pawpulse\n"));
    // 守护进程能读到的 kubeconfig（常在 /root 下），面板也必须读得到。
    assert!(panel.contains("ProtectHome=read-only\n"));

    let token = render_tunnel_unit(
        "/usr/local/bin/cloudflared",
        "/etc/pawpulse/tunnel.env",
        Mode::Token,
        listen,
    );
    assert!(token.contains("ExecStart=/usr/local/bin/cloudflared tunnel --no-autoupdate run\n"));
    // token 只经环境文件传入，不能出现在单元文件或命令行里。
    assert!(!token.contains("eyJ"));
    assert!(token.contains("DynamicUser=true\n"));
    assert!(token.contains("CapabilityBoundingSet=\n"));
    assert!(token.contains("Wants=pawpulse-panel.service\n"));

    let quick = render_tunnel_unit(
        "/usr/local/bin/cloudflared",
        "/etc/pawpulse/tunnel.env",
        Mode::Quick,
        listen,
    );
    assert!(quick.contains("--url http://127.0.0.1:7781\n"));
}

#[test]
fn quick_url_is_found_in_cloudflared_log_and_latest_wins() {
    let log = "\
2026-12-04T10:00:00Z INF Requesting new quick Tunnel on trycloudflare.com...
2026-12-04T10:00:01Z INF +--------------------------------------------------------+
2026-12-04T10:00:01Z INF |  https://old-words-here.trycloudflare.com               |
2026-12-04T10:05:01Z INF |  https://fresh-blue-cat-42.trycloudflare.com            |
2026-12-04T10:05:02Z INF Registered tunnel connection";
    assert_eq!(
        find_quick_url(log).as_deref(),
        Some("https://fresh-blue-cat-42.trycloudflare.com")
    );
    assert_eq!(
        find_quick_url("INF Thank you for trying Cloudflare Tunnel. https://www.cloudflare.com/"),
        None
    );
    // 只认 trycloudflare.com 的直接子域，别的域名里夹带这个后缀不算。
    assert_eq!(
        find_quick_url("https://evil.example/.trycloudflare.com"),
        None
    );
}

#[test]
fn login_url_puts_token_in_fragment() {
    assert_eq!(
        login_url("https://p.example.com/", "abc"),
        "https://p.example.com/login#abc"
    );
}

#[test]
fn cloudflared_asset_only_for_supported_platforms() {
    assert_eq!(
        cloudflared_asset("linux", "x86_64"),
        Some("cloudflared-linux-amd64")
    );
    assert_eq!(
        cloudflared_asset("linux", "aarch64"),
        Some("cloudflared-linux-arm64")
    );
    assert_eq!(cloudflared_asset("macos", "aarch64"), None);
}

// ---------------------------------------------------------------------------
// 登录 token 与会话
// ---------------------------------------------------------------------------

#[test]
fn login_record_stores_hash_only_and_expires() {
    let record = render_login_record("secret-token", 1000);
    assert!(!record.contains("secret-token"));
    assert!(verify_login_record(&record, "secret-token", 999));
    assert!(
        !verify_login_record(&record, "secret-token", 1000),
        "到期即失效"
    );
    assert!(!verify_login_record(&record, "other", 999));
    assert!(!verify_login_record("", "secret-token", 0));
    assert!(!verify_login_record("garbage", "secret-token", 0));
}

#[test]
fn login_token_can_be_consumed_exactly_once() {
    let dir = TempDir::new("once");
    let file = dir.path("panel-login");
    let token = issue_login_token(&file).unwrap();
    assert_eq!(token.len(), 64);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    let now = unix_now();
    assert!(!consume_login_token(&file, "wrong", now));
    assert!(file.exists(), "猜错不应该作废真正的 token");
    assert!(
        !consume_login_token(&file, &token, now + LOGIN_TTL.as_secs() + 1),
        "过期"
    );
    assert!(consume_login_token(&file, &token, now));
    assert!(!consume_login_token(&file, &token, now), "第二次必须失败");

    // 再签发一个会顶掉上一个。
    let first = issue_login_token(&file).unwrap();
    let second = issue_login_token(&file).unwrap();
    assert!(!consume_login_token(&file, &first, now));
    assert!(consume_login_token(&file, &second, now));
}

#[test]
fn sessions_expire_and_are_capped() {
    let sessions = Sessions::default();
    let t0 = Instant::now();
    let first = sessions.create(t0).unwrap();
    assert!(sessions.valid(&first, t0));
    assert!(!sessions.valid("nope", t0));
    assert!(!sessions.valid(&first, t0 + SESSION_TTL + Duration::from_secs(1)));
    for i in 1..=8 {
        sessions.create(t0 + Duration::from_secs(i)).unwrap();
    }
    assert!(!sessions.valid(&first, t0), "超过上限时最早的会话被挤掉");
    let last = sessions.create(t0 + Duration::from_secs(60)).unwrap();
    sessions.revoke(&last);
    assert!(!sessions.valid(&last, t0));
}

#[test]
fn throttle_blocks_after_repeated_failures_then_recovers() {
    let throttle = Throttle::default();
    let t0 = Instant::now();
    for _ in 0..10 {
        assert!(throttle.allowed(t0));
        throttle.record_failure(t0);
    }
    assert!(!throttle.allowed(t0 + Duration::from_secs(30)));
    assert!(throttle.allowed(t0 + Duration::from_secs(61)));
}

// ---------------------------------------------------------------------------
// 配置读写的纯函数
// ---------------------------------------------------------------------------

const HEARTBEATS: &str = "\
heartbeats:
  blog/api:
    betterstack: https://uptime.betterstack.com/api/v1/heartbeat/AAAAbbbbCCCCdddd
metrics:
  betterstack:
    host: in.logs.betterstack.com
    token: metrics-token
";

const HEARTBEATS_GATUS: &str = "\
heartbeats:
  blog/api:
    gatus: https://probe.example.com/api/v1/endpoints/pawpulse_blog-api/external
gatus:
  token: gatus-token
";

#[test]
fn heartbeats_render_round_trips() {
    let hb = parse_heartbeats(HEARTBEATS).unwrap();
    assert_eq!(parse_heartbeats(&render_heartbeats(&hb)).unwrap(), hb);
    let hb = parse_heartbeats(HEARTBEATS_GATUS).unwrap();
    assert!(hb.gatus.is_some());
    assert_eq!(parse_heartbeats(&render_heartbeats(&hb)).unwrap(), hb);
    let empty = parse_heartbeats("heartbeats: {}\n").unwrap();
    assert_eq!(parse_heartbeats(&render_heartbeats(&empty)).unwrap(), empty);
}

#[test]
fn plan_heartbeat_sets_clears_and_keeps_the_rest() {
    pawpulse::i18n::set(pawpulse::i18n::Lang::Cn);
    let hb = parse_heartbeats(HEARTBEATS).unwrap();
    let text = plan_heartbeat(
        hb.clone(),
        "blog/web",
        SinkKind::Pulsetic,
        Some(" https://pulsetic.com/hb/xyz "),
    )
    .unwrap();
    let after = parse_heartbeats(&text).unwrap();
    let url = |hb: &pawpulse::model::Heartbeats, svc: &str, sink| {
        hb.url(&svc.parse().unwrap(), sink)
            .map(|u| u.expose().to_owned())
    };
    assert_eq!(
        url(&after, "blog/web", SinkKind::Pulsetic).as_deref(),
        Some("https://pulsetic.com/hb/xyz")
    );
    assert!(
        url(&after, "blog/api", SinkKind::Betterstack).is_some(),
        "别的条目要保留"
    );
    assert_eq!(after.metrics, hb.metrics, "指标配置要保留");

    let cleared =
        parse_heartbeats(&plan_heartbeat(after, "blog/api", SinkKind::Betterstack, None).unwrap())
            .unwrap();
    assert!(url(&cleared, "blog/api", SinkKind::Betterstack).is_none());
    assert!(
        !cleared.urls.contains_key(&"blog/api".parse().unwrap()),
        "清空后不留空条目"
    );

    for bad in ["", "ftp://x.example/hb", "javascript:alert(1)", "not a url"] {
        assert!(
            plan_heartbeat(hb.clone(), "blog/api", SinkKind::Betterstack, Some(bad)).is_err(),
            "{bad}"
        );
    }
    assert!(
        plan_heartbeat(
            hb,
            "no-slash",
            SinkKind::Betterstack,
            Some("https://x.example/hb")
        )
        .is_err()
    );
}

#[test]
fn plan_scaled_to_zero_changes_one_target_and_keeps_the_file_format() {
    pawpulse::i18n::set(pawpulse::i18n::Lang::Cn);
    use pawpulse::cli::target::plan_scaled_to_zero;
    use pawpulse::model::ScaledToZero;

    let api: ServiceRef = "blog/api".parse().unwrap();
    let plain = "targets:\n  - service: blog/api\n    down_after: 2m\n    sinks: [betterstack]\n  - service: blog/web\n    sinks: [pulsetic]\n";

    // 本来就是默认值：不需要写文件。
    assert_eq!(plan_scaled_to_zero(plain, &api, ScaledToZero::Up), Ok(None));

    let down = plan_scaled_to_zero(plain, &api, ScaledToZero::Down)
        .unwrap()
        .unwrap();
    assert!(down.starts_with("targets:"), "纯 targets.yaml 保持纯的");
    let parsed = parse_targets(&down).unwrap();
    assert_eq!(parsed[0].scaled_to_zero, ScaledToZero::Down);
    assert_eq!(parsed[0].down_after.as_secs(), 120, "其它字段保留");
    assert_eq!(parsed[1].scaled_to_zero, ScaledToZero::Up, "其它条目不动");

    // 改回默认值后字段消失。
    let up = plan_scaled_to_zero(&down, &api, ScaledToZero::Up)
        .unwrap()
        .unwrap();
    assert!(!up.contains("scaled_to_zero"));

    // ConfigMap 清单保持清单，名字和 namespace 沿用。
    let manifest = pawpulse::cli::discover::render_configmap(&parsed, "my-targets", "monitoring");
    let out = plan_scaled_to_zero(&manifest, &"blog/web".parse().unwrap(), ScaledToZero::Down)
        .unwrap()
        .unwrap();
    assert!(out.contains("kind: ConfigMap"));
    assert!(out.contains("name: my-targets") && out.contains("namespace: monitoring"));
    let inner = pawpulse::config::extract_targets_yaml(&out).unwrap();
    assert!(
        parse_targets(&inner)
            .unwrap()
            .iter()
            .all(|t| t.scaled_to_zero == ScaledToZero::Down)
    );

    // 没纳管的服务、坏文件都报错。
    assert!(plan_scaled_to_zero(plain, &"blog/nope".parse().unwrap(), ScaledToZero::Down).is_err());
    assert!(plan_scaled_to_zero("targets: 3", &api, ScaledToZero::Down).is_err());
}

#[test]
fn mask_hides_the_secret_part() {
    let masked = mask_url("https://uptime.betterstack.com/api/v1/heartbeat/AAAAbbbbCCCCdddd");
    assert_eq!(masked, "uptime.betterstack.com/…dddd");
    assert!(!masked.contains("AAAAbbbb"));
}

#[test]
fn plan_targets_rejects_bad_input() {
    pawpulse::i18n::set(pawpulse::i18n::Lang::Cn);
    let snapshot = HashMap::new();
    let sinks = [SinkKind::Betterstack];
    assert!(
        plan_targets(&snapshot, &["blog/api".into()], &[], &[]).is_err(),
        "必须选 sink"
    );
    assert!(plan_targets(&snapshot, &["no-slash".into()], &sinks, &[]).is_err());
    assert!(
        plan_targets(&snapshot, &["blog/api".into()], &sinks, &[]).is_err(),
        "集群里没有的服务"
    );
    let (text, count) = plan_targets(&snapshot, &[], &sinks, &[]).unwrap();
    assert_eq!((text.as_str(), count), ("targets: []\n", 0));
}

#[test]
fn check_report_groups_items_and_counts_failures() {
    pawpulse::i18n::set(pawpulse::i18n::Lang::Cn);
    let report = build_report(vec![
        Emit::Section("环境"),
        Emit::Item(Item::new(Level::Ok, "a")),
        Emit::Section("配置"),
        Emit::Note("路径".into()),
        Emit::Item(Item::new(Level::Fail, "b")),
        Emit::Item(Item::new(Level::Warn, "c")),
    ]);
    let json = serde_json::to_value(&report).unwrap();
    assert_eq!(json["failed"], 1);
    assert_eq!(json["sections"][0]["title"], "环境");
    assert_eq!(json["sections"][1]["items"][0]["level"], "info");
    assert_eq!(json["sections"][1]["items"][1]["level"], "fail");
}

#[test]
fn journal_output_is_split_into_lines_and_cursor() {
    let page = serde_json::to_value(parse_journal(
        "2026-12-04T01:00:00+0000 node pawpulse[1]: a\n2026-12-04T01:00:01+0000 node pawpulse[1]: b\n-- cursor: s=abc;i=1f\n",
        None,
    ))
    .unwrap();
    assert_eq!(page["lines"].as_array().unwrap().len(), 2);
    assert_eq!(page["cursor"], "s=abc;i=1f");
    // 没有新日志：journalctl 什么都不打印，游标沿用上一次的。
    let idle = serde_json::to_value(parse_journal("", Some("s=abc;i=1f".into()))).unwrap();
    assert_eq!(idle["lines"].as_array().unwrap().len(), 0);
    assert_eq!(idle["cursor"], "s=abc;i=1f");
    let none = serde_json::to_value(parse_journal("-- No entries --\n", None)).unwrap();
    assert_eq!(none["lines"].as_array().unwrap().len(), 0);
}

// ---------------------------------------------------------------------------
// HTTP：登录、访问控制、读写
// ---------------------------------------------------------------------------

struct Panel {
    base: String,
    dir: TempDir,
    client: reqwest::Client,
}

impl Panel {
    async fn start(name: &str) -> Self {
        pawpulse::i18n::set(pawpulse::i18n::Lang::Cn);
        let dir = TempDir::new(name);
        std::fs::write(
            dir.path("pawpulse.env"),
            format!(
                "CLUSTER=test\nNODE_NAME=node-1\nKUBECONFIG={}\nTARGETS_FILE={}\nHEARTBEATS_FILE={}\n",
                dir.path("no-such-kubeconfig").display(),
                dir.path("targets.yaml").display(),
                dir.path("heartbeats.yaml").display(),
            ),
        )
        .unwrap();
        std::fs::write(
            dir.path("targets.yaml"),
            "targets:\n  - service: blog/api\n    sinks: [betterstack]\n",
        )
        .unwrap();
        let state = Arc::new(AppState::new(
            dir.path("pawpulse.env"),
            dir.path("panel-login"),
        ));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
        Self {
            base,
            dir,
            client: reqwest::Client::new(),
        }
    }

    fn login_file(&self) -> PathBuf {
        self.dir.path("panel-login")
    }

    fn post(&self, path: &str) -> reqwest::RequestBuilder {
        self.client
            .post(format!("{}{path}", self.base))
            .header("X-PawPulse-CSRF", "1")
    }

    /// 登录并返回 `Cookie` 请求头的值。
    async fn login(&self) -> String {
        let token = issue_login_token(&self.login_file()).unwrap();
        let response = self
            .post("/api/login")
            .json(&serde_json::json!({ "token": token }))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 204);
        let cookie = response.headers()["set-cookie"]
            .to_str()
            .unwrap()
            .to_owned();
        assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict"));
        assert!(!cookie.contains("Secure"), "本机 http 直连不带 Secure");
        cookie.split(';').next().unwrap().to_owned()
    }
}

#[tokio::test]
async fn api_requires_session_and_csrf_header() {
    let panel = Panel::start("guard").await;
    let get = |path: &str| panel.client.get(format!("{}{path}", panel.base)).send();

    for path in [
        "/api/overview",
        "/api/session",
        "/api/heartbeats",
        "/api/services",
        "/api/logs",
    ] {
        assert_eq!(get(path).await.unwrap().status(), 401, "{path}");
    }
    let forged = panel
        .client
        .get(format!("{}/api/overview", panel.base))
        .header("Cookie", "pawpulse_session=deadbeef")
        .send()
        .await
        .unwrap();
    assert_eq!(forged.status(), 401);

    // 没有自定义请求头的写请求一律拒绝，登录也不例外。
    let no_csrf = panel
        .client
        .post(format!("{}/api/login", panel.base))
        .json(&serde_json::json!({ "token": "x" }))
        .send()
        .await
        .unwrap();
    assert_eq!(no_csrf.status(), 403);
    assert_eq!(
        panel.post("/api/tunnel/off").send().await.unwrap().status(),
        401
    );
    assert_eq!(
        panel
            .post("/api/daemon/stop")
            .send()
            .await
            .unwrap()
            .status(),
        401
    );

    // 页面本身不需要登录；未知接口是 JSON 的 404（已登录后），而不是回落到页面。
    let page = get("/login").await.unwrap();
    assert_eq!(page.status(), 200);
    assert!(
        page.headers()["content-security-policy"]
            .to_str()
            .unwrap()
            .contains("frame-ancestors 'none'")
    );
    assert_eq!(page.headers()["x-content-type-options"], "nosniff");
    assert!(page.text().await.unwrap().contains("<div id=\"root\""));
    let js = get("/assets/app.js").await.unwrap();
    assert!(
        js.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/javascript")
    );
    assert_eq!(get("/assets/nope.js").await.unwrap().status(), 404);
}

#[tokio::test]
async fn lang_endpoint_is_public_and_other_endpoints_stay_guarded() {
    let panel = Panel::start("lang").await;
    let get = |path: &str| panel.client.get(format!("{}{path}", panel.base)).send();

    let lang = get("/api/lang").await.unwrap();
    assert_eq!(lang.status(), 200);
    let body: serde_json::Value = lang.json().await.unwrap();
    assert_eq!(body["lang"], pawpulse::i18n::lang().as_str());
    assert!(matches!(body["lang"].as_str(), Some("en" | "cn")));

    assert_eq!(get("/api/overview").await.unwrap().status(), 401);
    // 只放行 GET：别的方法仍要求会话（带了自定义头，才能确认是会话把它挡住）。
    assert_eq!(panel.post("/api/lang").send().await.unwrap().status(), 401);
}

#[tokio::test]
async fn login_token_works_once_over_http() {
    let panel = Panel::start("login").await;
    let token = issue_login_token(&panel.login_file()).unwrap();
    let attempt = |token: String| {
        panel
            .post("/api/login")
            .json(&serde_json::json!({ "token": token }))
            .send()
    };

    assert_eq!(attempt("wrong".into()).await.unwrap().status(), 401);
    // 同一个 token 并发提交：只能有一个成功。
    let results = futures::future::join_all((0..8).map(|_| attempt(token.clone()))).await;
    let ok = results
        .iter()
        .filter(|r| r.as_ref().unwrap().status() == 204)
        .count();
    assert_eq!(ok, 1);
    assert_eq!(
        attempt(token).await.unwrap().status(),
        401,
        "用过的 token 不能再用"
    );
    assert!(!panel.login_file().exists());

    // 经 tunnel（https）进来时 cookie 带 Secure。
    let token = issue_login_token(&panel.login_file()).unwrap();
    let via_tunnel = panel
        .post("/api/login")
        .header("X-Forwarded-Proto", "https")
        .json(&serde_json::json!({ "token": token }))
        .send()
        .await
        .unwrap();
    assert!(
        via_tunnel.headers()["set-cookie"]
            .to_str()
            .unwrap()
            .contains("; Secure")
    );
}

#[tokio::test]
async fn login_is_throttled_after_many_failures() {
    let panel = Panel::start("throttle").await;
    let token = issue_login_token(&panel.login_file()).unwrap();
    for _ in 0..10 {
        let r = panel
            .post("/api/login")
            .json(&serde_json::json!({ "token": "bad" }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 401);
    }
    let r = panel
        .post("/api/login")
        .json(&serde_json::json!({ "token": token }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 429);
    assert!(panel.login_file().exists(), "被限速时不消耗 token");
}

#[tokio::test]
async fn session_reads_and_writes_config_then_logout_revokes() {
    let panel = Panel::start("session").await;
    let cookie = panel.login().await;
    let get = |path: &str| {
        panel
            .client
            .get(format!("{}{path}", panel.base))
            .header("Cookie", &cookie)
            .send()
    };

    let overview: serde_json::Value = get("/api/overview").await.unwrap().json().await.unwrap();
    assert_eq!(overview["cluster"], "test");
    assert_eq!(overview["node_name"], "node-1");
    assert_eq!(overview["targets"][0]["service"], "blog/api");
    assert_eq!(overview["targets"][0]["sinks"][0]["configured"], false);
    assert_eq!(
        overview["targets"][0]["ready"],
        serde_json::Value::Null,
        "集群没连上时是 null"
    );
    assert_eq!(
        overview["heartbeats_error"],
        serde_json::Value::Null,
        "心跳文件不存在算空"
    );

    let secret = "https://uptime.betterstack.com/api/v1/heartbeat/AAAAbbbbCCCCdddd";
    let put = |body: serde_json::Value| {
        panel
            .client
            .put(format!("{}/api/heartbeats", panel.base))
            .header("Cookie", &cookie)
            .header("X-PawPulse-CSRF", "1")
            .json(&body)
            .send()
    };
    let bad =
        put(serde_json::json!({"service": "blog/api", "sink": "betterstack", "url": "ftp://x"}))
            .await
            .unwrap();
    assert_eq!(bad.status(), 400);
    let ok = put(serde_json::json!({"service": "blog/api", "sink": "betterstack", "url": secret}))
        .await
        .unwrap();
    assert_eq!(ok.status(), 204);

    let file = panel.dir.path("heartbeats.yaml");
    assert!(std::fs::read_to_string(&file).unwrap().contains(secret));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    let listed = get("/api/heartbeats").await.unwrap().text().await.unwrap();
    assert!(listed.contains("uptime.betterstack.com/…dddd"));
    assert!(
        !listed.contains("AAAAbbbb"),
        "接口不能把完整 URL 还给浏览器"
    );

    // 缩到 0 时的上报策略：默认 up，可以改成 down，改的是 targets 文件。
    assert_eq!(overview["targets"][0]["scaled_to_zero"], "up");
    let zero = |body: serde_json::Value| {
        panel
            .client
            .put(format!("{}/api/targets/scaled-to-zero", panel.base))
            .header("Cookie", &cookie)
            .header("X-PawPulse-CSRF", "1")
            .json(&body)
            .send()
    };
    let unknown = zero(serde_json::json!({"service": "blog/nope", "scaled_to_zero": "down"}))
        .await
        .unwrap();
    assert_eq!(unknown.status(), 400, "没纳管的服务不能设");
    let bad = zero(serde_json::json!({"service": "blog/api", "scaled_to_zero": "maybe"}))
        .await
        .unwrap();
    assert!(bad.status().is_client_error());
    let ok = zero(serde_json::json!({"service": "blog/api", "scaled_to_zero": "down"}))
        .await
        .unwrap();
    assert_eq!(ok.status(), 204);
    assert!(
        std::fs::read_to_string(panel.dir.path("targets.yaml"))
            .unwrap()
            .contains("scaled_to_zero: down")
    );
    let overview: serde_json::Value = get("/api/overview").await.unwrap().json().await.unwrap();
    assert_eq!(overview["targets"][0]["scaled_to_zero"], "down");

    // 集群没同步时不允许改 targets，文件保持原样。
    let targets = panel
        .client
        .put(format!("{}/api/targets", panel.base))
        .header("Cookie", &cookie)
        .header("X-PawPulse-CSRF", "1")
        .json(&serde_json::json!({"services": [], "sinks": ["betterstack"]}))
        .send()
        .await
        .unwrap();
    assert_eq!(targets.status(), 409);
    assert!(
        std::fs::read_to_string(panel.dir.path("targets.yaml"))
            .unwrap()
            .contains("blog/api")
    );

    assert_eq!(get("/api/nope").await.unwrap().status(), 404);
    let logout = panel
        .post("/api/logout")
        .header("Cookie", &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(logout.status(), 204);
    assert_eq!(get("/api/session").await.unwrap().status(), 401);
}

#[test]
fn committed_frontend_bundle_is_present() {
    // web/dist 提交在仓库里并编进二进制；这里只确认入口引用的就是固定文件名。
    let index =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("web/dist/index.html"))
            .unwrap();
    assert!(index.contains("/assets/app.js"));
    assert!(index.contains("/assets/app.css"));
}

// ---------------------------------------------------------------------------
// 仪表盘
// ---------------------------------------------------------------------------

mod dashboard {
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::time::Duration;

    use pawpulse::collect::node::NodeInputs;
    use pawpulse::model::{
        KedaScale, PodView, ScaledToZero, ServiceRef, ServiceView, SinkKind, Snapshot, Target,
        Workload,
    };
    use pawpulse::panel::dashboard::{
        HISTORY_WINDOW, History, SAMPLE_INTERVAL, Status, aggregate, classify, node_view,
    };

    fn pod(name: &str, ready: bool) -> PodView {
        PodView {
            name: name.into(),
            ip: None,
            ready,
            restarts: 0,
            oom_killed: false,
        }
    }

    fn view(service: &str, pods: Vec<PodView>, total: usize) -> ServiceView {
        ServiceView {
            service: service.parse().unwrap(),
            cluster_ip: None,
            ports: vec![],
            local_pods: pods,
            total_pods: total,
            workload: Some(Workload {
                kind: "Deployment".into(),
                name: service.split('/').nth(1).unwrap().into(),
            }),
            suggested_http: None,
            has_readiness_probe: total > 0,
            keda: None,
        }
    }

    fn snapshot(views: Vec<ServiceView>) -> Snapshot {
        Arc::new(
            views
                .into_iter()
                .map(|v| (v.service.clone(), v))
                .collect::<HashMap<ServiceRef, ServiceView>>(),
        )
    }

    fn target(service: &str) -> Target {
        Target {
            service: service.parse().unwrap(),
            probe: None,
            down_after: Duration::from_secs(90),
            scaled_to_zero: ScaledToZero::Up,
            sinks: vec![SinkKind::Betterstack],
        }
    }

    /// 全集群快照和本节点快照：`a/up` 两个都就绪；`a/half` 本节点一好一坏；`a/zero` 本节点全坏；
    /// `a/away` 的 Pod 都在别的节点；`a/idle` 被 KEDA 缩到 0；`a/empty` 没有 Pod 也没人管；
    /// `b/other` 没纳管、全坏。
    fn fixtures() -> (Snapshot, Snapshot) {
        let mut idle = view("a/idle", vec![], 0);
        idle.keda = Some(KedaScale {
            scaled_object: "idle".into(),
            zero_fault: None,
        });
        let all = snapshot(vec![
            view("a/up", vec![pod("up-1", true), pod("up-2", true)], 2),
            view("a/half", vec![pod("half-1", true), pod("half-2", false)], 2),
            view("a/zero", vec![pod("zero-1", false)], 1),
            view("a/away", vec![pod("away-1", true)], 1),
            idle.clone(),
            view("a/empty", vec![], 0),
            view("b/other", vec![pod("other-1", false)], 1),
        ]);
        let local = snapshot(vec![
            view("a/up", vec![pod("up-1", true)], 2),
            view("a/half", vec![pod("half-1", true), pod("half-2", false)], 2),
            view("a/zero", vec![pod("zero-1", false)], 1),
            view("a/away", vec![], 1),
            idle,
            view("a/empty", vec![], 0),
            view("b/other", vec![], 1),
        ]);
        (all, local)
    }

    #[test]
    fn classify_follows_the_daemon_rules() {
        let (all, local) = fixtures();
        let status = |name: &str| classify(&target(name), Some(&all), Some(&local)).0;
        assert_eq!(status("a/up"), Status::Up);
        assert_eq!(status("a/half"), Status::Degraded);
        assert_eq!(status("a/zero"), Status::Down);
        assert_eq!(status("a/away"), Status::Elsewhere);
        assert_eq!(status("a/idle"), Status::Idle);
        assert_eq!(status("a/empty"), Status::Down);
        assert_eq!(status("a/missing"), Status::Down);

        // 缩到 0 且策略是上报异常：算异常。
        let mut strict = target("a/idle");
        strict.scaled_to_zero = ScaledToZero::Down;
        assert_eq!(classify(&strict, Some(&all), Some(&local)).0, Status::Down);
        // 没同步完：不猜。
        assert_eq!(
            classify(&target("a/up"), None, Some(&local)).0,
            Status::Unknown
        );
        assert_eq!(
            classify(&target("a/up"), Some(&all), None).0,
            Status::Unknown
        );
    }

    #[test]
    fn aggregate_counts_cluster_and_lists_what_needs_attention() {
        let (all, local) = fixtures();
        let targets = ["a/up", "a/half", "a/zero", "a/idle"].map(target);
        let agg = aggregate(&targets, Some(&all), Some(&local), None);

        let totals = agg.totals.as_ref().unwrap();
        assert_eq!((totals.namespaces, totals.services), (2, 7));
        assert_eq!((totals.pods, totals.pods_ready), (7, 4));
        assert_eq!(totals.workloads["Deployment"], 7);
        assert_eq!(totals.keda, 1);

        let up = &agg.targets[0];
        assert_eq!(
            (up.ready, up.pods, up.cluster_ready, up.cluster_pods),
            (1, 1, 2, 2)
        );
        // 本节点的 Pod 排前面并打上标记。
        assert_eq!(
            up.pod_list
                .iter()
                .map(|p| (p.name.as_str(), p.local))
                .collect::<Vec<_>>(),
            [("up-1", true), ("up-2", false)]
        );
        assert!(!up.sinks[0].configured, "没有心跳文件时都算未配置");

        // 已纳管的在前、严重的在前；没纳管的只在有 Pod 没就绪时出现；正常和空闲的不出现。
        let listed: Vec<_> = agg
            .issues
            .iter()
            .map(|i| (i.service.as_str(), i.severity, i.monitored))
            .collect();
        assert_eq!(
            listed,
            [
                ("a/zero", "bad", true),
                ("a/half", "warn", true),
                ("b/other", "bad", false)
            ]
        );
        assert_eq!(agg.issues_total, 3);

        // 集群没同步：没有总数，也不编造问题。
        let blank = aggregate(&targets, None, None, None);
        assert!(blank.totals.is_none() && blank.issues.is_empty());
        assert!(blank.targets.iter().all(|t| t.status == Status::Unknown));
    }

    #[test]
    fn history_merges_runs_expires_old_segments_and_forgets_removed_targets() {
        let step = SAMPLE_INTERVAL.as_secs();
        let mut history = History::default();
        let at = |s: Status| vec![("a/up".to_owned(), s), ("a/gone".to_owned(), Status::Up)];
        history.record(1000, &at(Status::Up));
        history.record(1000 + step, &at(Status::Up));
        history.record(1000 + 2 * step, &at(Status::Down));
        let view = history.view(1000 + 2 * step);
        let up = view.series.iter().find(|s| s.service == "a/up").unwrap();
        assert_eq!(
            up.segments
                .iter()
                .map(|s| (s.from, s.to, s.status))
                .collect::<Vec<_>>(),
            [
                (1000, 1000 + step, Status::Up),
                (1000 + 2 * step, 1000 + 2 * step, Status::Down)
            ]
        );

        // 采样中断很久：另起一段，中间留空。
        let later = 1000 + 20 * step;
        history.record(later, &[("a/up".to_owned(), Status::Down)]);
        let view = history.view(later);
        assert_eq!(view.series.len(), 1, "取消纳管的服务连同历史一起丢掉");
        assert_eq!(view.series[0].segments.len(), 3);

        // 超出窗口的段被清掉。
        let far = later + HISTORY_WINDOW.as_secs() + 1;
        history.record(far, &[("a/up".to_owned(), Status::Up)]);
        let view = history.view(far);
        assert_eq!(view.series[0].segments.len(), 1);
        assert_eq!(
            (view.now, view.window_secs),
            (far, HISTORY_WINDOW.as_secs())
        );

        // 时钟往回拨：落在"未来"的旧段整条丢掉，从这一刻重新记。
        history.record(far - 600, &[("a/up".to_owned(), Status::Up)]);
        let segments = &history.view(far - 600).series[0].segments;
        assert_eq!((segments.len(), segments[0].from), (1, far - 600));
    }

    #[test]
    fn node_view_reads_what_is_there_and_leaves_the_rest_empty() {
        let inputs = NodeInputs {
            loadavg: Some("1.50 0.75 0.25 2/345 6789\n".into()),
            meminfo: Some("MemTotal: 8000000 kB\nMemAvailable: 2000000 kB\n".into()),
            pressure_cpu: Some("some avg10=12.50 avg60=1.00 avg300=0.10 total=1\n".into()),
            ..NodeInputs::default()
        };
        let node = node_view(&inputs, Some(4));
        assert_eq!(node.load, Some([1.5, 0.75, 0.25]));
        assert_eq!(node.mem_total, Some(8_000_000 * 1024));
        assert_eq!(node.mem_available, Some(2_000_000 * 1024));
        assert_eq!(node.pressure.cpu, Some(12.5));
        assert_eq!(node.pressure.io, None);
        // 非 Linux：什么都读不到，页面按"不可用"显示。
        let empty = node_view(&NodeInputs::default(), None);
        assert!(empty.load.is_none() && empty.mem_total.is_none());
    }
}

#[tokio::test]
async fn dashboard_endpoint_needs_a_session_and_reports_unsynced_cluster() {
    let panel = Panel::start("dashboard").await;
    let url = format!("{}/api/dashboard", panel.base);
    assert_eq!(panel.client.get(&url).send().await.unwrap().status(), 401);

    let cookie = panel.login().await;
    let response = panel
        .client
        .get(&url)
        .header("Cookie", cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let body: serde_json::Value = response.json().await.unwrap();
    assert_eq!(body["cluster"], "test");
    assert_eq!(body["node_name"], "node-1");
    assert!(body["totals"].is_null(), "集群没连上时没有总数");
    assert_eq!(body["targets"][0]["service"], "blog/api");
    assert_eq!(body["targets"][0]["status"], "unknown");
    assert_eq!(body["targets"][0]["sinks"][0]["sink"], "betterstack");
    assert_eq!(body["timeline"]["window_secs"], 3600);
    assert!(body["node"]["pressure"].is_object());
}

#[tokio::test]
async fn cluster_endpoint_needs_a_session_and_says_when_the_cluster_is_unreachable() {
    let panel = Panel::start("cluster").await;
    let url = format!("{}/api/cluster", panel.base);
    assert_eq!(panel.client.get(&url).send().await.unwrap().status(), 401);
    let cookie = panel.login().await;
    let response = panel
        .client
        .get(&url)
        .header("Cookie", cookie)
        .send()
        .await
        .unwrap();
    // 测试里没有连集群的任务：一直是"连接中"。
    assert_eq!(response.status(), 503);
    let body: serde_json::Value = response.json().await.unwrap();
    assert!(body["error"].as_str().unwrap().contains("集群"));
}

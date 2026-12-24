//! 首页的绘制与按键：用 TestBackend 渲染到内存缓冲区，不需要真终端。

use std::collections::HashMap;
use std::sync::Arc;

use pawpulse::cli::home::{Action, App, Cluster, Loaded, render};
use pawpulse::cli::remote::RemoteResult;
use pawpulse::cli::service::DaemonStatus;
use pawpulse::config::{parse_heartbeats, parse_targets};
use pawpulse::host::{HostEnv, Settings};
use pawpulse::model::{PodView, ServicePort, ServiceRef, ServiceView, Workload};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

fn view(ns: &str, name: &str, ready: usize, desired: usize, readiness: bool) -> ServiceView {
    ServiceView {
        total_pods: desired,
        service: ServiceRef::new(ns, name),
        cluster_ip: Some("10.43.0.1".parse().unwrap()),
        ports: vec![ServicePort {
            port: 80,
            target_port: 8080,
        }],
        local_pods: (0..desired)
            .map(|i| PodView {
                name: format!("{name}-{i}"),
                ip: None,
                ready: i < ready,
                restarts: if name == "api" { 3 } else { 0 },
                oom_killed: false,
            })
            .collect(),
        workload: Some(Workload {
            kind: "Deployment".into(),
            name: name.into(),
        }),
        suggested_http: None,
        has_readiness_probe: readiness,
        keda: None,
    }
}

fn app() -> App {
    pawpulse::i18n::set(pawpulse::i18n::Lang::Cn);
    let env = HostEnv::from_vars(HashMap::from([
        ("CLUSTER".to_owned(), "lon1".to_owned()),
        ("NODE_NAME".to_owned(), "node-a".to_owned()),
        (
            "TARGETS_FILE".to_owned(),
            "/etc/pawpulse/targets.yaml".to_owned(),
        ),
    ]));
    let mut app = App::new(Settings::resolve(env));
    app.context = Some("lon1-admin".into());
    app.daemon = Some(DaemonStatus::Active {
        since: Some("Thu 2026-12-03 22:10:01 UTC".into()),
    });
    app.targets = Loaded::Ready(
        parse_targets(
            "targets:\n  - service: blog/api\n    probe: { type: http, port: 8080, path: /healthz }\n    sinks: [betterstack, pulsetic]\n  - service: blog/web\n    sinks: [betterstack]\n  - service: db/postgres\n    probe: { type: tcp, port: 5432, mode: always }\n    sinks: [betterstack]\n  - service: old/gone\n    sinks: [betterstack]\n",
        )
        .unwrap(),
    );
    app.heartbeats = Loaded::Ready(
        parse_heartbeats(
            "heartbeats:\n  blog/api: { betterstack: 'https://a', pulsetic: 'https://b' }\n  blog/web: { betterstack: 'https://c' }\n",
        )
        .unwrap(),
    );
    let views = [
        view("blog", "api", 2, 3, true),
        view("blog", "web", 2, 2, true),
        view("db", "postgres", 0, 1, true),
        view("kube-system", "kube-dns", 1, 1, true),
        view("legacy", "cron", 1, 1, false),
        view("legacy", "empty", 0, 0, false),
    ];
    app.cluster = Cluster::Synced(Arc::new(
        views.into_iter().map(|v| (v.service.clone(), v)).collect(),
    ));
    app
}

/// 渲染一帧，返回屏幕上的文本（每行去掉行尾空白）。
fn draw(app: &mut App, width: u16, height: u16) -> String {
    pawpulse::i18n::set(pawpulse::i18n::Lang::Cn);
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| render(frame, app)).unwrap();
    let buffer = terminal.backend().buffer();
    (0..height)
        .map(|y| {
            let mut line = String::new();
            let mut x = 0;
            while x < width {
                let symbol = buffer[(x, y)].symbol();
                line.push_str(symbol);
                // 宽字符占两格，第二格是占位的空白，跳过。
                let wide = symbol.chars().next().is_some_and(|c| c as u32 >= 0x2E80);
                x += if wide { 2 } else { 1 };
            }
            line.trim_end().to_owned()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn key(app: &mut App, code: KeyCode) {
    app.on_key(KeyEvent::new(code, KeyModifiers::NONE));
}

#[test]
fn renders_status_cards_and_monitored_services() {
    let mut app = app();
    let screen = draw(&mut app, 120, 30);
    println!("{screen}");

    for expected in [
        "守护进程",
        "运行中",
        "node-a @ lon1", // 守护进程卡片
        "4 个",
        "3/5 个 URL 已填", // 配置卡片：old/gone 和 db/postgres 缺 URL
        "已连接",
        "lon1-admin",
        "6 个 Service", // 集群卡片
        "blog/api",
        "2/3",
        "重启 9",
        "http :8080/healthz",
        "db/postgres",
        "0/1",
        "tcp :5432（持续）",
        "old/gone",
        "集群里没有这个 Service",
        "纳管 4",
    ] {
        assert!(screen.contains(expected), "屏幕上应有 `{expected}`");
    }
    // 默认只列纳管的服务。
    assert!(!screen.contains("kube-dns"));
}

#[test]
fn tab_toggles_all_services_and_flags_missing_readiness_probe() {
    let mut app = app();
    key(&mut app, KeyCode::Tab);
    let screen = draw(&mut app, 120, 30);
    println!("{screen}");
    assert!(screen.contains("kube-system/kube-dns"));
    assert!(screen.contains("未配 readinessProbe"));
    assert!(screen.contains("没有后端 Pod"));
    assert!(screen.contains("全部 7"));

    key(&mut app, KeyCode::Tab);
    assert!(!draw(&mut app, 120, 30).contains("kube-dns"));
}

#[test]
fn lists_every_service_when_nothing_is_monitored_yet() {
    let mut app = app();
    app.targets = Loaded::Ready(vec![]);
    let screen = draw(&mut app, 120, 30);
    assert!(screen.contains("kube-system/kube-dns"));
    assert!(screen.contains("0 个（按 d 选择）"));
}

#[test]
fn shows_progress_and_failures_before_data_arrives() {
    let mut app = app();
    app.daemon = Some(DaemonStatus::NotInstalled);
    app.targets = Loaded::Failed("无权读取，需要 sudo".into());
    app.heartbeats = Loaded::Absent;
    app.cluster = Cluster::Failed("连接超时".into());
    let screen = draw(&mut app, 120, 30);
    println!("{screen}");
    for expected in [
        "未安装",
        "sudo pawpulse service install",
        "无权读取，需要 sudo",
        "连不上集群",
        "连接超时",
    ] {
        assert!(screen.contains(expected), "屏幕上应有 `{expected}`");
    }
}

#[test]
fn survives_tiny_and_narrow_terminals() {
    let mut app = app();
    for (w, h) in [(1, 1), (20, 5), (40, 12), (60, 19), (80, 24), (200, 60)] {
        let screen = draw(&mut app, w, h);
        assert_eq!(screen.lines().count(), h as usize);
    }
    app.show_help = true;
    for (w, h) in [(1, 1), (30, 8), (80, 24)] {
        draw(&mut app, w, h);
    }
}

#[test]
fn keys_move_selection_within_bounds_and_pick_actions() {
    let mut app = app();
    assert_eq!(app.table.selected(), Some(0));
    key(&mut app, KeyCode::Up);
    assert_eq!(app.table.selected(), Some(0));
    for _ in 0..10 {
        key(&mut app, KeyCode::Down);
    }
    assert_eq!(app.table.selected(), Some(3), "只有 4 行，停在最后一行");
    key(&mut app, KeyCode::Char('g'));
    assert_eq!(app.table.selected(), Some(0));

    // 帮助打开时，任意键只关闭帮助，不触发动作。
    key(&mut app, KeyCode::Char('?'));
    assert!(app.show_help);
    assert!(draw(&mut app, 120, 30).contains("pawpulse service install"));
    key(&mut app, KeyCode::Char('q'));
    assert!(!app.show_help);
    assert_eq!(app.action, None);

    for (code, action) in [
        (KeyCode::Char('d'), Action::Discover),
        (KeyCode::Char('c'), Action::Check),
        (KeyCode::Char('s'), Action::Status),
        (KeyCode::Char('l'), Action::Logs),
        (KeyCode::Char('q'), Action::Quit),
        (KeyCode::Esc, Action::Quit),
    ] {
        let mut app = self::app();
        key(&mut app, code);
        assert_eq!(app.action, Some(action));
    }
    let mut app = self::app();
    app.on_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert_eq!(app.action, Some(Action::Quit));
}

fn pod_app() -> App {
    let mut app = app();
    app.settings = Settings::resolve(HostEnv::from_vars(HashMap::new()));
    app.daemon = Some(DaemonStatus::Unsupported);
    app.in_pod = true;
    app
}

#[test]
fn in_a_pod_shortcuts_run_commands_and_stay_on_the_home_screen() {
    for (code, expected) in [
        ('s', "DaemonSet 状态（pawpulse）"),
        ('l', "agent 日志"),
        ('d', "pawpulse discover --dry-run"),
    ] {
        for ok in [true, false] {
            let mut app = pod_app();
            key(&mut app, KeyCode::Char(code));
            assert_eq!(app.action, None);
            let command = app.pending.take().expect("应有待执行的命令");
            assert!(command.display().starts_with(expected));
            assert!(draw(&mut app, 120, 40).contains("执行中"));

            // 没跑完时再按不会重复执行。
            key(&mut app, KeyCode::Char(code));
            assert_eq!(app.pending, None);

            let lines = vec!["命令的输出".to_owned()];
            app.finish_command(&command, RemoteResult { ok, lines });
            let screen = draw(&mut app, 120, 40);
            println!("{screen}");
            assert!(screen.contains("命令的输出"));
            assert!(screen.contains("blog/api"), "表格仍在");
            assert_eq!(app.action, None);

            // Esc 先关面板，再按才退出。
            key(&mut app, KeyCode::Esc);
            assert!(app.output.is_none());
            assert_eq!(app.action, None);
            key(&mut app, KeyCode::Esc);
            assert_eq!(app.action, Some(Action::Quit));
        }
    }
}

#[test]
fn outside_the_pod_only_status_and_logs_are_replaced() {
    let outside = || {
        let mut app = pod_app();
        app.in_pod = false;
        app.settings.env = HostEnv::default();
        app
    };
    for code in ['s', 'l'] {
        let mut app = outside();
        key(&mut app, KeyCode::Char(code));
        assert_eq!(app.action, None);
        let command = app.pending.take().unwrap();
        assert!(command.display().starts_with("kubectl -n pawpulse "));
    }
    let mut app = outside();
    key(&mut app, KeyCode::Char('d'));
    assert_eq!(app.action, Some(Action::Discover));
}

#[test]
fn output_panel_scrolls_within_bounds_and_survives_small_terminals() {
    let mut app = pod_app();
    key(&mut app, KeyCode::Char('l'));
    let command = app.pending.take().unwrap();
    let lines = (0..200)
        .map(|i| format!("line-{i:03} {}", "长".repeat(80)))
        .collect();
    app.finish_command(&command, RemoteResult { ok: true, lines });
    assert!(
        draw(&mut app, 100, 30).contains("line-199"),
        "日志先显示最新的"
    );
    for _ in 0..200 {
        key(&mut app, KeyCode::PageUp);
    }
    assert!(draw(&mut app, 100, 30).contains("line-000"));
    for (w, h) in [(1, 1), (5, 40), (20, 5), (40, 12), (80, 24)] {
        draw(&mut app, w, h);
    }
}

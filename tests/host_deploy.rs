//! 宿主机部署相关的纯函数：环境文件、systemd 单元、体检、本地 targets 文件。

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use pawpulse::cli::check::{Level, check_config};
use pawpulse::cli::service::{
    DaemonStatus, parse_systemctl_show, render_env, render_unit, upsert_env,
};
use pawpulse::config::{
    load_targets_file, parse_heartbeats, parse_targets, spawn_targets_file_watch,
};
use pawpulse::host::{HostEnv, parse_env_file};

const TARGETS: &str = "targets:\n  - service: blog/api\n    sinks: [betterstack, pulsetic]\n  - service: blog/web\n    sinks: [betterstack]\n";

#[test]
fn env_file_parses_comments_quotes_and_blanks() {
    let vars = parse_env_file(
        "# 注释\n; 也是注释\n\nCLUSTER=lon1\nNODE_NAME=\"node-a\"\nKUBECONFIG='/etc/x y.yaml'\n  LOG_FORMAT = text \n没有等号的行\n",
    );
    assert_eq!(vars["CLUSTER"], "lon1");
    assert_eq!(vars["NODE_NAME"], "node-a");
    assert_eq!(vars["KUBECONFIG"], "/etc/x y.yaml");
    assert_eq!(vars["LOG_FORMAT"], "text");
    assert_eq!(vars.len(), 4);
}

#[test]
fn host_env_treats_empty_values_as_unset() {
    let env = HostEnv::from_vars(HashMap::from([
        ("PAWPULSE_TEST_EMPTY".to_owned(), "  ".to_owned()),
        ("PAWPULSE_TEST_SET".to_owned(), "x".to_owned()),
    ]));
    assert_eq!(env.get("PAWPULSE_TEST_EMPTY"), None);
    assert_eq!(env.get("PAWPULSE_TEST_SET").as_deref(), Some("x"));
    assert_eq!(env.get("PAWPULSE_TEST_MISSING"), None);
}

#[test]
fn generated_env_file_round_trips() {
    let text = render_env("lon1", None, Path::new("/etc/rancher/k3s/k3s.yaml"));
    let vars = parse_env_file(&text);
    assert_eq!(vars["CLUSTER"], "lon1");
    assert_eq!(vars["KUBECONFIG"], "/etc/rancher/k3s/k3s.yaml");
    assert_eq!(vars["TARGETS_FILE"], "/etc/pawpulse/targets.yaml");
    assert_eq!(vars["HEARTBEATS_FILE"], "/etc/pawpulse/heartbeats.yaml");
    // 没指定节点名时留成注释，由守护进程取主机名。
    assert!(!vars.contains_key("NODE_NAME"));

    let text = render_env("lon1", Some("node-a"), Path::new("/k"));
    assert_eq!(parse_env_file(&text)["NODE_NAME"], "node-a");
}

#[test]
fn upsert_env_replaces_uncomments_or_appends() {
    let text = render_env("old", None, Path::new("/k"));

    let replaced = upsert_env(&text, "CLUSTER", "new");
    assert_eq!(parse_env_file(&replaced)["CLUSTER"], "new");
    assert_eq!(replaced.matches("CLUSTER=").count(), 1);

    // 被注释掉的 `#NODE_NAME=` 就地启用，而不是在文件末尾再加一行。
    let enabled = upsert_env(&text, "NODE_NAME", "node-a");
    assert_eq!(parse_env_file(&enabled)["NODE_NAME"], "node-a");
    assert_eq!(enabled.matches("NODE_NAME=").count(), 1);

    let appended = upsert_env(&text, "EXTRA", "1");
    assert!(appended.ends_with("EXTRA=1\n"));

    // 其它内容原样保留；前缀相同的变量不被误伤。
    assert_eq!(parse_env_file(&replaced)["KUBECONFIG"], "/k");
    let other = upsert_env("CLUSTER_ALIAS=a\n", "CLUSTER", "b");
    assert_eq!(other, "CLUSTER_ALIAS=a\nCLUSTER=b\n");
}

#[test]
fn unit_file_runs_the_agent_with_the_env_file() {
    let unit = render_unit("/usr/local/bin/pawpulse", "/etc/pawpulse/pawpulse.env");
    assert!(unit.contains("ExecStart=/usr/local/bin/pawpulse run\n"));
    assert!(unit.contains("EnvironmentFile=/etc/pawpulse/pawpulse.env\n"));
    assert!(unit.contains("Restart=always\n"));
    assert!(unit.contains("WantedBy=multi-user.target\n"));
    for section in ["[Unit]", "[Service]", "[Install]"] {
        assert_eq!(unit.matches(section).count(), 1, "{section}");
    }
    // 每个非注释、非小节行都必须是 Key=Value，否则 systemd 会忽略整行。
    for line in unit.lines().filter(|l| !l.is_empty()) {
        assert!(
            line.starts_with('#') || line.starts_with('[') || line.contains('='),
            "无法识别的行: {line}"
        );
    }
}

#[test]
fn generated_templates_only_localize_comment_lines() {
    // 注释文字按界面语言生成，其余行必须与语言无关：固定住非注释行，
    // 无论当前是哪种语言都应一致。
    let non_comment = |text: &str| -> Vec<String> {
        text.lines()
            .filter(|l| !l.starts_with('#') && !l.is_empty())
            .map(str::to_owned)
            .collect()
    };
    let env = render_env("lon1", Some("node-a"), Path::new("/k"));
    assert_eq!(
        non_comment(&env),
        [
            "CLUSTER=lon1",
            "NODE_NAME=node-a",
            "KUBECONFIG=/k",
            "TARGETS_FILE=/etc/pawpulse/targets.yaml",
            "HEARTBEATS_FILE=/etc/pawpulse/heartbeats.yaml",
            "LOG_FORMAT=text",
        ]
    );
    let unit = render_unit("/usr/local/bin/pawpulse", "/etc/pawpulse/pawpulse.env");
    let lines = non_comment(&unit);
    assert_eq!(lines.first().map(String::as_str), Some("[Unit]"));
    assert_eq!(
        lines.last().map(String::as_str),
        Some("WantedBy=multi-user.target")
    );
    assert!(lines.contains(&"MemoryMax=128M".to_owned()));
    assert!(lines.contains(&"TimeoutStopSec=15".to_owned()));
}

#[test]
fn systemctl_show_output_maps_to_status() {
    assert_eq!(
        parse_systemctl_show(
            "LoadState=loaded\nActiveState=active\nActiveEnterTimestamp=Thu 2026-12-03 22:10:01 UTC\n"
        ),
        DaemonStatus::Active {
            since: Some("Thu 2026-12-03 22:10:01 UTC".into())
        }
    );
    assert_eq!(
        parse_systemctl_show("LoadState=not-found\nActiveState=inactive\nActiveEnterTimestamp=\n"),
        DaemonStatus::NotInstalled
    );
    assert_eq!(
        parse_systemctl_show("LoadState=loaded\nActiveState=failed\n"),
        DaemonStatus::Failed
    );
    assert_eq!(
        parse_systemctl_show("LoadState=loaded\nActiveState=activating\n"),
        DaemonStatus::Inactive("activating".into())
    );
    assert_eq!(parse_systemctl_show(""), DaemonStatus::NotInstalled);
}

fn levels(items: &[pawpulse::cli::check::Item], level: Level) -> Vec<&str> {
    items
        .iter()
        .filter(|i| i.level == level)
        .map(|i| i.text.as_str())
        .collect()
}

#[test]
fn check_passes_when_every_sink_has_a_url() {
    let targets = parse_targets(TARGETS).map_err(|e| e.to_string());
    let heartbeats = parse_heartbeats(
        "heartbeats:\n  blog/api: { betterstack: 'https://a', pulsetic: 'https://b' }\n  blog/web: { betterstack: 'https://c' }\n",
    )
    .map_err(|e| e.to_string());
    let items = check_config(&targets, &heartbeats);
    assert!(levels(&items, Level::Fail).is_empty(), "{items:?}");
    assert!(levels(&items, Level::Warn).is_empty(), "{items:?}");
}

#[test]
fn check_fails_on_missing_urls_and_warns_on_orphans() {
    let targets = parse_targets(TARGETS).map_err(|e| e.to_string());
    let heartbeats = parse_heartbeats(
        "heartbeats:\n  blog/api: { betterstack: 'https://a' }\n  old/gone: { betterstack: 'https://z' }\n",
    )
    .map_err(|e| e.to_string());
    let items = check_config(&targets, &heartbeats);

    let fails = levels(&items, Level::Fail);
    assert_eq!(fails.len(), 2, "{fails:?}");
    assert!(
        fails
            .iter()
            .any(|f| f.contains("blog/api") && f.contains("pulsetic"))
    );
    assert!(
        fails
            .iter()
            .any(|f| f.contains("blog/web") && f.contains("betterstack"))
    );

    let warns = levels(&items, Level::Warn);
    assert_eq!(warns.len(), 1);
    assert!(warns[0].contains("old/gone"));
}

#[test]
fn check_fails_when_gatus_sink_has_no_token() {
    let targets = parse_targets("targets:\n  - service: blog/api\n    sinks: [gatus]\n")
        .map_err(|e| e.to_string());
    let without = parse_heartbeats("heartbeats:\n  blog/api: { gatus: 'https://g/x/external' }\n")
        .map_err(|e| e.to_string());
    let items = check_config(&targets, &without);
    let fails = levels(&items, Level::Fail);
    assert_eq!(fails.len(), 1, "{fails:?}");
    assert!(fails[0].contains("gatus.token"));

    let with = parse_heartbeats(
        "heartbeats:\n  blog/api: { gatus: 'https://g/x/external' }\ngatus: { token: t }\n",
    )
    .map_err(|e| e.to_string());
    let items = check_config(&targets, &with);
    assert!(levels(&items, Level::Fail).is_empty(), "{items:?}");
}

#[test]
fn check_reports_invalid_files_without_cross_checking() {
    let items = check_config(
        &Err("第 3 行不对".into()),
        &parse_heartbeats("heartbeats: {}").map_err(|e| e.to_string()),
    );
    let fails = levels(&items, Level::Fail);
    assert_eq!(fails.len(), 1);
    assert!(fails[0].contains("第 3 行不对"));

    let empty = check_config(
        &Ok(vec![]),
        &parse_heartbeats("heartbeats: {}").map_err(|e| e.to_string()),
    );
    assert!(levels(&empty, Level::Fail).is_empty());
    assert_eq!(levels(&empty, Level::Warn).len(), 1);
}

/// 测试用的临时目录，结束时删除。
struct TempDir(std::path::PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("pawpulse-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn targets_file_accepts_plain_yaml_and_configmap_manifest() {
    let dir = TempDir::new("formats");
    let plain = dir.0.join("plain.yaml");
    std::fs::write(&plain, TARGETS).unwrap();
    assert_eq!(load_targets_file(&plain).unwrap().len(), 2);

    let manifest = dir.0.join("cm.yaml");
    let indented: String = TARGETS.lines().map(|l| format!("    {l}\n")).collect();
    std::fs::write(
        &manifest,
        format!("apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: pawpulse-targets\ndata:\n  targets.yaml: |\n{indented}"),
    )
    .unwrap();
    assert_eq!(
        load_targets_file(&manifest).unwrap(),
        load_targets_file(&plain).unwrap()
    );

    assert!(load_targets_file(&dir.0.join("missing.yaml")).is_err());
}

#[tokio::test(start_paused = true)]
async fn targets_file_watch_loads_reloads_and_keeps_last_good() {
    let dir = TempDir::new("watch");
    let path = dir.0.join("targets.yaml");
    std::fs::write(&path, TARGETS).unwrap();

    let mut rx = spawn_targets_file_watch(path.clone());
    // 首次加载是同步的：拿到 rx 时已经有内容。
    assert_eq!(rx.borrow_and_update().len(), 2);

    // 写坏：保留上一份。
    std::fs::write(&path, "targets: [ {service: 没有斜杠} ]\n").unwrap();
    tokio::time::sleep(Duration::from_secs(25)).await;
    assert!(!rx.has_changed().unwrap());
    assert_eq!(rx.borrow().len(), 2);

    // 修好：即使 mtime 的粒度没变也会被重试到。
    std::fs::write(
        &path,
        "targets:\n  - service: blog/api\n    sinks: [betterstack]\n",
    )
    .unwrap();
    tokio::time::timeout(Duration::from_secs(25), rx.changed())
        .await
        .expect("应在两个周期内重载")
        .unwrap();
    assert_eq!(rx.borrow().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn targets_file_watch_starts_empty_when_file_is_missing() {
    let dir = TempDir::new("missing");
    let path = dir.0.join("targets.yaml");
    let mut rx = spawn_targets_file_watch(path.clone());
    assert!(rx.borrow_and_update().is_empty());

    std::fs::write(&path, TARGETS).unwrap();
    tokio::time::timeout(Duration::from_secs(25), rx.changed())
        .await
        .expect("文件出现后应被加载")
        .unwrap();
    assert_eq!(rx.borrow().len(), 2);
}

#[test]
fn settings_follow_the_env_file_exactly_when_it_exists() {
    use pawpulse::host::{IN_CLUSTER_HEARTBEATS_FILE, Settings};

    // 环境文件里没写 TARGETS_FILE：守护进程走 ConfigMap，体检也必须这么认为，
    // 不能因为约定路径上恰好有文件就改读本地文件。
    let settings = Settings::resolve(HostEnv::from_vars(HashMap::from([(
        "CLUSTER".to_owned(),
        "lon1".to_owned(),
    )])));
    assert_eq!(settings.cluster.as_deref(), Some("lon1"));
    assert_eq!(settings.targets_file, None);
    assert_eq!(settings.kubeconfig, None);
    assert_eq!(
        settings.heartbeats_file,
        Path::new(IN_CLUSTER_HEARTBEATS_FILE)
    );
    assert_eq!(
        settings.targets_source(),
        "ConfigMap pawpulse/pawpulse-targets"
    );
}

#[test]
fn env_file_wins_over_the_calling_shell() {
    // PATH 在任何测试环境里都有值；环境文件读到了就不该再看进程环境变量。
    assert!(std::env::var("PATH").is_ok());
    let env = HostEnv::from_vars(HashMap::new());
    assert_eq!(env.get("PATH"), None);
    // 没有环境文件时才退回进程环境变量。
    let env = HostEnv::load(Path::new("/nonexistent/pawpulse.env"));
    assert!(!env.loaded);
    assert!(env.get("PATH").is_some());
}

#[test]
fn find_kubeconfig_prefers_explicit_then_env_file() {
    use pawpulse::host::find_kubeconfig;

    let env = HostEnv::from_vars(HashMap::from([(
        "KUBECONFIG".to_owned(),
        "/etc/pawpulse/kubeconfig".to_owned(),
    )]));
    assert_eq!(
        find_kubeconfig(Some(Path::new("/tmp/k.yaml")), &env).as_deref(),
        Some(Path::new("/tmp/k.yaml"))
    );
    // 当前 shell 没有设置 KUBECONFIG 时，用守护进程环境文件里的那份。
    if std::env::var_os("KUBECONFIG").is_none() {
        assert_eq!(
            find_kubeconfig(None, &env).as_deref(),
            Some(Path::new("/etc/pawpulse/kubeconfig"))
        );
    }
}

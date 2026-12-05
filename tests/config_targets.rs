//! parse_targets 的解析与校验测试。

mod config_targets {

    use std::time::Duration;

    use pawpulse::config::parse_targets;
    use pawpulse::model::{ProbeKind, ProbeMode, ScaledToZero, Scheme, ServiceRef, SinkKind};

    const EXAMPLE: &str = r#"
targets:
  - service: mx-space/mx-server
    probe: { type: http, port: 2333, path: /api/v3/ping, interval: 30s }
    sinks: [betterstack, pulsetic]
  - service: yugabyte/yb-tserver
    probe: { type: tcp, port: 5433 }
    sinks: [betterstack]
"#;

    #[test]
    fn 设计稿示例可解析且默认值正确() {
        let ts = parse_targets(EXAMPLE).unwrap();
        assert_eq!(ts.len(), 2);

        let a = &ts[0];
        assert_eq!(a.service, ServiceRef::new("mx-space", "mx-server"));
        let pa = a.probe.as_ref().unwrap();
        assert_eq!(
            pa.kind,
            ProbeKind::Http {
                port: 2333,
                path: "/api/v3/ping".into(),
                scheme: Scheme::Http
            }
        );
        assert_eq!(
            pa.mode,
            ProbeMode::OnFailure,
            "探测默认只在就绪数为零时运行"
        );
        assert_eq!(pa.interval, Duration::from_secs(30));
        assert_eq!(pa.timeout, Duration::from_secs(5));
        assert_eq!(a.down_after, Duration::from_secs(90));
        assert_eq!(a.sinks, vec![SinkKind::Betterstack, SinkKind::Pulsetic]);

        let b = &ts[1];
        assert_eq!(
            b.probe.as_ref().unwrap().kind,
            ProbeKind::Tcp { port: 5433 }
        );
        assert_eq!(b.down_after, Duration::from_secs(90));
        assert_eq!(b.sinks, vec![SinkKind::Betterstack]);
    }

    #[test]
    fn 可选字段覆盖默认值() {
        let y = r#"
targets:
  - service: a/b
    probe: { type: http, port: 443, path: /h, scheme: https, mode: always, interval: 10s, timeout: 2s }
    down_after: 2m
    sinks: [pulsetic]
"#;
        let t = &parse_targets(y).unwrap()[0];
        let p = t.probe.as_ref().unwrap();
        assert_eq!(
            p.kind,
            ProbeKind::Http {
                port: 443,
                path: "/h".into(),
                scheme: Scheme::Https
            }
        );
        assert_eq!(p.mode, ProbeMode::Always);
        assert_eq!(p.interval, Duration::from_secs(10));
        assert_eq!(p.timeout, Duration::from_secs(2));
        assert_eq!(t.down_after, Duration::from_secs(120));
        assert_eq!(t.scaled_to_zero, ScaledToZero::Up, "缺省：缩到 0 算正常");
        assert!(t.probe_decides());
        assert_eq!(t.eval_interval(), Duration::from_secs(10));
    }

    #[test]
    fn probe_可以省略_只看就绪后端() {
        let y = "targets:\n  - service: a/b\n    sinks: [betterstack]\n";
        let t = &parse_targets(y).unwrap()[0];
        assert_eq!(t.probe, None);
        assert!(!t.probe_decides());
        assert_eq!(t.eval_interval(), Duration::from_secs(15));
        assert_eq!(t.down_after, Duration::from_secs(90));
    }

    #[test]
    fn down_after_可以为零_未知_mode_被拒绝() {
        let y = "targets:\n  - service: a/b\n    down_after: 0s\n    sinks: [betterstack]\n";
        assert_eq!(parse_targets(y).unwrap()[0].down_after, Duration::ZERO);
        let bad = "targets:\n  - service: a/b\n    probe: { type: tcp, port: 1, mode: sometimes }\n    sinks: [betterstack]\n";
        assert!(parse_targets(bad).is_err());
        // 旧字段 fail_threshold 已移除，写了要报错而不是静默忽略。
        let old = "targets:\n  - service: a/b\n    probe: { type: tcp, port: 1, fail_threshold: 3 }\n    sinks: [betterstack]\n";
        assert!(
            parse_targets(old)
                .unwrap_err()
                .to_string()
                .contains("fail_threshold")
        );
    }

    #[test]
    fn scaled_to_zero_可设为_down_未知取值被拒绝() {
        let y = |v: &str| {
            format!(
                "targets:\n  - service: a/b\n    scaled_to_zero: {v}\n    sinks: [betterstack]\n"
            )
        };
        assert_eq!(
            parse_targets(&y("down")).unwrap()[0].scaled_to_zero,
            ScaledToZero::Down
        );
        assert_eq!(
            parse_targets(&y("up")).unwrap()[0].scaled_to_zero,
            ScaledToZero::Up
        );
        assert!(parse_targets(&y("ignore")).is_err());
    }

    #[test]
    fn 空列表合法() {
        assert!(parse_targets("targets: []").unwrap().is_empty());
    }

    /// 断言解析失败且错误信息包含全部片段。
    fn rejects(yaml: &str, needles: &[&str]) {
        pawpulse::i18n::set(pawpulse::i18n::Lang::Cn);
        let err = parse_targets(yaml).expect_err("应被拒绝").to_string();
        for n in needles {
            assert!(err.contains(n), "错误信息 {err:?} 应包含 {n:?}");
        }
    }

    #[test]
    fn 拒绝未知字段() {
        rejects(
            "targets:\n  - service: a/b\n    probe: { type: tcp, port: 1, bogus: 1 }\n    sinks: [betterstack]\n",
            &["bogus"],
        );
        rejects(
            "targets:\n  - service: a/b\n    probe: { type: tcp, port: 1 }\n    sinks: [betterstack]\n    extra: 1\n",
            &["extra"],
        );
        rejects("targets: []\nfoo: 1\n", &["foo"]);
    }

    #[test]
    fn 拒绝重复_service() {
        let y = r#"
targets:
  - service: a/b
    probe: { type: tcp, port: 1 }
    sinks: [betterstack]
  - service: a/b
    probe: { type: tcp, port: 2 }
    sinks: [betterstack]
"#;
        rejects(y, &["targets[1]", "a/b", "重复", "targets[0]"]);
    }

    #[test]
    fn 拒绝空_sinks() {
        rejects(
            "targets:\n  - service: a/b\n    probe: { type: tcp, port: 1 }\n    sinks: []\n",
            &["targets[0]", "a/b", "sinks"],
        );
        rejects(
            "targets:\n  - service: a/b\n    probe: { type: tcp, port: 1 }\n",
            &["sinks"],
        );
    }

    #[test]
    fn 拒绝_timeout_不小于_interval() {
        rejects(
            "targets:\n  - service: yugabyte/yb-tserver\n    probe: { type: tcp, port: 1, interval: 30s, timeout: 30s }\n    sinks: [betterstack]\n",
            &[
                "targets[0] (yugabyte/yb-tserver)",
                "timeout 30s",
                "interval 30s",
            ],
        );
        // 默认 timeout 5s，interval 5s 同样不合法
        rejects(
            "targets:\n  - service: a/b\n    probe: { type: tcp, port: 1, interval: 5s }\n    sinks: [betterstack]\n",
            &["timeout"],
        );
    }

    #[test]
    fn 拒绝过小的_interval() {
        rejects(
            "targets:\n  - service: a/b\n    probe: { type: tcp, port: 1, interval: 4s, timeout: 1s }\n    sinks: [betterstack]\n",
            &["interval", "4s"],
        );
    }

    #[test]
    fn 拒绝非法端口() {
        for port in ["0", "65536"] {
            rejects(
                &format!(
                    "targets:\n  - service: a/b\n    probe: {{ type: tcp, port: {port} }}\n    sinks: [betterstack]\n"
                ),
                &["port", port],
            );
        }
    }

    #[test]
    fn 拒绝不以斜杠开头的_path() {
        rejects(
            "targets:\n  - service: a/b\n    probe: { type: http, port: 80, path: ping }\n    sinks: [betterstack]\n",
            &["path", "ping"],
        );
    }

    #[test]
    fn 拒绝非_ns_name_的_service() {
        for bad in ["noslash", "a/b/c", "/x", "x/"] {
            rejects(
                &format!(
                    "targets:\n  - service: \"{bad}\"\n    probe: {{ type: tcp, port: 1 }}\n    sinks: [betterstack]\n"
                ),
                &["targets[0]", bad],
            );
        }
    }

    #[test]
    fn 拒绝未知_sink_和_probe_类型() {
        assert!(
        parse_targets(
            "targets:\n  - service: a/b\n    probe: { type: tcp, port: 1 }\n    sinks: [slack]\n"
        )
        .is_err()
    );
        assert!(parse_targets(
        "targets:\n  - service: a/b\n    probe: { type: udp, port: 1 }\n    sinks: [betterstack]\n"
    )
    .is_err());
    }

    #[test]
    fn 拒绝_tcp_带_path() {
        rejects(
            "targets:\n  - service: a/b\n    probe: { type: tcp, port: 1, path: /x }\n    sinks: [betterstack]\n",
            &["tcp", "path"],
        );
    }

    #[test]
    fn 拒绝非法_yaml() {
        assert!(parse_targets("targets: [").is_err());
        assert!(parse_targets("").is_err());
    }
}

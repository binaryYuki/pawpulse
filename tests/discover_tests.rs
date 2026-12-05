//! discover 的"选择 → 生成"纯函数测试。

mod discover {
    use std::collections::HashMap;
    use std::time::Duration;

    use pawpulse::cli::discover::{
        build_targets, extract_targets_yaml, missing_readiness_probe, render_configmap, rows,
        suggest_probe, violations,
    };
    use pawpulse::config::parse_targets;
    use pawpulse::model::{
        PodView, ProbeKind, ProbeMode, ProbeSpec, Scheme, ServicePort, ServiceRef, ServiceView,
        SinkKind, SuggestedHttp, Target, Workload,
    };

    struct V<'a> {
        ns: &'a str,
        name: &'a str,
        ports: &'a [(u16, u16)],
        pods: usize,
        http: Option<(u16, &'a str, Scheme)>,
        readiness: bool,
    }

    fn view(v: V<'_>) -> ServiceView {
        ServiceView {
            total_pods: v.pods,
            service: ServiceRef::new(v.ns, v.name),
            cluster_ip: Some("10.43.0.1".parse().unwrap()),
            ports: v
                .ports
                .iter()
                .map(|&(port, target_port)| ServicePort { port, target_port })
                .collect(),
            local_pods: (0..v.pods)
                .map(|i| PodView {
                    name: format!("{}-{i}", v.name),
                    ip: None,
                    ready: true,
                    restarts: 0,
                    oom_killed: false,
                })
                .collect(),
            workload: Some(Workload {
                kind: "Deployment".into(),
                name: v.name.into(),
            }),
            suggested_http: v.http.map(|(port, path, scheme)| SuggestedHttp {
                port,
                path: path.to_owned(),
                scheme,
            }),
            has_readiness_probe: v.readiness,
            keda: None,
        }
    }

    fn snapshot() -> HashMap<ServiceRef, ServiceView> {
        [
            // readinessProbe.httpGet
            V {
                ns: "mx-space",
                name: "mx-server",
                ports: &[(2333, 2333)],
                pods: 1,
                http: Some((2333, "/api/v3/ping", Scheme::Http)),
                readiness: true,
            },
            // 有 readinessProbe，但不是 httpGet（tcp/exec）
            V {
                ns: "yugabyte",
                name: "yb-tserver",
                ports: &[(5433, 5433), (9000, 9000)],
                pods: 1,
                http: None,
                readiness: true,
            },
            // 没有 readinessProbe；Service 80 → Pod 8080
            V {
                ns: "shop",
                name: "mapped",
                ports: &[(80, 8080)],
                pods: 1,
                http: None,
                readiness: false,
            },
            // readinessProbe 为 HTTPS
            V {
                ns: "shop",
                name: "tls",
                ports: &[(443, 8443)],
                pods: 1,
                http: Some((8443, "/healthz", Scheme::Https)),
                readiness: true,
            },
            V {
                ns: "kube-system",
                name: "orphan",
                ports: &[(80, 80)],
                pods: 0,
                http: None,
                readiness: false,
            },
            V {
                ns: "weird",
                name: "noports",
                ports: &[],
                pods: 1,
                http: None,
                readiness: true,
            },
        ]
        .into_iter()
        .map(view)
        .map(|v| (v.service.clone(), v))
        .collect()
    }

    fn sref(s: &str) -> ServiceRef {
        s.parse().unwrap()
    }

    const SINKS: &[SinkKind] = &[SinkKind::Betterstack];

    #[test]
    fn suggestion_follows_readiness_probe() {
        let s = snapshot();
        // 配了 readinessProbe：探测只在就绪数为零时运行。
        assert_eq!(
            suggest_probe(&s[&sref("mx-space/mx-server")]),
            Some(ProbeSpec::new(ProbeKind::Http {
                port: 2333,
                path: "/api/v3/ping".into(),
                scheme: Scheme::Http
            }))
        );
        assert_eq!(
            suggest_probe(&s[&sref("yugabyte/yb-tserver")]),
            Some(ProbeSpec::new(ProbeKind::Tcp { port: 5433 }))
        );
        // HTTPS 就绪探针沿用 scheme。
        assert_eq!(
            suggest_probe(&s[&sref("shop/tls")]).map(|p| p.kind),
            Some(ProbeKind::Http {
                port: 8443,
                path: "/healthz".into(),
                scheme: Scheme::Https
            })
        );
        // tcp 探测直连 Pod，端口用 Pod 端口（targetPort）而不是 Service 端口。
        assert_eq!(
            suggest_probe(&s[&sref("shop/mapped")]),
            Some(ProbeSpec::new(ProbeKind::Tcp { port: 8080 }))
        );
        // 没有端口：不探测，只看就绪后端数。
        assert_eq!(suggest_probe(&s[&sref("weird/noports")]), None);
    }

    #[test]
    fn rows_put_services_without_pods_last() {
        let names: Vec<String> = rows(&snapshot())
            .iter()
            .map(|r| r.service.to_string())
            .collect();
        assert_eq!(
            names,
            [
                "mx-space/mx-server",
                "shop/mapped",
                "shop/tls",
                "weird/noports",
                "yugabyte/yb-tserver",
                "kube-system/orphan"
            ]
        );
    }

    #[test]
    fn generated_manifest_matches_expected_and_parses() {
        pawpulse::i18n::set(pawpulse::i18n::Lang::Cn);
        let selected = [
            sref("yugabyte/yb-tserver"),
            sref("mx-space/mx-server"),
            sref("shop/tls"),
            sref("weird/noports"),
        ];
        let targets = build_targets(&snapshot(), &selected, &[], SINKS).unwrap();
        let manifest = render_configmap(&targets, "pawpulse-targets", "pawpulse");
        let body = manifest
            .lines()
            .skip_while(|l| l.starts_with('#'))
            .collect::<Vec<_>>()
            .join("\n");
        let expected = "\
apiVersion: v1
kind: ConfigMap
metadata:
  name: pawpulse-targets
  namespace: pawpulse
data:
  targets.yaml: |
    targets:
      - service: mx-space/mx-server
        probe: { type: http, port: 2333, path: \"/api/v3/ping\" }
        sinks: [betterstack]
      - service: shop/tls
        probe: { type: http, port: 8443, path: \"/healthz\", scheme: https }
        sinks: [betterstack]
      - service: weird/noports
        sinks: [betterstack]
      - service: yugabyte/yb-tserver
        probe: { type: tcp, port: 5433 }
        sinks: [betterstack]";
        assert_eq!(body, expected);
        assert!(manifest.starts_with("# 由 `pawpulse discover` 生成"));
        let parsed = parse_targets(&extract_targets_yaml(&manifest).unwrap()).unwrap();
        assert_eq!(parsed, targets);
    }

    /// 强制要求 readinessProbe（D9）。
    #[test]
    fn services_without_readiness_probe_are_refused() {
        pawpulse::i18n::set(pawpulse::i18n::Lang::Cn);
        let s = snapshot();
        assert!(missing_readiness_probe(&s[&sref("shop/mapped")]));
        assert!(!missing_readiness_probe(&s[&sref("mx-space/mx-server")]));
        // 没有后端 Pod：无从判断，不算违规。
        assert!(!missing_readiness_probe(&s[&sref("kube-system/orphan")]));

        let selected = [sref("mx-space/mx-server"), sref("shop/mapped")];
        let err = build_targets(&s, &selected, &[], SINKS).unwrap_err();
        assert!(
            err.contains("shop/mapped") && err.contains("readinessProbe"),
            "{err}"
        );
        assert!(!err.contains("mx-space/mx-server"), "{err}");

        // 已有条目也不放过：探针后来被删掉的服务，重新生成时同样被拒绝。
        let existing = [Target {
            service: sref("shop/mapped"),
            probe: None,
            down_after: Duration::from_secs(90),
            scaled_to_zero: Default::default(),
            sinks: vec![SinkKind::Betterstack],
        }];
        assert!(build_targets(&s, &[sref("shop/mapped")], &existing, SINKS).is_err());

        // --check 用的就是这个函数：只报违规的，集群里不存在的不算。
        let all = [
            sref("shop/mapped"),
            sref("shop/tls"),
            sref("nope/nope"),
            sref("shop/mapped"),
        ];
        assert_eq!(violations(&s, &all), vec![sref("shop/mapped")]);

        let row = rows(&s)
            .into_iter()
            .find(|r| r.service == sref("shop/mapped"))
            .unwrap();
        assert!(row.to_string().contains("未配 readinessProbe"));
    }

    #[test]
    fn existing_entries_are_preserved_and_unselected_removed() {
        let custom = Target {
            service: sref("mx-space/mx-server"),
            probe: Some(ProbeSpec {
                kind: ProbeKind::Http {
                    port: 2333,
                    path: "/custom?x=1".into(),
                    scheme: Scheme::Https,
                },
                mode: ProbeMode::Always,
                interval: Duration::from_secs(10),
                timeout: Duration::from_secs(2),
            }),
            down_after: Duration::from_secs(300),
            scaled_to_zero: Default::default(),
            sinks: vec![SinkKind::Betterstack, SinkKind::Pulsetic],
        };
        // 人工删掉了 probe 的已有条目：再次运行不能把建议的 probe 加回去。
        let no_probe = Target {
            service: sref("yugabyte/yb-tserver"),
            probe: None,
            down_after: Duration::from_secs(90),
            scaled_to_zero: Default::default(),
            sinks: vec![SinkKind::Pulsetic],
        };
        let dropped = Target {
            service: sref("kube-system/orphan"),
            ..custom.clone()
        };
        let no_probe = Target {
            scaled_to_zero: pawpulse::model::ScaledToZero::Down,
            ..no_probe
        };
        let existing = [custom.clone(), no_probe.clone(), dropped];
        let selected = [sref("mx-space/mx-server"), sref("yugabyte/yb-tserver")];

        let targets = build_targets(&snapshot(), &selected, &existing, SINKS).unwrap();
        assert_eq!(targets, vec![custom, no_probe]);

        // 非默认字段经渲染再解析后不丢失。
        let manifest = render_configmap(&targets, "n", "ns");
        assert!(manifest.contains("down_after: 5m"));
        // 缩到 0 的策略只在非默认时写出。
        assert_eq!(manifest.matches("scaled_to_zero:").count(), 1);
        assert!(manifest.contains("scaled_to_zero: down"));
        let parsed = parse_targets(&extract_targets_yaml(&manifest).unwrap()).unwrap();
        assert_eq!(parsed, targets);
    }

    #[test]
    fn output_is_sorted_deduplicated_and_stable() {
        let a = [
            sref("yugabyte/yb-tserver"),
            sref("mx-space/mx-server"),
            sref("yugabyte/yb-tserver"),
        ];
        let b = [sref("mx-space/mx-server"), sref("yugabyte/yb-tserver")];
        let ta = build_targets(&snapshot(), &a, &[], SINKS).unwrap();
        let tb = build_targets(&snapshot(), &b, &[], SINKS).unwrap();
        assert_eq!(
            render_configmap(&ta, "n", "ns"),
            render_configmap(&tb, "n", "ns")
        );
        assert_eq!(ta.len(), 2);
    }

    #[test]
    fn unknown_service_is_an_error() {
        assert!(build_targets(&snapshot(), &[sref("nope/nope")], &[], SINKS).is_err());
    }

    #[test]
    fn empty_selection_renders_valid_empty_config() {
        let manifest = render_configmap(&[], "n", "ns");
        assert_eq!(
            parse_targets(&extract_targets_yaml(&manifest).unwrap()).unwrap(),
            vec![]
        );
    }

    #[test]
    fn extract_accepts_plain_targets_file() {
        let plain = "targets:\n  - service: a/b\n    sinks: [pulsetic]\n";
        assert_eq!(
            parse_targets(&extract_targets_yaml(plain).unwrap())
                .unwrap()
                .len(),
            1
        );
    }

    /// 仓库里给人照抄的示例必须能被解析器接受。
    #[test]
    fn shipped_example_configmap_parses() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/deploy/base/targets.example.yaml"
        );
        let text = std::fs::read_to_string(path).unwrap();
        let targets = parse_targets(&extract_targets_yaml(&text).unwrap()).unwrap();
        assert_eq!(targets.len(), 3);
        assert_eq!(
            targets[0].probe.as_ref().map(|p| p.mode),
            Some(ProbeMode::OnFailure)
        );
        assert_eq!(
            targets[1].probe.as_ref().map(|p| p.mode),
            Some(ProbeMode::Always)
        );
        assert_eq!(targets[1].down_after, Duration::from_secs(120));
        assert_eq!(targets[2].probe, None);
    }
}

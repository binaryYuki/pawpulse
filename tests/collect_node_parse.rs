//! T10 collector 部分：/proc 解析与样本生成。

// 模块名使 `cargo test state` / `cargo test collect_node` 能按名过滤到。
mod collect_node_parse {

    use std::time::SystemTime;

    use pawpulse::collect::node::*;
    use pawpulse::model::*;

    fn fx(name: &str) -> String {
        let p = format!(
            "{}/tests/fixtures/collect/{name}",
            env!("CARGO_MANIFEST_DIR")
        );
        std::fs::read_to_string(p).unwrap()
    }

    #[test]
    fn loadavg() {
        assert_eq!(parse_loadavg(&fx("loadavg.txt")), Some([0.52, 0.61, 0.70]));
        assert_eq!(parse_loadavg(""), None);
        assert_eq!(parse_loadavg("garbage"), None);
    }

    #[test]
    fn pressure_some_only_and_full() {
        let cpu = parse_pressure(&fx("pressure_cpu.txt"));
        assert_eq!(
            cpu,
            Pressure {
                some: Some(1.25),
                full: None
            }
        );
        let mem = parse_pressure(&fx("pressure_memory.txt"));
        assert_eq!(
            mem,
            Pressure {
                some: Some(0.10),
                full: Some(0.02)
            }
        );
        assert_eq!(parse_pressure(""), Pressure::default());
    }

    #[test]
    fn meminfo_kb_to_bytes() {
        let m = parse_meminfo(&fx("meminfo.txt"));
        assert_eq!(m.total, Some(8_049_276 * 1024));
        assert_eq!(m.available, Some(5_123_456 * 1024));
        assert_eq!(parse_meminfo(""), MemInfo::default());
    }

    #[test]
    fn missing_files_yield_no_samples() {
        let s = samples_from_inputs(&NodeInputs::default(), &Tags::new(), SystemTime::now());
        assert!(s.is_empty());
    }

    #[test]
    fn samples_from_fixtures() {
        let inputs = NodeInputs {
            loadavg: Some(fx("loadavg.txt")),
            pressure_cpu: Some(fx("pressure_cpu.txt")),
            pressure_memory: Some(fx("pressure_memory.txt")),
            pressure_io: None,
            meminfo: Some(fx("meminfo.txt")),
        };
        let mut tags = Tags::new();
        tags.insert("cluster", "c1".into());
        tags.insert("node", "n1".into());
        let s = samples_from_inputs(&inputs, &tags, SystemTime::now());
        // 3 load + (cpu some) + (mem some, full) + 2 mem
        assert_eq!(s.len(), 3 + 1 + 2 + 2);
        assert!(s.iter().all(|x| x.kind == MetricKind::Gauge));
        assert!(
            s.iter()
                .all(|x| x.tags.get("cluster").map(String::as_str) == Some("c1"))
        );
        let l5 = s
            .iter()
            .find(|x| {
                x.name == "pawpulse_node_load"
                    && x.tags.get("window").map(String::as_str) == Some("5")
            })
            .unwrap();
        assert_eq!(l5.value, 0.61);
        assert!(s.iter().any(|x| x.name == "pawpulse_node_pressure_avg10"
            && x.tags.get("resource").map(String::as_str) == Some("memory")
            && x.tags.get("kind").map(String::as_str) == Some("full")));
    }

    #[test]
    fn sample_node_does_not_panic_anywhere() {
        // macOS 上无 /proc，返回空；Linux 上有数据。两者都不应 panic。
        let _ = sample_node(&Tags::new());
    }
}

//! 热加载决策逻辑测试（不依赖 kube）。

mod config_reload {

    use std::sync::Arc;

    use pawpulse::config::{ReloadDecision, apply_targets_yaml, decide_reload};
    use pawpulse::model::Target;
    use tokio::sync::watch;

    const V1: &str =
        "targets:\n  - service: a/b\n    probe: { type: tcp, port: 1 }\n    sinks: [betterstack]\n";
    const V2: &str =
        "targets:\n  - service: a/b\n    probe: { type: tcp, port: 2 }\n    sinks: [betterstack]\n";
    const INVALID: &str =
        "targets:\n  - service: a/b\n    probe: { type: tcp, port: 0 }\n    sinks: [betterstack]\n";

    #[test]
    fn 有效_无效_有效_只发布两次() {
        let (tx, mut rx) = watch::channel(Arc::new(Vec::<Target>::new()));
        let mut seen: Vec<Arc<Vec<Target>>> = Vec::new();

        for yaml in [V1, INVALID, V2] {
            let _ = apply_targets_yaml(&tx, yaml);
            if rx.has_changed().unwrap() {
                seen.push(rx.borrow_and_update().clone());
            }
        }

        assert_eq!(seen.len(), 2, "channel 中应只出现两个值");
        assert_eq!(seen[0][0].probe.as_ref().unwrap().kind.port(), 1);
        assert_eq!(seen[1][0].probe.as_ref().unwrap().kind.port(), 2);
        // 无效输入之后，当前值仍然是 V1 之后的有效值（最终为 V2）
        assert_eq!(rx.borrow().len(), 1);
    }

    #[test]
    fn 无效输入保留旧值() {
        let (tx, rx) = watch::channel(Arc::new(Vec::<Target>::new()));
        assert!(apply_targets_yaml(&tx, V1).unwrap());
        assert!(apply_targets_yaml(&tx, INVALID).is_err());
        assert_eq!(rx.borrow()[0].probe.as_ref().unwrap().kind.port(), 1);
    }

    #[test]
    fn 内容相同不重复发布() {
        let (tx, mut rx) = watch::channel(Arc::new(Vec::<Target>::new()));
        assert!(apply_targets_yaml(&tx, V1).unwrap());
        rx.borrow_and_update();
        assert!(!apply_targets_yaml(&tx, V1).unwrap());
        assert!(!rx.has_changed().unwrap());
    }

    #[test]
    fn decide_reload_三种结果() {
        let cur: Vec<Target> = match decide_reload(&[], V1) {
            ReloadDecision::Update(v) => v,
            other => panic!("应为 Update，得到 {other:?}"),
        };
        assert!(matches!(decide_reload(&cur, V1), ReloadDecision::Unchanged));
        assert!(matches!(decide_reload(&cur, V2), ReloadDecision::Update(_)));
        assert!(matches!(
            decide_reload(&cur, INVALID),
            ReloadDecision::Reject(_)
        ));
    }
}

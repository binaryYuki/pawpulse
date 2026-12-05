//! 状态机测试：就绪后端判定 + 时间容忍（decisions.md D8）。

// 模块名使 `cargo test state` 能按名过滤到。
mod state_rules {

    use std::net::SocketAddr;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use pawpulse::model::*;
    use pawpulse::state::*;

    const DOWN_AFTER: Duration = Duration::from_secs(90);

    fn t(secs: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(secs)
    }

    fn probe(ok: bool, status: Option<u16>, err: Option<&str>) -> ProbeResult {
        ProbeResult {
            service: ServiceRef::new("ns", "svc"),
            endpoint: EndpointKind::Pod,
            addr: SocketAddr::from(([10, 0, 0, 1], 80)),
            at: t(0),
            ok,
            http_status: status,
            timings: ProbeTimings {
                total: Duration::from_millis(1240),
                ..Default::default()
            },
            error: err.map(str::to_owned),
        }
    }

    fn avail(ready: u32, desired: u32) -> Availability {
        Availability {
            ready,
            desired,
            restarts: 0,
            oom_killed: false,
        }
    }

    /// 只看就绪后端的一次评估。
    fn eval(prev: &TargetState, at: u64, ready: u32) -> TargetState {
        let a = avail(ready, 2);
        step(
            prev,
            &Observation {
                at: t(at),
                avail: &a,
                probe: None,
                probe_decides: false,
                readiness_probe_missing: false,
                no_pods: None,
                scaled_to_zero: ScaledToZero::Up,
            },
            DOWN_AFTER,
        )
    }

    /// 带探测结果的一次评估。
    fn eval_probe(
        prev: &TargetState,
        at: u64,
        ready: u32,
        p: &ProbeResult,
        decides: bool,
    ) -> TargetState {
        let a = avail(ready, 2);
        step(
            prev,
            &Observation {
                at: t(at),
                avail: &a,
                probe: Some(p),
                probe_decides: decides,
                readiness_probe_missing: false,
                no_pods: None,
                scaled_to_zero: ScaledToZero::Up,
            },
            DOWN_AFTER,
        )
    }

    #[test]
    fn one_ready_backend_is_up_without_any_probe() {
        let s0 = TargetState::initial(t(0));
        let s1 = eval(&s0, 1, 1);
        assert_eq!(s1.health, Health::Up);
        assert_eq!(s1.since, t(1));
        assert_eq!(s1.unhealthy_since, None);
        assert_eq!(s1.reason, None);
        assert!(transitioned(&s0, &s1));
        // 部分故障（1/2）仍是 Up，ready/desired 留在状态里供指标上报。
        assert_eq!(s1.availability, avail(1, 2));
    }

    #[test]
    fn zero_ready_must_persist_for_down_after() {
        let up = eval(&TargetState::initial(t(0)), 0, 1);
        let a = eval(&up, 100, 0);
        assert_eq!(a.health, Health::Up, "刚变为零：还在容忍期");
        assert_eq!(a.unhealthy_since, Some(t(100)));
        let b = eval(&a, 189, 0);
        assert_eq!(b.health, Health::Up, "89s：未到 90s");
        let c = eval(&b, 190, 0);
        assert_eq!(c.health, Health::Down, "持续 90s：Down");
        assert_eq!(c.since, t(190));
        assert_eq!(c.reason.as_deref(), Some("ready 0/2; restarts 0"));
    }

    #[test]
    fn reading_the_same_state_many_times_does_not_speed_up_down() {
        // 容忍的是时间，不是评估次数：15s 内读 10 次不等于失败 10 次。
        let mut s = eval(&TargetState::initial(t(0)), 0, 1);
        for i in 0..10 {
            s = eval(&s, 100 + i, 0);
        }
        assert_eq!(s.health, Health::Up);
    }

    #[test]
    fn recovery_is_immediate_and_resets_the_clock() {
        let mut s = eval(&TargetState::initial(t(0)), 0, 1);
        s = eval(&s, 100, 0);
        s = eval(&s, 190, 0);
        assert_eq!(s.health, Health::Down);
        let up = eval(&s, 191, 1);
        assert_eq!(up.health, Health::Up);
        assert_eq!(up.since, t(191));
        assert_eq!(up.unhealthy_since, None);
        assert_eq!(up.reason, None);
        // 再次变为零要重新计时。
        let again = eval(&up, 200, 0);
        assert_eq!(again.health, Health::Up);
        assert_eq!(again.unhealthy_since, Some(t(200)));
    }

    #[test]
    fn brief_blip_shorter_than_down_after_never_goes_down() {
        let mut s = eval(&TargetState::initial(t(0)), 0, 1);
        s = eval(&s, 10, 0);
        s = eval(&s, 70, 0);
        s = eval(&s, 80, 1); // 恢复，计时清零
        s = eval(&s, 90, 0);
        s = eval(&s, 170, 0); // 距离 90 只有 80s
        assert_eq!(s.health, Health::Up);
    }

    #[test]
    fn unknown_stays_unknown_until_down_after_then_down() {
        let s0 = TargetState::initial(t(0));
        let a = eval(&s0, 1, 0);
        assert_eq!(a.health, Health::Unknown);
        assert_eq!(a.since, t(0), "health 不变时 since 不变");
        let b = eval(&a, 91, 0);
        assert_eq!(b.health, Health::Down);
    }

    #[test]
    fn down_after_zero_means_immediately() {
        let a = avail(0, 1);
        let s = step(
            &TargetState::initial(t(0)),
            &Observation {
                at: t(5),
                avail: &a,
                probe: None,
                probe_decides: false,
                readiness_probe_missing: false,
                no_pods: None,
                scaled_to_zero: ScaledToZero::Up,
            },
            Duration::ZERO,
        );
        assert_eq!(s.health, Health::Down);
    }

    #[test]
    fn on_failure_probe_only_explains_and_never_decides() {
        let up = eval(&TargetState::initial(t(0)), 0, 1);
        // 就绪后端还在，但（不参与判定的）探测失败：仍然 Up。
        let s = eval_probe(&up, 10, 1, &probe(false, Some(503), None), false);
        assert_eq!(s.health, Health::Up);
        assert_eq!(s.unhealthy_since, None);
        // 就绪后端为零时，即使探测成功也不能把它判成健康：Service 已经没有可用后端。
        let mut z = eval_probe(&up, 100, 0, &probe(true, Some(200), None), false);
        assert_eq!(z.unhealthy_since, Some(t(100)));
        z = eval_probe(
            &z,
            190,
            0,
            &probe(false, None, Some("connection refused")),
            false,
        );
        assert_eq!(z.health, Health::Down);
        assert_eq!(
            z.reason.as_deref(),
            Some("connection refused in 1.24s; ready 0/2; restarts 0"),
            "探测结果写进失败原因"
        );
    }

    #[test]
    fn always_probe_failure_counts_even_when_pods_are_ready() {
        let up = eval(&TargetState::initial(t(0)), 0, 1);
        let bad = probe(false, Some(503), None);
        let a = eval_probe(&up, 100, 1, &bad, true);
        assert_eq!(a.health, Health::Up);
        assert_eq!(a.unhealthy_since, Some(t(100)));
        let b = eval_probe(&a, 190, 1, &bad, true);
        assert_eq!(b.health, Health::Down);
        assert_eq!(
            b.reason.as_deref(),
            Some("http 503 in 1.24s; ready 1/2; restarts 0")
        );
        // 探测恢复即 Up。
        let c = eval_probe(&b, 220, 1, &probe(true, Some(200), None), true);
        assert_eq!(c.health, Health::Up);
    }

    #[test]
    fn reason_formats() {
        let a = Availability {
            ready: 0,
            desired: 2,
            restarts: 7,
            oom_killed: true,
        };
        let mk = |p: Option<&ProbeResult>| {
            step(
                &TargetState::initial(t(0)),
                &Observation {
                    at: t(1),
                    avail: &a,
                    probe: p,
                    probe_decides: false,
                    readiness_probe_missing: false,
                    no_pods: None,
                    scaled_to_zero: ScaledToZero::Up,
                },
                Duration::ZERO,
            )
            .reason
        };
        assert_eq!(
            mk(None).as_deref(),
            Some("ready 0/2; restarts 7; oom_killed")
        );
        assert_eq!(
            mk(Some(&probe(false, Some(503), Some("http 503")))).as_deref(),
            Some("http 503 in 1.24s; ready 0/2; restarts 7; oom_killed")
        );
        assert_eq!(
            mk(Some(&probe(false, None, Some("timeout after 5s")))).as_deref(),
            Some("timeout after 5s in 1.24s; ready 0/2; restarts 7; oom_killed")
        );
        assert_eq!(
            mk(Some(&probe(false, Some(200), Some("timeout after 5s")))).as_deref(),
            Some("timeout after 5s (http 200) in 1.24s; ready 0/2; restarts 7; oom_killed")
        );
    }

    #[test]
    fn clock_going_backwards_does_not_panic_or_trigger_down() {
        let mut s = eval(&TargetState::initial(t(1000)), 1000, 1);
        s = eval(&s, 1100, 0);
        s = eval(&s, 900, 0); // 时钟回拨
        assert_eq!(s.health, Health::Up);
    }

    #[test]
    fn last_probe_is_kept_across_evaluations_without_probe() {
        let up = eval(&TargetState::initial(t(0)), 0, 1);
        let p = probe(false, None, Some("connection refused"));
        let a = eval_probe(&up, 10, 0, &p, false);
        let b = eval(&a, 25, 0);
        assert_eq!(b.last_probe.as_ref(), Some(&p));
        assert_eq!(b.evaluated_at, t(25));
    }

    /// 没有后端 Pod 且不是 KEDA 空闲缩容：策略不起作用，一律不健康，原因写明是哪一种。
    #[test]
    fn no_pods_without_keda_idle_is_unhealthy_whatever_the_policy() {
        let a = avail(0, 0);
        let obs = |at: u64, no_pods: NoPods<'static>| Observation {
            at: t(at),
            avail: &a,
            probe: None,
            probe_decides: false,
            readiness_probe_missing: false,
            no_pods: Some(no_pods),
            scaled_to_zero: ScaledToZero::Up,
        };
        let up = step(
            &TargetState::initial(t(0)),
            &obs(1, NoPods::Idle),
            DOWN_AFTER,
        );
        assert_eq!(up.health, Health::Up);

        for (no_pods, reason) in [
            (
                NoPods::Unmanaged,
                "no backend pods: service is not scaled to zero by KEDA",
            ),
            (
                NoPods::Fault("ScaledObject web is active but no pods exist"),
                "no backend pods: ScaledObject web is active but no pods exist",
            ),
        ] {
            let pending = step(&up, &obs(10, no_pods), DOWN_AFTER);
            assert_eq!(pending.health, Health::Up, "容忍期内保持原状态");
            let down = step(&pending, &obs(100, no_pods), DOWN_AFTER);
            assert_eq!(down.health, Health::Down);
            assert_eq!(down.reason.as_deref(), Some(reason));
            // KEDA 恢复空闲状态即恢复
            assert_eq!(
                step(&down, &obs(101, NoPods::Idle), DOWN_AFTER).health,
                Health::Up
            );
        }
    }

    /// KEDA 空闲缩到 0：就绪数为零、readinessProbe 无从判断，都不算数，只看策略。
    #[test]
    fn scaled_to_zero_follows_policy_only() {
        let a = avail(0, 0);
        let obs = |at: u64, policy: ScaledToZero| Observation {
            at: t(at),
            avail: &a,
            probe: None,
            probe_decides: false,
            readiness_probe_missing: true,
            no_pods: Some(NoPods::Idle),
            scaled_to_zero: policy,
        };
        let s0 = TargetState::initial(t(0));

        let up = step(&s0, &obs(1, ScaledToZero::Up), DOWN_AFTER);
        assert_eq!(up.health, Health::Up);
        assert_eq!(up.reason, None);
        assert_eq!(up.unhealthy_since, None);

        let pending = step(&up, &obs(10, ScaledToZero::Down), DOWN_AFTER);
        assert_eq!(pending.health, Health::Up, "容忍期内保持原状态");
        let down = step(&pending, &obs(100, ScaledToZero::Down), DOWN_AFTER);
        assert_eq!(down.health, Health::Down);
        assert_eq!(down.reason.as_deref(), Some(SCALED_TO_ZERO));

        // 改回 up 后立即恢复。
        let back = step(&down, &obs(110, ScaledToZero::Up), DOWN_AFTER);
        assert_eq!(back.health, Health::Up);
    }

    /// 强制要求 readinessProbe（D9）：没配就是不健康，哪怕 Pod 全部 Ready。
    #[test]
    fn missing_readiness_probe_goes_down_after_down_after_with_explicit_reason() {
        let a = avail(2, 2);
        let obs = |at: u64, missing: bool| Observation {
            at: t(at),
            avail: &a,
            probe: None,
            probe_decides: false,
            readiness_probe_missing: missing,
            no_pods: None,
            scaled_to_zero: ScaledToZero::Up,
        };
        let s0 = TargetState::initial(t(0));
        let s1 = step(&s0, &obs(1, true), DOWN_AFTER);
        assert_eq!(s1.health, Health::Unknown, "容忍期内不报，也从不报 Up");
        let s2 = step(&s1, &obs(91, true), DOWN_AFTER);
        assert_eq!(s2.health, Health::Down);
        assert_eq!(
            s2.reason.as_deref(),
            Some("no readinessProbe configured on backend pods; ready 2/2; restarts 0")
        );
        // 补上探针后立即恢复。
        let s3 = step(&s2, &obs(100, false), DOWN_AFTER);
        assert_eq!(s3.health, Health::Up);
        assert_eq!(s3.reason, None);
    }

    fn pod(ready: bool, restarts: u32, oom: bool) -> PodView {
        PodView {
            name: "p".into(),
            ip: None,
            ready,
            restarts,
            oom_killed: oom,
        }
    }

    #[test]
    fn availability_from_view() {
        let view = ServiceView {
            service: ServiceRef::new("ns", "svc"),
            cluster_ip: None,
            ports: vec![ServicePort {
                port: 80,
                target_port: 80,
            }],
            local_pods: vec![
                pod(true, 1, false),
                pod(false, 6, true),
                pod(true, 0, false),
            ],
            total_pods: 3,
            workload: None,
            suggested_http: None,
            has_readiness_probe: true,
            keda: None,
        };
        assert_eq!(
            availability_from(&view),
            Availability {
                ready: 2,
                desired: 3,
                restarts: 7,
                oom_killed: true
            }
        );
    }

    #[test]
    fn availability_samples() {
        let mut tags = Tags::new();
        tags.insert("cluster", "c1".into());

        let up = eval(&TargetState::initial(t(0)), 42, 1);
        let s = availability_to_samples(&up, &tags);
        let get = |n: &str| s.iter().find(|x| x.name == n).map(|x| x.value);
        assert_eq!(get("pawpulse_target_health"), Some(1.0));
        assert_eq!(get("pawpulse_target_ready_pods"), Some(1.0));
        assert_eq!(get("pawpulse_target_desired_pods"), Some(2.0));
        assert_eq!(get("pawpulse_target_restarts_total"), Some(0.0));
        assert!(s.iter().all(|x| x.tags == tags));
        // 样本时间必须是评估时间：指标 sink 会丢弃时间戳过旧的样本。
        assert!(s.iter().all(|x| x.at == t(42)));
        assert_eq!(
            s.iter()
                .find(|x| x.name == "pawpulse_target_restarts_total")
                .map(|x| x.kind),
            Some(MetricKind::Counter)
        );

        let unknown = eval(&TargetState::initial(t(0)), 1, 0);
        let s = availability_to_samples(&unknown, &tags);
        assert!(s.iter().all(|x| x.name != "pawpulse_target_health"));
        assert_eq!(s.len(), 3);

        let down = eval(&unknown, 100, 0);
        let s = availability_to_samples(&down, &tags);
        assert_eq!(
            s.iter()
                .find(|x| x.name == "pawpulse_target_health")
                .map(|x| x.value),
            Some(0.0)
        );
    }
}

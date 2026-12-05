//! 健康状态机（纯函数）。规则见 decisions.md D8。

use std::time::{Duration, SystemTime};

use crate::model::{
    Availability, Health, MetricKind, NoPods, ProbeResult, Sample, ScaledToZero, ServiceView, Tags,
    TargetState,
};

/// 一次评估的输入。
#[derive(Debug, Clone, Copy)]
pub struct Observation<'a> {
    /// 评估时间（由调用方给出，状态机不读时钟）。
    pub at: SystemTime,
    /// 本节点的就绪后端统计，来自 Pod 的 Ready 条件（kubelet 的 readiness 结果）。
    pub avail: &'a Availability,
    /// 本轮运行过的探测（没跑就是 None）。
    pub probe: Option<&'a ProbeResult>,
    /// 探测结果是否参与判定（`mode: always`）。为 false 时探测只用来说明失败原因。
    pub probe_decides: bool,
    /// 后端 Pod 没配 readinessProbe。此时 Ready 不代表业务可用，按不健康处理（强制要求配探针）。
    pub readiness_probe_missing: bool,
    /// 全集群没有后端 Pod 时为 `Some`：此时就绪数、探测、readinessProbe 都无从谈起，
    /// 健康与否只看"为什么没有 Pod"。
    pub no_pods: Option<NoPods<'a>>,
    /// target 的缩到 0 策略，只在 [`NoPods::Idle`] 时起作用。
    pub scaled_to_zero: ScaledToZero,
}

/// 不做 IO、不读时钟。
///
/// 规则：
/// - 不健康 = 本节点就绪后端数为零，或（`probe_decides` 且本轮探测失败），
///   或后端 Pod 没配 readinessProbe；
/// - 全集群没有后端 Pod（`no_pods` 为 `Some`）时以上都不看：
///   KEDA 空闲缩容按策略（`Up` 健康，`Down` 不健康）；不归 KEDA 管、或 KEDA 状态说明不该为零，都不健康；
/// - 不健康**持续** `down_after` 才进入 `Down`。这是时间上的容忍，而不是计数：
///   同一份就绪状态被多读几次不代表又失败了几次；
/// - 任一次健康的评估进入 `Up`；
/// - 未达容忍时间时保持原 health（`Unknown` 仍为 `Unknown`）。
pub fn step(prev: &TargetState, obs: &Observation<'_>, down_after: Duration) -> TargetState {
    let probe_failed = obs.probe_decides && obs.probe.is_some_and(|p| !p.ok);
    let unhealthy = match obs.no_pods {
        Some(NoPods::Idle) => obs.scaled_to_zero == ScaledToZero::Down,
        Some(NoPods::Unmanaged | NoPods::Fault(_)) => true,
        None => obs.avail.ready == 0 || probe_failed || obs.readiness_probe_missing,
    };

    let unhealthy_since = unhealthy.then(|| prev.unhealthy_since.unwrap_or(obs.at));

    let health = match unhealthy_since {
        None => Health::Up,
        // 时钟回拨时 duration_since 出错：按"还没到时间"处理。
        Some(since) if obs.at.duration_since(since).is_ok_and(|d| d >= down_after) => Health::Down,
        Some(_) => prev.health,
    };

    let since = if health == prev.health {
        prev.since
    } else {
        obs.at
    };
    let reason = (health == Health::Down).then(|| {
        match obs.no_pods {
            Some(NoPods::Idle) => return SCALED_TO_ZERO.to_owned(),
            Some(NoPods::Unmanaged) => return NO_PODS_UNMANAGED.to_owned(),
            Some(NoPods::Fault(why)) => return format!("{NO_PODS_PREFIX}{why}"),
            None => {}
        }
        let detail = format_reason(obs.probe, obs.avail);
        if obs.readiness_probe_missing {
            format!("{NO_READINESS_PROBE}; {detail}")
        } else {
            detail
        }
    });

    TargetState {
        health,
        since,
        evaluated_at: obs.at,
        unhealthy_since,
        last_probe: obs.probe.cloned().or_else(|| prev.last_probe.clone()),
        availability: *obs.avail,
        reason,
    }
}

/// KEDA 空闲缩到 0 且策略为 `down` 时的 Down 原因。
pub const SCALED_TO_ZERO: &str = "scaled to zero: service has no backend pods";

/// 没有后端 Pod、且不由 KEDA 伸缩时的 Down 原因。
pub const NO_PODS_UNMANAGED: &str = "no backend pods: service is not scaled to zero by KEDA";

/// 由 KEDA 伸缩但状态不对时，Down 原因的开头，后接 KEDA 一侧的说明。
pub const NO_PODS_PREFIX: &str = "no backend pods: ";

/// 后端没配 readinessProbe 时，Down 原因的开头。
pub const NO_READINESS_PROBE: &str = "no readinessProbe configured on backend pods";

/// 例：`http 503 in 1.24s; ready 0/2; restarts 7; oom_killed`；没有探测时只有 `ready ...` 之后的部分。
fn format_reason(probe: Option<&ProbeResult>, avail: &Availability) -> String {
    let mut s = String::new();
    if let Some(probe) = probe {
        let what = match (probe.http_status, probe.error.as_deref()) {
            // 拿到了状态码但失败原因不是状态码本身（如读响应超时）：两者都写出来。
            (Some(code), Some(err)) if !probe.ok && !err.starts_with("http ") => {
                format!("{err} (http {code})")
            }
            (Some(code), _) => format!("http {code}"),
            (None, Some(err)) if !err.is_empty() => err.to_owned(),
            _ if probe.ok => "probe ok".to_owned(),
            _ => "probe failed".to_owned(),
        };
        s.push_str(&format!(
            "{what} in {:.2}s; ",
            probe.timings.total.as_secs_f64()
        ));
    }
    s.push_str(&format!(
        "ready {}/{}; restarts {}",
        avail.ready, avail.desired, avail.restarts
    ));
    if avail.oom_killed {
        s.push_str("; oom_killed");
    }
    s
}

/// 从发现模块的视图折算可用性（仅本节点 Pod，由 discovery 保证）。
pub fn availability_from(view: &ServiceView) -> Availability {
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    Availability {
        ready: count(view.local_pods.iter().filter(|p| p.ready).count()),
        desired: count(view.local_pods.len()),
        restarts: view
            .local_pods
            .iter()
            .fold(0u32, |acc, p| acc.saturating_add(p.restarts)),
        oom_killed: view.local_pods.iter().any(|p| p.oom_killed),
    }
}

/// health 是否发生变化（runtime 据此决定是否立即上报）。
pub fn transitioned(prev: &TargetState, next: &TargetState) -> bool {
    prev.health != next.health
}

/// 状态折算为 `pawpulse_target_*` 指标样本。`tags` 应已含公共 tag 与 namespace/service。
/// `Unknown` 时不产出 `pawpulse_target_health`。
pub fn availability_to_samples(state: &TargetState, tags: &Tags) -> Vec<Sample> {
    let at = state.evaluated_at;
    let mk = |name: &'static str, kind: MetricKind, value: f64| Sample {
        name,
        kind,
        value,
        tags: tags.clone(),
        at,
    };
    let mut out = Vec::with_capacity(4);
    match state.health {
        Health::Up => out.push(mk("pawpulse_target_health", MetricKind::Gauge, 1.0)),
        Health::Down => out.push(mk("pawpulse_target_health", MetricKind::Gauge, 0.0)),
        Health::Unknown => {}
    }
    let a = &state.availability;
    out.push(mk(
        "pawpulse_target_ready_pods",
        MetricKind::Gauge,
        f64::from(a.ready),
    ));
    out.push(mk(
        "pawpulse_target_desired_pods",
        MetricKind::Gauge,
        f64::from(a.desired),
    ));
    out.push(mk(
        "pawpulse_target_restarts_total",
        MetricKind::Counter,
        f64::from(a.restarts),
    ));
    out
}

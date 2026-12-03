//! /proc 节点负载采样。T10 实现（collector 部分）。
//!
//! 解析函数接收文件内容字符串，便于在 macOS 上测试；`sample_node` 是读文件的薄封装。

use std::fs;
use std::time::SystemTime;

use crate::model::{MetricKind, Sample, Tags};

/// `/proc/loadavg` 的 1/5/15 分钟负载。
pub fn parse_loadavg(s: &str) -> Option<[f64; 3]> {
    let mut it = s.split_whitespace();
    let a = it.next()?.parse().ok()?;
    let b = it.next()?.parse().ok()?;
    let c = it.next()?.parse().ok()?;
    Some([a, b, c])
}

/// PSI 文件中 `some`/`full` 行的 `avg10`；缺行为 None（如 cpu 无 `full`）。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Pressure {
    pub some: Option<f64>,
    pub full: Option<f64>,
}

pub fn parse_pressure(s: &str) -> Pressure {
    let mut p = Pressure::default();
    for line in s.lines() {
        let mut it = line.split_whitespace();
        let slot = match it.next() {
            Some("some") => &mut p.some,
            Some("full") => &mut p.full,
            _ => continue,
        };
        *slot = it
            .find_map(|kv| kv.strip_prefix("avg10="))
            .and_then(|v| v.parse().ok());
    }
    p
}

/// `/proc/meminfo` 中的 MemTotal / MemAvailable（字节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MemInfo {
    pub total: Option<u64>,
    pub available: Option<u64>,
}

pub fn parse_meminfo(s: &str) -> MemInfo {
    let mut m = MemInfo::default();
    for line in s.lines() {
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        let slot = match key {
            "MemTotal" => &mut m.total,
            "MemAvailable" => &mut m.available,
            _ => continue,
        };
        let mut it = rest.split_whitespace();
        let Some(n) = it.next().and_then(|v| v.parse::<u64>().ok()) else {
            continue;
        };
        // 单位通常是 kB；无单位时按字节。
        let mult = if it.next() == Some("kB") { 1024 } else { 1 };
        *slot = n.checked_mul(mult);
    }
    m
}

/// 各 /proc 文件的内容；缺失为 None。
#[derive(Debug, Clone, Default)]
pub struct NodeInputs {
    pub loadavg: Option<String>,
    pub pressure_cpu: Option<String>,
    pub pressure_memory: Option<String>,
    pub pressure_io: Option<String>,
    pub meminfo: Option<String>,
}

impl NodeInputs {
    /// 从真实 /proc 读取；文件不存在或不可读就留空。
    pub fn read_proc() -> Self {
        let rd = |p: &str| fs::read_to_string(p).ok();
        Self {
            loadavg: rd("/proc/loadavg"),
            pressure_cpu: rd("/proc/pressure/cpu"),
            pressure_memory: rd("/proc/pressure/memory"),
            pressure_io: rd("/proc/pressure/io"),
            meminfo: rd("/proc/meminfo"),
        }
    }
}

/// 纯函数：由文件内容生成样本。
pub fn samples_from_inputs(inputs: &NodeInputs, tags: &Tags, at: SystemTime) -> Vec<Sample> {
    let mut out = Vec::new();
    let with = |extra: &[(&'static str, &str)]| {
        let mut t = tags.clone();
        for (k, v) in extra {
            t.insert(k, (*v).to_owned());
        }
        t
    };

    if let Some(load) = inputs.loadavg.as_deref().and_then(parse_loadavg) {
        for (w, v) in ["1", "5", "15"].into_iter().zip(load) {
            out.push(Sample {
                name: "pawpulse_node_load",
                kind: MetricKind::Gauge,
                value: v,
                tags: with(&[("window", w)]),
                at,
            });
        }
    }

    for (resource, content) in [
        ("cpu", &inputs.pressure_cpu),
        ("memory", &inputs.pressure_memory),
        ("io", &inputs.pressure_io),
    ] {
        let Some(content) = content else { continue };
        let p = parse_pressure(content);
        for (kind, v) in [("some", p.some), ("full", p.full)] {
            if let Some(v) = v {
                out.push(Sample {
                    name: "pawpulse_node_pressure_avg10",
                    kind: MetricKind::Gauge,
                    value: v,
                    tags: with(&[("resource", resource), ("kind", kind)]),
                    at,
                });
            }
        }
    }

    if let Some(content) = inputs.meminfo.as_deref() {
        let m = parse_meminfo(content);
        for (state, v) in [("total", m.total), ("available", m.available)] {
            if let Some(v) = v {
                out.push(Sample {
                    name: "pawpulse_node_memory_bytes",
                    kind: MetricKind::Gauge,
                    // 字节数远小于 2^53，转 f64 无损。
                    value: v as f64,
                    tags: with(&[("state", state)]),
                    at,
                });
            }
        }
    }
    out
}

/// 读 /proc 并生成节点样本。文件缺失（旧内核无 PSI、macOS）则跳过对应指标。
pub fn sample_node(tags: &Tags) -> Vec<Sample> {
    samples_from_inputs(&NodeInputs::read_proc(), tags, SystemTime::now())
}

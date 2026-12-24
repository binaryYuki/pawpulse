//! `pawpulse discover`：列出集群里的 Service，多选后生成 targets ConfigMap 清单。
//!
//! 只读集群、只写本地文件，不 apply。"选择 → 生成"是纯函数（[`build_targets`]、
//! [`render_configmap`]），交互和 IO 在 [`run`] 里。

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, bail};
use clap::Args;

pub use crate::config::extract_targets_yaml;
use crate::config::{TARGETS_KEY, parse_targets};
use crate::model::{
    DEFAULT_DOWN_AFTER, DEFAULT_INTERVAL, DEFAULT_TIMEOUT, ProbeKind, ProbeMode, ProbeSpec,
    ScaledToZero, Scheme, ServicePort, ServiceRef, ServiceView, SinkKind, Target,
};
use crate::{t, tf};

#[derive(Debug, Clone, Args)]
pub struct DiscoverArgs {
    /// ConfigMap manifest file to write
    #[arg(long, short, default_value = "targets.yaml")]
    pub output: PathBuf,
    /// Existing targets file (ConfigMap manifest or plain targets.yaml); its entries are preselected and kept as they are. Defaults to the --output file if that already exists.
    #[arg(long)]
    pub existing: Option<PathBuf>,
    /// Namespace of the ConfigMap
    #[arg(long, default_value = "pawpulse")]
    pub namespace: String,
    /// Name of the ConfigMap
    #[arg(long, default_value = "pawpulse-targets")]
    pub name: String,
    /// Only print what was discovered; no selection, no file written
    #[arg(long)]
    pub dry_run: bool,
    /// Check only, write nothing: exit non-zero if any Service in the existing targets file has backends without a readinessProbe. Meant for CI.
    #[arg(long, conflicts_with_all = ["dry_run", "select"])]
    pub check: bool,
    /// Skip the prompt and select these Services (comma-separated ns/name)
    #[arg(long, value_delimiter = ',')]
    pub select: Option<Vec<ServiceRef>>,
    /// Sinks used by newly added entries
    #[arg(long, value_delimiter = ',', default_value = "betterstack", value_parser = parse_sink)]
    pub sinks: Vec<SinkKind>,
    /// Kubeconfig for the cluster. By default tries KUBECONFIG, the daemon's environment file, ~/.kube/config, then the admin kubeconfig of k3s / rke2 / kubeadm / microk8s
    #[arg(long)]
    pub kubeconfig: Option<PathBuf>,
    /// Seconds to wait for the first cluster sync
    #[arg(long, default_value_t = 30)]
    pub sync_timeout: u64,
}

fn parse_sink(s: &str) -> Result<SinkKind, String> {
    match s {
        "betterstack" => Ok(SinkKind::Betterstack),
        "pulsetic" => Ok(SinkKind::Pulsetic),
        "gatus" => Ok(SinkKind::Gatus),
        other => Err(tf!(
            "unknown sink `{other}`, choose betterstack, pulsetic or gatus",
            "未知 sink `{other}`，可选 betterstack、pulsetic、gatus"
        )),
    }
}

/// 后端有 Pod，但不是每个 Pod 都配了 readinessProbe。这样的 Service 不允许纳管
/// （decisions.md D9）。没有后端 Pod 时无从判断，不算违规，由运行时继续把关。
pub fn missing_readiness_probe(view: &ServiceView) -> bool {
    !view.local_pods.is_empty() && !view.has_readiness_probe
}

/// `services` 中后端没配 readinessProbe 的那些，按 `ns/name` 排序去重。集群里找不到的不算。
pub fn violations<'a>(
    snapshot: &HashMap<ServiceRef, ServiceView>,
    services: impl IntoIterator<Item = &'a ServiceRef>,
) -> Vec<ServiceRef> {
    let mut out: Vec<ServiceRef> = services
        .into_iter()
        .filter(|s| snapshot.get(*s).is_some_and(missing_readiness_probe))
        .cloned()
        .collect();
    out.sort();
    out.dedup();
    out
}

fn violation_message(bad: &[ServiceRef]) -> String {
    let list = bad
        .iter()
        .map(|s| format!("  - {s}"))
        .collect::<Vec<_>>()
        .join("\n");
    tf!(
        "These Services have backend Pods without a readinessProbe and cannot be monitored:\n{list}\n\
         Add a readinessProbe to the workload first (at least one container per Pod), then run again.",
        "以下 Service 的后端 Pod 没有配置 readinessProbe，不能纳管：\n{list}\n\
         请先给对应工作负载加上 readinessProbe（每个 Pod 至少一个容器），再重新运行。"
    )
}

/// 给一个 Service 建议探测：有 readinessProbe.httpGet 用 http（沿用其 scheme），
/// 否则 tcp 打第一个端口对应的 Pod 端口；没有端口时返回 `None`（只看就绪后端数）。
///
/// 模式一律是默认的 `on_failure`：只在就绪数为零时运行，用来说明失败原因。
/// `mode: always` 只能人工写进配置。
pub fn suggest_probe(view: &ServiceView) -> Option<ProbeSpec> {
    let kind = match &view.suggested_http {
        Some(h) => ProbeKind::Http {
            port: h.port,
            path: h.path.clone(),
            scheme: h.scheme,
        },
        // 探测直连 Pod IP，所以用 targetPort，而不是 Service 端口。
        None => ProbeKind::Tcp {
            port: view.ports.first()?.target_port,
        },
    };
    Some(ProbeSpec::new(kind))
}

/// 列表里的一行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub service: ServiceRef,
    pub ports: Vec<ServicePort>,
    pub pods: usize,
    pub workload: String,
    pub probe: Option<ProbeSpec>,
    /// 后端没配 readinessProbe：不能纳管。
    pub missing_readiness_probe: bool,
}

impl fmt::Display for Row {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let ports = self
            .ports
            .iter()
            .map(|p| {
                if p.port == p.target_port {
                    p.port.to_string()
                } else {
                    format!("{}→{}", p.port, p.target_port)
                }
            })
            .collect::<Vec<_>>()
            .join(",");
        let probe = match &self.probe {
            Some(spec) => {
                let what = match &spec.kind {
                    ProbeKind::Http { port, path, scheme } => {
                        let scheme = if *scheme == Scheme::Https {
                            "https"
                        } else {
                            "http"
                        };
                        format!("{scheme} :{port}{path}")
                    }
                    ProbeKind::Tcp { port } => format!("tcp :{port}"),
                };
                match spec.mode {
                    ProbeMode::OnFailure => tf!(
                        "probe {what} when no backend is ready",
                        "就绪数为零时探测 {what}"
                    ),
                    ProbeMode::Always => tf!("probe {what} continuously", "持续探测 {what}"),
                }
            }
            None => t!(
                "ready backend count only (no ports)",
                "仅看就绪后端数（无端口）"
            )
            .to_owned(),
        };
        let note = if self.pods == 0 {
            t!("  [no backend Pods]", "  [无后端 Pod]")
        } else if self.missing_readiness_probe {
            t!(
                "  [✗ no readinessProbe, cannot be monitored]",
                "  [✗ 未配 readinessProbe，不能纳管]"
            )
        } else {
            ""
        };
        write!(
            f,
            "{:<44} {} {:<16} Pod {:<3} {:<28} {}{}",
            self.service.to_string(),
            t!("ports", "端口"),
            ports,
            self.pods,
            self.workload,
            probe,
            note
        )
    }
}

/// 把快照整理成排好序的行：有后端 Pod 的在前，其次按 `ns/name`。
pub fn rows(snapshot: &HashMap<ServiceRef, ServiceView>) -> Vec<Row> {
    let mut rows: Vec<Row> = snapshot
        .values()
        .map(|v| Row {
            service: v.service.clone(),
            ports: v.ports.clone(),
            pods: v.local_pods.len(),
            workload: v
                .workload
                .as_ref()
                .map(|w| format!("{}/{}", w.kind, w.name))
                .unwrap_or_else(|| "-".to_owned()),
            probe: suggest_probe(v),
            missing_readiness_probe: missing_readiness_probe(v),
        })
        .collect();
    rows.sort_by(|a, b| (a.pods == 0, &a.service).cmp(&(b.pods == 0, &b.service)));
    rows
}

/// 由选中列表生成 targets：已有条目原样保留，新条目按建议探测和默认 sink 生成。
/// 结果按 `ns/name` 排序、去重，保证重复运行输出稳定。
///
/// 选中的 Service 里只要有后端没配 readinessProbe 的（包括已有条目），整体报错、不生成。
pub fn build_targets(
    snapshot: &HashMap<ServiceRef, ServiceView>,
    selected: &[ServiceRef],
    existing: &[Target],
    default_sinks: &[SinkKind],
) -> Result<Vec<Target>, String> {
    let bad = violations(snapshot, selected);
    if !bad.is_empty() {
        return Err(violation_message(&bad));
    }
    let existing: HashMap<&ServiceRef, &Target> =
        existing.iter().map(|t| (&t.service, t)).collect();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for service in selected {
        if !seen.insert(service) {
            continue;
        }
        if let Some(t) = existing.get(service) {
            out.push((*t).clone());
            continue;
        }
        let view = snapshot.get(service).ok_or_else(|| {
            tf!(
                "Service `{service}` not found in the cluster",
                "集群里没有 Service `{service}`"
            )
        })?;
        out.push(Target {
            service: service.clone(),
            // 没有端口的 Service 不生成探测，只看就绪后端数。
            probe: suggest_probe(view),
            down_after: DEFAULT_DOWN_AFTER,
            scaled_to_zero: ScaledToZero::default(),
            sinks: default_sinks.to_vec(),
        });
    }
    out.sort_by(|a, b| a.service.cmp(&b.service));
    Ok(out)
}

/// 渲染 targets.yaml 的正文（契约格式）。只输出与默认值不同的可选字段。
pub fn render_targets(targets: &[Target]) -> String {
    if targets.is_empty() {
        return "targets: []\n".to_owned();
    }
    let mut s = String::from("targets:\n");
    for t in targets {
        s.push_str(&format!("  - service: {}\n", t.service));
        if let Some(spec) = &t.probe {
            let mut probe = match &spec.kind {
                ProbeKind::Http { port, path, scheme } => {
                    let mut p = format!("type: http, port: {port}, path: {}", yaml_quote(path));
                    if *scheme == Scheme::Https {
                        p.push_str(", scheme: https");
                    }
                    p
                }
                ProbeKind::Tcp { port } => format!("type: tcp, port: {port}"),
            };
            if spec.mode == ProbeMode::Always {
                probe.push_str(", mode: always");
            }
            if spec.interval != DEFAULT_INTERVAL {
                probe.push_str(&format!(
                    ", interval: {}",
                    humantime::format_duration(spec.interval)
                ));
            }
            if spec.timeout != DEFAULT_TIMEOUT {
                probe.push_str(&format!(
                    ", timeout: {}",
                    humantime::format_duration(spec.timeout)
                ));
            }
            s.push_str(&format!("    probe: {{ {probe} }}\n"));
        }
        if t.down_after != DEFAULT_DOWN_AFTER {
            s.push_str(&format!(
                "    down_after: {}\n",
                humantime::format_duration(t.down_after)
            ));
        }
        if t.scaled_to_zero != ScaledToZero::default() {
            s.push_str(&format!(
                "    scaled_to_zero: {}\n",
                t.scaled_to_zero.as_str()
            ));
        }
        let sinks = t
            .sinks
            .iter()
            .map(|k| k.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        s.push_str(&format!("    sinks: [{sinks}]\n"));
    }
    s
}

/// 双引号 YAML 标量（JSON 字符串是合法的 YAML 双引号标量）。
fn yaml_quote(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| format!("\"{}\"", s.replace('"', "\\\"")))
}

/// 渲染完整的 ConfigMap 清单。
pub fn render_configmap(targets: &[Target], name: &str, namespace: &str) -> String {
    let mut s = tf!(
        "# Generated by `pawpulse discover`. Up/Down is decided by the number of ready backends on this node; the probe only runs\n\
         # when that number is zero, to explain why. Backends must have a readinessProbe: a Service without one cannot be monitored and is reported Down at runtime.\n\
         # You can edit probe / down_after / scaled_to_zero / sinks by hand; existing entries are kept as they are when you run discover again.\n\
         apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: {name}\n  namespace: {namespace}\n\
         data:\n  {TARGETS_KEY}: |\n",
        "# 由 `pawpulse discover` 生成。Up/Down 默认由本节点就绪后端数决定；probe 只在就绪数为零时运行，\n\
         # 用来说明原因。后端必须配 readinessProbe，没配的 Service 不能纳管，运行时会报 Down。\n\
         # 可以手工调整 probe / down_after / scaled_to_zero / sinks，再次运行 discover 时已有条目会原样保留。\n\
         apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: {name}\n  namespace: {namespace}\n\
         data:\n  {TARGETS_KEY}: |\n"
    );
    for line in render_targets(targets).lines() {
        s.push_str("    ");
        s.push_str(line);
        s.push('\n');
    }
    s
}

fn load_existing(path: &Path) -> anyhow::Result<Vec<Target>> {
    let text = std::fs::read_to_string(path)
        .with_context(|| tf!("failed to read {}", "读取 {} 失败", path.display()))?;
    let inner =
        extract_targets_yaml(&text).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?;
    parse_targets(&inner).with_context(|| {
        tf!(
            "invalid targets in {}",
            "{} 里的 targets 无效",
            path.display()
        )
    })
}

pub async fn run(args: DiscoverArgs) -> anyhow::Result<()> {
    // 输出文件会被整个覆盖。把 -o 指到 kubeconfig 这类别的文件上是很容易犯的错，
    // 在连集群、弹出选择界面之前就拦住，而不是等到最后才因解析失败报错。
    if args.output.exists() && !args.check && !args.dry_run {
        load_existing(&args.output).with_context(|| {
            tf!(
                "{} given with -o already exists but is not a targets file; -o is the output file to write (it will be overwritten), \
                 use --kubeconfig for the kubeconfig that reaches the cluster",
                "-o 指定的 {} 已经存在，但不是 targets 文件；-o 是要写入的输出文件（会被覆盖），\
                 访问集群用的 kubeconfig 请用 --kubeconfig",
                args.output.display()
            )
        })?;
    }
    let env = crate::host::HostEnv::load(Path::new(crate::host::ENV_FILE));
    let kubeconfig = crate::host::find_kubeconfig(args.kubeconfig.as_deref(), &env);
    let client = crate::host::kube_client(kubeconfig.as_deref()).await?;
    let mut rx = crate::discovery::spawn_discovery(client, None);
    let snapshot = tokio::time::timeout(Duration::from_secs(args.sync_timeout), async {
        loop {
            if let Some(s) = rx.borrow_and_update().clone() {
                return Ok(s);
            }
            if rx.changed().await.is_err() {
                bail!(t!(
                    "the discovery module exited before the first sync",
                    "发现模块在首次同步前退出"
                ));
            }
        }
    })
    .await
    .context(t!(
        "timed out waiting for the first cluster sync (check the kubeconfig and list permissions)",
        "等待集群首次同步超时（检查 kubeconfig 和 list 权限）"
    ))??;
    drop(rx);

    let rows = rows(&snapshot);
    if args.dry_run {
        for row in &rows {
            println!("{row}");
        }
        eprintln!(
            "{}",
            tf!("{} Services in total", "共 {} 个 Service", rows.len())
        );
        return Ok(());
    }

    let existing_path = args
        .existing
        .clone()
        .or_else(|| args.output.exists().then(|| args.output.clone()));
    let existing = match &existing_path {
        Some(p) => load_existing(p)?,
        None => Vec::new(),
    };
    for t in &existing {
        if !snapshot.contains_key(&t.service) {
            eprintln!(
                "{}",
                tf!(
                    "warning: existing entry {} has no matching Service in the cluster",
                    "警告：已有条目 {} 在集群里找不到对应的 Service",
                    t.service
                )
            );
        }
    }

    if args.check {
        let Some(path) = &existing_path else {
            bail!(t!(
                "--check needs an existing targets file (--existing, or an --output file that already exists)",
                "--check 需要一个已有的 targets 文件（--existing，或 --output 指向的文件已存在）"
            ));
        };
        let bad = violations(&snapshot, existing.iter().map(|t| &t.service));
        if !bad.is_empty() {
            bail!(violation_message(&bad));
        }
        eprintln!(
            "{}",
            tf!(
                "Check passed: the backends of all {1} targets in {0} have a readinessProbe.",
                "检查通过：{} 里的 {} 个 target 后端都配置了 readinessProbe。",
                path.display(),
                existing.len()
            )
        );
        return Ok(());
    }

    let selected: Vec<ServiceRef> = match args.select.clone() {
        Some(s) => s,
        None => prompt(rows, &existing).await?,
    };

    let targets = build_targets(&snapshot, &selected, &existing, &args.sinks)
        .map_err(|e| anyhow::anyhow!(e))?;
    let manifest = render_configmap(&targets, &args.name, &args.namespace);

    // 写文件前回读自检：生成的内容必须能被 run 侧的解析器接受，且语义不变。
    let inner = extract_targets_yaml(&manifest)
        .map_err(|e| anyhow::anyhow!(tf!("self-check failed: {e}", "自检失败: {e}")))?;
    let reparsed = parse_targets(&inner).context(t!(
        "self-check failed: the generated targets do not pass validation",
        "自检失败：生成的 targets 无法通过校验"
    ))?;
    if reparsed != targets {
        bail!(t!(
            "self-check failed: the generated targets do not match what was expected when read back",
            "自检失败：生成的 targets 回读后与预期不一致"
        ));
    }

    std::fs::write(&args.output, manifest)
        .with_context(|| tf!("failed to write {}", "写入 {} 失败", args.output.display()))?;
    eprintln!(
        "{}",
        tf!(
            "Wrote {} ({} targets). Next: create a heartbeat for each target and fill in heartbeats.yaml, then run `pawpulse check`.",
            "已写入 {}（{} 个 target）。下一步：为每个 target 建心跳并填写 heartbeats.yaml，然后运行 `pawpulse check`。",
            args.output.display(),
            targets.len()
        )
    );
    Ok(())
}

async fn prompt(rows: Vec<Row>, existing: &[Target]) -> anyhow::Result<Vec<ServiceRef>> {
    let preselected: HashSet<&ServiceRef> = existing.iter().map(|t| &t.service).collect();
    let defaults: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| preselected.contains(&r.service))
        .map(|(i, _)| i)
        .collect();
    let chosen = tokio::task::spawn_blocking(move || {
        inquire::MultiSelect::new(
            t!(
                "Select the Services to monitor (space to select, enter to confirm)",
                "选择要监控的 Service（空格选中，回车确认）"
            ),
            rows,
        )
        .with_default(&defaults)
        .with_page_size(20)
        .prompt()
    })
    .await
    .context(t!(
        "the interactive task ended unexpectedly",
        "交互任务异常结束"
    ))?
    .context(t!("selection cancelled", "选择被取消"))?;
    Ok(chosen.into_iter().map(|r| r.service).collect())
}

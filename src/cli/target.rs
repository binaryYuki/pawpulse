//! `pawpulse target`：查看、调整已纳管服务的单项设置。
//!
//! 只改本地的 targets 文件，不连集群。"改一项 → 新文件内容"是纯函数（[`plan_scaled_to_zero`]），
//! 面板的接口也用它；读写文件在 [`run`] 里。

use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use clap::{Args, Subcommand};

use crate::cli::discover::{render_configmap, render_targets};
use crate::cli::home::{probe_text, scaled_to_zero_text};
use crate::cli::{service, style};
use crate::config::{TARGETS_KEY, extract_targets_yaml, parse_targets};
use crate::host::{self, HostEnv, Settings};
use crate::model::{ScaledToZero, ServiceRef, Target};
use crate::{t, tf};

#[derive(Debug, Clone, Args)]
pub struct TargetArgs {
    #[command(subcommand)]
    pub action: TargetAction,
}

#[derive(Debug, Clone, Subcommand)]
pub enum TargetAction {
    /// List monitored Services and their settings
    List {
        #[command(flatten)]
        file: FileArgs,
    },
    /// Change a setting of one monitored Service; the daemon picks it up within 10 seconds
    Set {
        /// Service to change (ns/name)
        service: ServiceRef,
        /// What to report when KEDA has scaled the idle Service to zero (Services not scaled by KEDA are always unhealthy without Pods): up = healthy (default), down = unhealthy
        #[arg(long, value_name = "up|down")]
        scaled_to_zero: ScaledToZero,
        #[command(flatten)]
        file: FileArgs,
    },
}

#[derive(Debug, Clone, Args)]
pub struct FileArgs {
    /// Targets file (plain targets.yaml or a ConfigMap manifest). Defaults to TARGETS_FILE from the daemon's environment file
    #[arg(long, short)]
    pub file: Option<PathBuf>,
}

impl FileArgs {
    fn resolve(&self) -> anyhow::Result<PathBuf> {
        if let Some(p) = &self.file {
            return Ok(p.clone());
        }
        Settings::resolve(HostEnv::load(Path::new(host::ENV_FILE)))
            .targets_file
            .context(t!(
                "The daemon's targets come from a ConfigMap, so there is no local file to change.\n\
                 Pass -f with the ConfigMap manifest file, then kubectl apply it yourself.",
                "守护进程的 targets 来自 ConfigMap，这里没有本地文件可改。\n\
                 请用 -f 指定 ConfigMap 清单文件，改完后自行 kubectl apply。"
            ))
    }
}

/// 把 targets 渲染回与原文件相同的形式：原来是 ConfigMap 清单就还是清单（沿用名字和
/// namespace），原来是纯 targets.yaml 就还是纯的。
fn render_like(original: &str, targets: &[Target]) -> String {
    let value: Option<serde_yaml_ng::Value> = serde_yaml_ng::from_str(original).ok();
    let is_manifest = value
        .as_ref()
        .and_then(|v| v.get("data"))
        .and_then(|d| d.get(TARGETS_KEY))
        .is_some();
    if !is_manifest {
        return render_targets(targets);
    }
    let meta = |key: &str, default: &str| {
        value
            .as_ref()
            .and_then(|v| v.get("metadata"))
            .and_then(|m| m.get(key))
            .and_then(|v| v.as_str())
            .unwrap_or(default)
            .to_owned()
    };
    render_configmap(
        targets,
        &meta("name", "pawpulse-targets"),
        &meta("namespace", "pawpulse"),
    )
}

/// 把 `service` 的"缩到 0 时上报什么"改成 `policy` 后的新文件内容。
///
/// 纯函数。`text` 是现有 targets 文件的全文；其它条目和其它字段原样保留（注释不保留）。
/// 返回 `Ok(None)` 表示本来就是这个值，不需要写文件。
pub fn plan_scaled_to_zero(
    text: &str,
    service: &ServiceRef,
    policy: ScaledToZero,
) -> Result<Option<String>, String> {
    let inner = extract_targets_yaml(text)?;
    let mut targets = parse_targets(&inner).map_err(|e| e.to_string())?;
    let target = targets
        .iter_mut()
        .find(|t| &t.service == service)
        .ok_or_else(|| {
            tf!(
                "`{service}` is not a monitored Service, monitor it first",
                "`{service}` 不在已纳管的服务里，请先纳管它"
            )
        })?;
    if target.scaled_to_zero == policy {
        return Ok(None);
    }
    target.scaled_to_zero = policy;

    let out = render_like(text, &targets);
    // 写文件前回读自检：生成的内容必须能被 run 侧的解析器接受，且语义不变。
    let reparsed = extract_targets_yaml(&out)
        .and_then(|inner| parse_targets(&inner).map_err(|e| e.to_string()))
        .map_err(|e| tf!("self-check failed: {e}", "自检失败：{e}"))?;
    if reparsed != targets {
        return Err(t!(
            "self-check failed: the generated targets do not match what was expected when read back",
            "自检失败：生成的 targets 回读后与预期不一致"
        )
        .into());
    }
    Ok(Some(out))
}

fn read(path: &Path) -> anyhow::Result<String> {
    std::fs::read_to_string(path)
        .with_context(|| tf!("failed to read {}", "读取 {} 失败", path.display()))
}

fn list(path: &Path) -> anyhow::Result<()> {
    let text = read(path)?;
    let inner = extract_targets_yaml(&text).map_err(|e| anyhow::anyhow!(e))?;
    let targets = parse_targets(&inner).with_context(|| {
        tf!(
            "invalid targets in {}",
            "{} 里的 targets 无效",
            path.display()
        )
    })?;
    if targets.is_empty() {
        eprintln!(
            "{}",
            tf!(
                "No Services are monitored in {} yet.",
                "{} 里还没有纳管任何服务。",
                path.display()
            )
        );
        return Ok(());
    }
    // 英文说法更长，列宽跟着语言走。
    let zero_width = t!(16, 12);
    println!(
        "{:<44} {:<28} {:<10} {:<zero_width$} SINKS",
        "SERVICE",
        "PROBE",
        "DOWN_AFTER",
        t!("SCALED_TO_0", "缩到 0 时")
    );
    for t in &targets {
        let sinks: Vec<&str> = t.sinks.iter().map(|s| s.as_str()).collect();
        println!(
            "{:<44} {:<28} {:<10} {:<zero_width$} {}",
            t.service.to_string(),
            probe_text(t),
            humantime::format_duration(t.down_after).to_string(),
            scaled_to_zero_text(t.scaled_to_zero),
            sinks.join(",")
        );
    }
    Ok(())
}

fn set(path: &Path, service: &ServiceRef, policy: ScaledToZero) -> anyhow::Result<()> {
    let text = read(path)?;
    let label = scaled_to_zero_text(policy);
    match plan_scaled_to_zero(&text, service, policy).map_err(|e| anyhow::anyhow!(e))? {
        None => style::ok(&tf!(
            "{service} already {label} when scaled to zero, nothing changed",
            "{service} 缩到 0 时本来就是{label}，没有改动"
        )),
        Some(new) => {
            if new.trim().is_empty() {
                bail!(t!(
                    "the generated content is empty, aborting",
                    "生成的内容为空，已中止"
                ));
            }
            service::write_file(path, &new, 0o644)?;
            style::ok(&tf!(
                "{service} now {label} when scaled to zero (written to {})",
                "{service} 缩到 0 时{label}（已写入 {}）",
                path.display()
            ));
            style::hint(t!(
                "The daemon picks it up within 10 seconds; for a ConfigMap manifest, kubectl apply it yourself.",
                "守护进程 10 秒内自动生效；ConfigMap 清单需要自行 kubectl apply。"
            ));
        }
    }
    Ok(())
}

pub fn run(args: TargetArgs) -> anyhow::Result<()> {
    match args.action {
        TargetAction::List { file } => list(&file.resolve()?),
        TargetAction::Set {
            service,
            scaled_to_zero,
            file,
        } => set(&file.resolve()?, &service, scaled_to_zero),
    }
}

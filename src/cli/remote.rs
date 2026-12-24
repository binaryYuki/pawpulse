//! DaemonSet 部署下首页快捷键的替代操作，结果由首页显示在面板里。
//!
//! 在 Pod 外执行 kubectl；在 Pod 里直接请求 Kubernetes API：镜像里没有 kubectl，而且它会和
//! agent 共用容器的内存上限。执行失败（没有权限、超时等）也只是一段要显示的文本。

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use futures::StreamExt;
use k8s_openapi::api::apps::v1::DaemonSet;
use k8s_openapi::api::core::v1::Pod;
use kube::api::{Api, ListParams, LogParams};
use tokio::process::Command;

use crate::cli::home::Action;
use crate::{t, tf};

/// 每个 Pod 取最近多少行日志。
const LOG_TAIL: i64 = 100;
/// `deploy/base` 里容器的名字；写明它，Pod 被注入 sidecar 时也取得对。
const CONTAINER: &str = "pawpulse";
const TIMEOUT: Duration = Duration::from_secs(40);
/// 只保留最后这么多行，免得面板里堆太多内容。
const MAX_LINES: usize = 1000;
/// `deploy/base` 给 DaemonSet 和 Pod 打的标签。
const SELECTOR: &str = "app.kubernetes.io/name=pawpulse";

/// 要在后台执行的一项操作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteCommand {
    /// 外部命令。
    Process { program: String, args: Vec<String> },
    /// 通过 API 读 DaemonSet 和各节点 Pod 的状态。
    ApiStatus { namespace: String },
    /// 通过 API 读各节点 Pod 的日志。
    ApiLogs { namespace: String },
}

impl RemoteCommand {
    /// `action` 在 DaemonSet 部署下对应的操作；没有时返回 `None`。
    pub fn for_action(
        action: Action,
        namespace: &str,
        kubeconfig: Option<&Path>,
        in_pod: bool,
    ) -> Option<Self> {
        let namespace = namespace.to_owned();
        match action {
            Action::Status if in_pod => Some(Self::ApiStatus { namespace }),
            Action::Logs if in_pod => Some(Self::ApiLogs { namespace }),
            Action::Status => Some(Self::kubectl_status(&namespace, kubeconfig)),
            Action::Logs => Some(Self::kubectl_logs(&namespace, kubeconfig)),
            // 容器里存不了 targets，只列出可选的 Service。
            Action::Discover => Some(Self::Process {
                program: "pawpulse".into(),
                args: vec!["discover".into(), "--dry-run".into()],
            }),
            Action::Check | Action::Quit => None,
        }
    }

    fn kubectl_status(namespace: &str, kubeconfig: Option<&Path>) -> Self {
        let args = ["get", "daemonsets,pods", "-l", SELECTOR, "-o", "wide"];
        Self::kubectl(namespace, kubeconfig, &args)
    }

    fn kubectl_logs(namespace: &str, kubeconfig: Option<&Path>) -> Self {
        // 不跟随：命令必须能自己结束，结果才能显示出来。
        let tail = format!("--tail={LOG_TAIL}");
        let args = ["logs", "-l", SELECTOR, &tail, "--prefix"];
        Self::kubectl(namespace, kubeconfig, &args)
    }

    fn kubectl(namespace: &str, kubeconfig: Option<&Path>, args: &[&str]) -> Self {
        let mut all = Vec::new();
        if let Some(path) = kubeconfig {
            all.push(format!("--kubeconfig={}", path.display()));
        }
        all.extend(["-n".to_owned(), namespace.to_owned()]);
        all.extend(args.iter().map(|a| (*a).to_owned()));
        Self::Process {
            program: "kubectl".into(),
            args: all,
        }
    }

    /// 走 API 的操作失败时，可以在别的机器上执行的等价 kubectl 命令。
    pub fn kubectl_equivalent(&self) -> Option<String> {
        match self {
            Self::Process { .. } => None,
            Self::ApiStatus { namespace } => Some(Self::kubectl_status(namespace, None).display()),
            Self::ApiLogs { namespace } => Some(Self::kubectl_logs(namespace, None).display()),
        }
    }

    /// 面板标题。
    pub fn display(&self) -> String {
        match self {
            Self::Process { program, args } => format!("{program} {}", args.join(" ")),
            Self::ApiStatus { namespace } => {
                tf!(
                    "DaemonSet status ({namespace})",
                    "DaemonSet 状态（{namespace}）"
                )
            }
            Self::ApiLogs { namespace } => tf!(
                "Agent logs, last {LOG_TAIL} lines per Pod ({namespace})",
                "agent 日志，每个 Pod 最近 {LOG_TAIL} 行（{namespace}）"
            ),
        }
    }

    /// 执行并收集输出。不会返回错误：失败原因也放在结果的文本里。
    pub async fn run(&self) -> RemoteResult {
        let work = async {
            match self {
                Self::Process { program, args } => run_process(program, args).await,
                Self::ApiStatus { namespace } => match crate::host::kube_client(None).await {
                    Ok(client) => api_status(&client, namespace).await,
                    Err(e) => RemoteResult::failed(format!("{e:#}")),
                },
                Self::ApiLogs { namespace } => match crate::host::kube_client(None).await {
                    Ok(client) => api_logs(&client, namespace).await,
                    Err(e) => RemoteResult::failed(format!("{e:#}")),
                },
            }
        };
        tokio::time::timeout(TIMEOUT, work)
            .await
            .unwrap_or_else(|_| {
                RemoteResult::failed(tf!(
                    "no result after {}s, stopped",
                    "{} 秒没有结果，已终止",
                    TIMEOUT.as_secs()
                ))
            })
    }
}

async fn run_process(program: &str, args: &[String]) -> RemoteResult {
    // 镜像里的二进制不在 PATH 上，调用自己时用实际路径。
    let path = if program == "pawpulse" {
        std::env::current_exe().unwrap_or_else(|_| program.into())
    } else {
        program.into()
    };
    let output = Command::new(path)
        .args(args)
        .stdin(Stdio::null())
        // 首页退出或超时后任务被取消，子进程跟着结束。
        .kill_on_drop(true)
        .output()
        .await;
    match output {
        Ok(out) => {
            let mut lines = clean_lines(&String::from_utf8_lossy(&out.stdout));
            lines.extend(clean_lines(&String::from_utf8_lossy(&out.stderr)));
            if !out.status.success() {
                lines.push(tf!("Command failed: {}", "命令失败：{}", out.status));
            }
            RemoteResult::new(out.status.success(), lines)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            RemoteResult::failed(tf!("{program} not found", "找不到 {program}"))
        }
        Err(e) => RemoteResult::failed(tf!("cannot run {program}: {e}", "无法执行 {program}：{e}")),
    }
}

/// API 错误的展示文本；没权限时说明该改哪里。
fn api_error(what: &str, e: &kube::Error) -> String {
    match e {
        kube::Error::Api(status) if status.code == 403 => tf!(
            "{what}: no permission; apply the Role in deploy/base/role.yaml ({})",
            "{what}：没有权限，请同步 deploy/base/role.yaml 里的 Role（{}）",
            status.message
        ),
        _ => tf!("{what}: {e}", "{what}：{e}"),
    }
}

/// DaemonSet 的就绪数和每个节点上 Pod 的状态。两部分互不影响，读到多少显示多少。
pub async fn api_status(client: &kube::Client, namespace: &str) -> RemoteResult {
    let params = ListParams::default().labels(SELECTOR);
    let sets: Api<DaemonSet> = Api::namespaced(client.clone(), namespace);
    let pods: Api<Pod> = Api::namespaced(client.clone(), namespace);
    let (sets, pods) = tokio::join!(sets.list(&params), pods.list(&params));

    let mut ok = true;
    let mut lines = Vec::new();
    match sets {
        Ok(list) if list.items.is_empty() => {
            ok = false;
            lines.push(t!("DaemonSet not found", "没有找到 DaemonSet").to_owned());
        }
        Ok(list) => lines.extend(list.items.iter().map(|ds| {
            let s = ds.status.clone().unwrap_or_default();
            tf!(
                "DaemonSet {}: {}/{} ready, {} updated, {} available",
                "DaemonSet {}：就绪 {}/{}，已更新 {}，可用 {}",
                ds.metadata.name.as_deref().unwrap_or_default(),
                s.number_ready,
                s.desired_number_scheduled,
                s.updated_number_scheduled.unwrap_or(0),
                s.number_available.unwrap_or(0)
            )
        })),
        Err(e) => {
            ok = false;
            lines.push(api_error("DaemonSet", &e));
        }
    }
    lines.push(String::new());
    match pods {
        Ok(list) => {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs() as i64);
            let mut rows: Vec<[String; 6]> = list.items.iter().map(|p| pod_row(p, now)).collect();
            rows.sort();
            rows.insert(
                0,
                ["NODE", "POD", "READY", "STATUS", "RESTARTS", "AGE"].map(str::to_owned),
            );
            lines.extend(align(&rows));
        }
        Err(e) => {
            ok = false;
            lines.push(api_error("Pod", &e));
        }
    }
    RemoteResult::new(ok, lines)
}

fn pod_row(pod: &Pod, now: i64) -> [String; 6] {
    let status = pod.status.as_ref();
    let containers = status
        .and_then(|s| s.container_statuses.as_deref())
        .unwrap_or_default();
    // 与 kubectl 一致：容器的等待 / 退出原因比 Pod 的 phase 更说明问题。
    let reason = containers.iter().find_map(|c| {
        let state = c.state.as_ref()?;
        let waiting = state.waiting.as_ref().and_then(|w| w.reason.clone());
        waiting.or_else(|| state.terminated.as_ref().and_then(|t| t.reason.clone()))
    });
    let state = if pod.metadata.deletion_timestamp.is_some() {
        "Terminating".to_owned()
    } else {
        reason
            .or_else(|| status.and_then(|s| s.reason.clone()))
            .or_else(|| status.and_then(|s| s.phase.clone()))
            .unwrap_or_else(|| "Unknown".into())
    };
    let spec = pod.spec.as_ref();
    let created = pod.metadata.creation_timestamp.as_ref();
    [
        spec.and_then(|s| s.node_name.clone())
            .unwrap_or_else(|| "-".into()),
        pod.metadata.name.clone().unwrap_or_default(),
        format!(
            "{}/{}",
            containers.iter().filter(|c| c.ready).count(),
            spec.map_or(0, |s| s.containers.len())
        ),
        state,
        containers
            .iter()
            .map(|c| c.restart_count)
            .sum::<i32>()
            .to_string(),
        created.map_or_else(|| "-".into(), |t| short_age(now - t.0.as_second())),
    ]
}

fn short_age(secs: i64) -> String {
    match secs.max(0) {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m", s / 60),
        s if s < 86400 => format!("{}h", s / 3600),
        s => format!("{}d", s / 86400),
    }
}

/// 各列按最宽的单元格对齐（内容都是 ASCII）。
fn align<const N: usize>(rows: &[[String; N]]) -> Vec<String> {
    let widths: [usize; N] =
        std::array::from_fn(|i| rows.iter().map(|r| r[i].len()).max().unwrap_or(0));
    rows.iter()
        .map(|r| {
            let cells: Vec<String> = r
                .iter()
                .zip(widths)
                .map(|(cell, w)| format!("{cell:<w$}"))
                .collect();
            cells.join("  ").trim_end().to_owned()
        })
        .collect()
}

/// 所有 agent Pod 的最近日志，按时间合并，每行带 Pod 名。
pub async fn api_logs(client: &kube::Client, namespace: &str) -> RemoteResult {
    let api: Api<Pod> = Api::namespaced(client.clone(), namespace);
    let pods = match api.list(&ListParams::default().labels(SELECTOR)).await {
        Ok(list) => list.items,
        Err(e) => return RemoteResult::failed(api_error("Pod", &e)),
    };
    let params = LogParams {
        container: Some(CONTAINER.into()),
        tail_lines: Some(LOG_TAIL),
        timestamps: true,
        ..LogParams::default()
    };
    let results: Vec<(String, kube::Result<String>)> =
        futures::stream::iter(pods.into_iter().filter_map(|p| p.metadata.name))
            .map(|name| {
                let (api, params) = (&api, &params);
                async move {
                    let logs = api.logs(&name, params).await;
                    (name, logs)
                }
            })
            .buffer_unordered(8)
            .collect()
            .await;

    let mut entries: Vec<(String, String)> = Vec::new();
    let mut errors = Vec::new();
    for (pod, result) in results {
        match result {
            Ok(text) => entries.extend(clean_lines(&text).into_iter().map(|line| {
                // 行首是 apiserver 加的 RFC 3339 时间，只用来排序。去掉结尾的 Z，
                // 有没有小数秒都能按字符串比较。
                let (time, rest) = line.split_once(' ').unwrap_or((&line, ""));
                (
                    time.trim_end_matches('Z').to_owned(),
                    format!("[{pod}] {rest}"),
                )
            })),
            Err(e) => errors.push(api_error(&pod, &e)),
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let mut lines: Vec<String> = entries.into_iter().map(|(_, line)| line).collect();
    // 错误放最后：面板默认停在末尾。
    let ok = errors.is_empty();
    errors.sort();
    lines.extend(errors);
    RemoteResult::new(ok, lines)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteResult {
    pub ok: bool,
    pub lines: Vec<String>,
}

impl RemoteResult {
    fn new(ok: bool, mut lines: Vec<String>) -> Self {
        lines.drain(..lines.len().saturating_sub(MAX_LINES));
        if lines.is_empty() {
            lines.push(t!("(no output)", "（没有输出）").into());
        }
        Self { ok, lines }
    }

    fn failed(text: String) -> Self {
        Self::new(false, clean_lines(&text))
    }
}

/// 按行拆开，制表符换成空格，去掉会打乱屏幕的控制字符。
fn clean_lines(raw: &str) -> Vec<String> {
    raw.lines()
        .map(|l| {
            l.replace('\t', "    ")
                .chars()
                .filter(|c| !c.is_control())
                .collect()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_is_split_and_control_characters_are_removed() {
        assert_eq!(clean_lines("a\tb\r\n\x07c\n"), ["a    b", "c"]);
    }

    #[tokio::test]
    async fn missing_program_is_reported_as_text() {
        let result = RemoteCommand::Process {
            program: "pawpulse-no-such-program".into(),
            args: vec![],
        }
        .run()
        .await;
        assert!(!result.ok);
        assert!(result.lines[0].contains("pawpulse-no-such-program"));
    }
}

//! 宿主机部署（二进制 + systemd）的约定路径、环境文件读取和 kube 连接。
//!
//! 守护进程的配置全部来自 [`ENV_FILE`]（systemd 的 `EnvironmentFile`）。`check`、首页等命令
//! 不由 systemd 拉起，拿不到这些变量，所以自己读一遍同一个文件，保证看到的和守护进程一致。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::Context;

use crate::{t, tf};

pub const UNIT_NAME: &str = "pawpulse.service";
pub const UNIT_PATH: &str = "/etc/systemd/system/pawpulse.service";
pub const BIN_PATH: &str = "/usr/local/bin/pawpulse";
pub const CONFIG_DIR: &str = "/etc/pawpulse";
pub const ENV_FILE: &str = "/etc/pawpulse/pawpulse.env";
pub const TARGETS_FILE: &str = "/etc/pawpulse/targets.yaml";
pub const HEARTBEATS_FILE: &str = "/etc/pawpulse/heartbeats.yaml";

/// 管理面板（`pawpulse panel`）和把它反代到公网的 cloudflared，各一个单元。
pub const PANEL_UNIT: &str = "pawpulse-panel.service";
pub const TUNNEL_UNIT: &str = "pawpulse-tunnel.service";
/// tunnel 的配置（含 Cloudflare 的 tunnel token），两个单元共用的 `EnvironmentFile`。
pub const TUNNEL_ENV_FILE: &str = "/etc/pawpulse/tunnel.env";
/// 待使用的一次性登录 token 的哈希和过期时间。
pub const LOGIN_TOKEN_FILE: &str = "/etc/pawpulse/panel-login";
pub const PANEL_LISTEN: &str = "127.0.0.1:7781";

/// 常见发行版放管理员 kubeconfig 的位置，`service install` 按顺序找第一个存在的。
pub const KUBECONFIG_CANDIDATES: &[&str] = &[
    "/etc/pawpulse/kubeconfig",
    "/etc/rancher/k3s/k3s.yaml",
    "/etc/rancher/rke2/rke2.yaml",
    "/etc/kubernetes/admin.conf",
    "/var/snap/microk8s/current/credentials/client.config",
];

/// 解析 systemd `EnvironmentFile` 的常用子集：`KEY=VALUE`，`#` / `;` 开头是注释，
/// 值两侧成对的引号会去掉。不处理续行和转义。
pub fn parse_env_file(text: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        let value = ['"', '\'']
            .iter()
            .find_map(|q| value.strip_prefix(*q)?.strip_suffix(*q))
            .unwrap_or(value);
        out.insert(key.trim().to_owned(), value.to_owned());
    }
    out
}

/// 守护进程的环境：环境文件存在时就是它，否则退回当前进程的环境变量。
#[derive(Debug, Clone, Default)]
pub struct HostEnv {
    pub path: PathBuf,
    /// 环境文件是否存在并读到了。
    pub loaded: bool,
    /// 文件存在但读不了（多半是权限：文件是 root 的 0600）。
    pub error: Option<String>,
    vars: HashMap<String, String>,
}

impl HostEnv {
    pub fn load(path: &Path) -> Self {
        let mut env = Self {
            path: path.to_owned(),
            ..Self::default()
        };
        match std::fs::read_to_string(path) {
            Ok(text) => {
                env.vars = parse_env_file(&text);
                env.loaded = true;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => env.error = Some(e.to_string()),
        }
        env
    }

    pub fn from_vars(vars: HashMap<String, String>) -> Self {
        Self {
            loaded: true,
            vars,
            ..Self::default()
        }
    }

    /// 空值按未设置处理。
    ///
    /// 环境文件读到了就只认它：守护进程由 systemd 拉起，看不到当前 shell 的环境变量
    /// （比如 root 的 profile 里指向管理员 kubeconfig 的 `KUBECONFIG`），这里跟着它走，
    /// 体检结果才对得上。没有环境文件时才用进程环境变量。
    pub fn get(&self, key: &str) -> Option<String> {
        let value = if self.loaded {
            self.vars.get(key).cloned()
        } else {
            std::env::var(key).ok()
        };
        value.filter(|v| !v.trim().is_empty())
    }

    pub fn path_of(&self, key: &str) -> Option<PathBuf> {
        self.get(key).map(PathBuf::from)
    }
}

/// 本机主机名的小写形式。kubelet 默认就用它注册节点，所以宿主机模式下可以当节点名的缺省值。
pub fn hostname() -> Option<String> {
    let raw = std::fs::read_to_string("/proc/sys/kernel/hostname")
        .ok()
        .or_else(|| {
            let out = std::process::Command::new("hostname").output().ok()?;
            out.status
                .success()
                .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
        })?;
    let name = raw.trim().to_lowercase();
    (!name.is_empty()).then_some(name)
}

/// 建立 kube 连接。给了 `kubeconfig` 就只用它；否则按 kube 的默认顺序
/// （`KUBECONFIG` → `~/.kube/config` → 集群内 ServiceAccount）。
pub async fn kube_client(kubeconfig: Option<&Path>) -> anyhow::Result<kube::Client> {
    // KUBECONFIG 只指向一个文件时按显式路径处理：出错时能说清是哪个文件、什么原因，
    // 而不是 kube 把各种来源都试一遍之后的一长串。
    let from_env = std::env::var_os("KUBECONFIG")
        .filter(|v| !v.is_empty() && std::env::split_paths(v).count() == 1)
        .map(PathBuf::from);
    let config = match kubeconfig.or(from_env.as_deref()) {
        Some(path) => {
            // kube 的错误会把路径和底层原因各重复一遍，这里只取最底层的原因。
            let file = kube::config::Kubeconfig::read_from(path).map_err(|e| {
                let mut cause: &dyn std::error::Error = &e;
                while let Some(source) = cause.source() {
                    cause = source;
                }
                anyhow::anyhow!(tf!(
                    "failed to read kubeconfig {}: {cause}",
                    "读取 kubeconfig {} 失败：{cause}",
                    path.display()
                ))
            })?;
            kube::Config::from_custom_kubeconfig(file, &kube::config::KubeConfigOptions::default())
                .await
                .with_context(|| {
                    tf!(
                        "kubeconfig {} is invalid",
                        "kubeconfig {} 无效",
                        path.display()
                    )
                })?
        }
        // kube 的原始报错会把每种来源各说一遍，又长又重复；这里只留结论和怎么办。
        None => kube::Config::infer().await.map_err(|_| {
            anyhow::anyhow!(t!(
                "no kubeconfig found: KUBECONFIG is not set, ~/.kube/config does not exist, and not running in a cluster.\n\
                 Pass --kubeconfig <path>, for k3s: --kubeconfig /etc/rancher/k3s/k3s.yaml",
                "找不到 kubeconfig：没有设置 KUBECONFIG，~/.kube/config 不存在，也不在集群内。\n\
                 请用 --kubeconfig <路径> 指定，例如 k3s 是 --kubeconfig /etc/rancher/k3s/k3s.yaml"
            ))
        })?,
    };
    kube::Client::try_from(config)
        .context(t!("failed to create the kube client", "建立 kube 连接失败"))
}

/// 人在终端里敲命令（discover、check、首页）时用哪份 kubeconfig。返回 `None` 表示交给 kube
/// 的默认规则（`KUBECONFIG` 环境变量 → `~/.kube/config` → 集群内）。
///
/// 顺序：命令行给的 → 当前 shell 的 `KUBECONFIG` → 守护进程环境文件里的 → `~/.kube/config`
/// → 各发行版的管理员 kubeconfig。最后一步是为了 k3s 这类节点：`sudo` 之后既没有
/// `KUBECONFIG` 也没有 `/root/.kube/config`，但 `/etc/rancher/k3s/k3s.yaml` 就在那里。
pub fn find_kubeconfig(explicit: Option<&Path>, env: &HostEnv) -> Option<PathBuf> {
    if let Some(p) = explicit {
        return Some(p.to_owned());
    }
    if std::env::var_os("KUBECONFIG").is_some_and(|v| !v.is_empty()) {
        return None;
    }
    if let Some(p) = env.loaded.then(|| env.path_of("KUBECONFIG")).flatten() {
        return Some(p);
    }
    let home_config = std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".kube/config"));
    if home_config.is_some_and(|p| p.exists()) {
        return None;
    }
    KUBECONFIG_CANDIDATES
        .iter()
        .map(PathBuf::from)
        .find(|p| p.exists())
}

/// 当前 kubeconfig 的 context 名，只用于展示。
pub fn kube_context(kubeconfig: Option<&Path>) -> Option<String> {
    let file = match kubeconfig {
        Some(path) => kube::config::Kubeconfig::read_from(path).ok()?,
        None => kube::config::Kubeconfig::read().ok()?,
    };
    file.current_context
}

/// k8s 部署里心跳 Secret 的挂载位置，也是 `run --heartbeats-file` 的缺省值。
pub const IN_CLUSTER_HEARTBEATS_FILE: &str = "/etc/pawpulse/secret/heartbeats.yaml";

/// 守护进程实际会用到的配置，供 `check` 和首页展示。解析顺序与 `pawpulse run` 一致：
/// 进程环境变量 → 环境文件 → 约定路径 / 缺省值。
#[derive(Debug, Clone)]
pub struct Settings {
    pub env: HostEnv,
    pub cluster: Option<String>,
    pub node_name: Option<String>,
    pub kubeconfig: Option<PathBuf>,
    /// `None` 表示 targets 来自 ConfigMap。
    pub targets_file: Option<PathBuf>,
    pub heartbeats_file: PathBuf,
    pub namespace: String,
    pub targets_configmap: String,
}

impl Settings {
    pub fn resolve(env: HostEnv) -> Self {
        // 约定路径只在没有环境文件时作为猜测使用。有环境文件而其中没写 TARGETS_FILE 时，
        // 守护进程走的是 ConfigMap，这里不能替它"找到"本地文件。
        let guess = !env.loaded;
        let existing = |p: &str| (guess && Path::new(p).exists()).then(|| PathBuf::from(p));
        Self {
            cluster: env.get("CLUSTER"),
            node_name: env.get("NODE_NAME").or_else(hostname),
            // 有环境文件时就是守护进程用的那份；没有时按人敲命令的规则去找。
            kubeconfig: if env.loaded {
                env.path_of("KUBECONFIG")
            } else {
                find_kubeconfig(None, &env)
            },
            targets_file: env
                .path_of("TARGETS_FILE")
                .or_else(|| existing(TARGETS_FILE)),
            heartbeats_file: env
                .path_of("HEARTBEATS_FILE")
                .or_else(|| existing(HEARTBEATS_FILE))
                .unwrap_or_else(|| PathBuf::from(IN_CLUSTER_HEARTBEATS_FILE)),
            namespace: env
                .get("POD_NAMESPACE")
                .unwrap_or_else(|| "pawpulse".into()),
            targets_configmap: env
                .get("TARGETS_CONFIGMAP")
                .unwrap_or_else(|| "pawpulse-targets".into()),
            env,
        }
    }

    /// targets 来源的展示文本。
    pub fn targets_source(&self) -> String {
        match &self.targets_file {
            Some(p) => p.display().to_string(),
            None => format!("ConfigMap {}/{}", self.namespace, self.targets_configmap),
        }
    }
}

/// 守护进程能否读这个文件。systemd 单元去掉了全部 capability，所以即使以 root 运行也没有
/// "root 无视权限位"的特权：文件属主不是 root（常见于 scp 上来的 kubeconfig）时读不了。
/// 文件不存在时返回 `Ok`，由别处报告。
pub fn daemon_can_read(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(meta) = std::fs::metadata(path) {
            let world_readable = meta.mode() & 0o004 != 0;
            if meta.uid() != 0 && !world_readable {
                return Err(tf!(
                    "{} is not owned by root and not world-readable, so the daemon cannot read it; run sudo chown root:root {}",
                    "{} 的属主不是 root 且不对所有人可读，守护进程读不了它；请执行 sudo chown root:root {}",
                    path.display(),
                    path.display()
                ));
            }
        }
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

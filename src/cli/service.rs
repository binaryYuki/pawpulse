//! `pawpulse service`：把 agent 装成 systemd 守护进程，以及日常的启停、状态、日志。
//!
//! 生成内容是纯函数（[`render_unit`]、[`render_env`]、[`upsert_env`]），落盘和调 systemctl 在
//! [`run`] 里。只支持 Linux + systemd：agent 读 `/proc`、探测 Pod IP，本来就只能跑在集群节点上。

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, bail};
use clap::{Args, Subcommand};

use crate::cli::style;
use crate::host::{
    self, BIN_PATH, CONFIG_DIR, ENV_FILE, HEARTBEATS_FILE, HostEnv, KUBECONFIG_CANDIDATES,
    TARGETS_FILE, UNIT_NAME, UNIT_PATH,
};

#[derive(Debug, Clone, Args)]
pub struct ServiceArgs {
    #[command(subcommand)]
    pub action: ServiceAction,
}

#[derive(Debug, Clone, Subcommand)]
pub enum ServiceAction {
    /// Install (or upgrade) the systemd service and start it; safe to rerun, existing config is kept
    Install(InstallArgs),
    /// Stop and remove the systemd service
    Uninstall {
        /// Also delete /etc/pawpulse (including heartbeat URLs) and /usr/local/bin/pawpulse
        #[arg(long)]
        purge: bool,
    },
    Start,
    Stop,
    Restart,
    /// systemctl status
    Status,
    /// Follow the journald log
    Logs {
        /// How many recent lines to show first
        #[arg(long, short = 'n', default_value_t = 100)]
        lines: u32,
        /// Print and exit instead of following
        #[arg(long)]
        no_follow: bool,
    },
}

#[derive(Debug, Clone, Args)]
pub struct InstallArgs {
    /// Cluster name, used as a metric tag. Required on first install; later runs reuse the value in the environment file
    #[arg(long)]
    pub cluster: Option<String>,
    /// Node name; must match `kubectl get nodes`. Defaults to the lowercased hostname
    #[arg(long)]
    pub node_name: Option<String>,
    /// Kubeconfig for the cluster. By default looks for the admin kubeconfig of k3s / rke2 / kubeadm / microk8s
    #[arg(long)]
    pub kubeconfig: Option<PathBuf>,
    /// Install and enable only; do not start
    #[arg(long)]
    pub no_start: bool,
}

/// systemd 单元。以 root 运行是因为各发行版的节点 kubeconfig 都是 root 0600；
/// 除此之外把能关的都关掉：只读文件系统、无 capability、只允许 IP 和 unix socket。
pub fn render_unit(bin: &str, env_file: &str) -> String {
    format!(
        "# 由 `pawpulse service install` 生成，重新安装会覆盖。配置改 {env_file}，不要改这里。\n\
[Unit]\n\
Description=PawPulse - in-cluster service probe and heartbeat agent\n\
Documentation=https://github.com/binaryYuki/pawpulse\n\
Wants=network-online.target\n\
After=network-online.target k3s.service k3s-agent.service rke2-server.service rke2-agent.service kubelet.service\n\
\n\
[Service]\n\
Type=simple\n\
EnvironmentFile={env_file}\n\
ExecStart={bin} run\n\
Restart=always\n\
RestartSec=5\n\
# 退出时最多等 5s 在途上报\n\
TimeoutStopSec=15\n\
MemoryMax=128M\n\
\n\
# 加固：进程只需要读配置、读 /proc、发起网络连接\n\
NoNewPrivileges=true\n\
CapabilityBoundingSet=\n\
AmbientCapabilities=\n\
ProtectSystem=strict\n\
ProtectHome=read-only\n\
PrivateTmp=true\n\
PrivateDevices=true\n\
ProtectKernelTunables=true\n\
ProtectKernelModules=true\n\
ProtectKernelLogs=true\n\
ProtectControlGroups=true\n\
ProtectClock=true\n\
ProtectHostname=true\n\
RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX\n\
RestrictNamespaces=true\n\
RestrictRealtime=true\n\
RestrictSUIDSGID=true\n\
LockPersonality=true\n\
MemoryDenyWriteExecute=true\n\
SystemCallArchitectures=native\n\
\n\
[Install]\n\
WantedBy=multi-user.target\n"
    )
}

/// 首次安装时写的环境文件。
pub fn render_env(cluster: &str, node_name: Option<&str>, kubeconfig: &Path) -> String {
    let node = match node_name {
        Some(n) => format!("NODE_NAME={n}"),
        None => "#NODE_NAME=".to_owned(),
    };
    format!(
        "# PawPulse 守护进程的配置（systemd EnvironmentFile）。改完后：sudo pawpulse service restart\n\
\n\
# 集群名，进指标 tag\n\
CLUSTER={cluster}\n\
\n\
# 节点名，必须与 `kubectl get nodes` 一致。不设时取小写主机名\n\
{node}\n\
\n\
# 访问集群用的 kubeconfig\n\
KUBECONFIG={kubeconfig}\n\
\n\
# 监控哪些服务（`pawpulse discover -o` 的输出），改动后 10 秒内自动生效\n\
TARGETS_FILE={TARGETS_FILE}\n\
\n\
# 心跳 URL 与指标 token，改动后 60 秒内自动生效\n\
HEARTBEATS_FILE={HEARTBEATS_FILE}\n\
\n\
# 日志格式：text 或 json\n\
LOG_FORMAT=text\n\
\n\
# 日志级别，例如 info、debug、pawpulse=debug\n\
#RUST_LOG=info\n",
        kubeconfig = kubeconfig.display()
    )
}

/// 在环境文件文本里设置 `key=value`：替换已有的那一行（包括被注释掉的），没有就追加。
/// 其余内容（注释、其它变量）原样保留。
pub fn upsert_env(text: &str, key: &str, value: &str) -> String {
    let is_key = |line: &str| {
        let line = line.trim_start().trim_start_matches('#').trim_start();
        line.strip_prefix(key)
            .is_some_and(|rest| rest.trim_start().starts_with('='))
    };
    let mut replaced = false;
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        if is_key(line) {
            if !replaced {
                out.push(format!("{key}={value}"));
                replaced = true;
            }
        } else {
            out.push(line.to_owned());
        }
    }
    if !replaced {
        out.push(format!("{key}={value}"));
    }
    out.join("\n") + "\n"
}

const TARGETS_TEMPLATE: &str = "\
# 监控哪些服务。用 `sudo pawpulse discover -o /etc/pawpulse/targets.yaml` 交互生成，\n\
# 也可以手写，格式见 README。改动后 10 秒内自动生效，无需重启。\n\
targets: []\n";

const HEARTBEATS_TEMPLATE: &str = "\
# 心跳 URL（等同于密钥，本文件权限应为 0600）。改动后 60 秒内自动生效。\n\
heartbeats: {}\n\
#  命名空间/服务名:\n\
#    betterstack: <Better Stack 心跳 URL>\n\
#    pulsetic: <Pulsetic 心跳 URL>\n\
\n\
# 可选：把指标推到 Better Stack（Prometheus 平台的 Telemetry source）\n\
#metrics:\n\
#  betterstack:\n\
#    host: <ingesting host>\n\
#    token: <source token>\n";

// ---------------------------------------------------------------------------
// 状态
// ---------------------------------------------------------------------------

/// 守护进程状态，供首页展示。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DaemonStatus {
    /// 不是 Linux + systemd。
    Unsupported,
    NotInstalled,
    Active {
        /// systemd 的 ActiveEnterTimestamp 原文。
        since: Option<String>,
    },
    /// 已安装但没在运行；值是 ActiveState（inactive、activating、deactivating…）。
    Inactive(String),
    Failed,
}

/// 解析 `systemctl show -p LoadState -p ActiveState -p ActiveEnterTimestamp` 的输出。
pub fn parse_systemctl_show(text: &str) -> DaemonStatus {
    let field = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
            .map(str::trim)
            .filter(|v| !v.is_empty())
    };
    if field("LoadState") == Some("not-found") {
        return DaemonStatus::NotInstalled;
    }
    match field("ActiveState") {
        Some("active") => DaemonStatus::Active {
            since: field("ActiveEnterTimestamp").map(str::to_owned),
        },
        Some("failed") => DaemonStatus::Failed,
        Some(other) => DaemonStatus::Inactive(other.to_owned()),
        None => DaemonStatus::NotInstalled,
    }
}

pub fn has_systemd() -> bool {
    cfg!(target_os = "linux") && Path::new("/run/systemd/system").exists()
}

/// 查询守护进程当前状态。会执行 `systemctl`，阻塞，别在异步任务里直接调。
pub fn daemon_status() -> DaemonStatus {
    unit_status(UNIT_NAME)
}

/// 任意单元的状态（面板和 tunnel 的单元也用它）。
pub fn unit_status(unit: &str) -> DaemonStatus {
    if !has_systemd() {
        return DaemonStatus::Unsupported;
    }
    let out = Command::new("systemctl")
        .args(["show", unit, "--no-pager"])
        .args(["-p", "LoadState", "-p", "ActiveState"])
        .args(["-p", "ActiveEnterTimestamp"])
        .output();
    match out {
        Ok(out) => parse_systemctl_show(&String::from_utf8_lossy(&out.stdout)),
        Err(_) => DaemonStatus::Unsupported,
    }
}

/// 执行 systemctl 并把 stderr 收回来，而不是打到终端：给没有终端的调用方（面板）用。
pub(crate) fn systemctl_captured(args: &[&str]) -> Result<(), String> {
    if !has_systemd() {
        return Err("这台机器没有 systemd".into());
    }
    let out = Command::new("systemctl")
        .args(args)
        .output()
        .map_err(|e| format!("无法执行 systemctl：{e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    let detail = stderr.lines().last().unwrap_or_default().trim();
    Err(format!("systemctl {} 失败：{detail}", args.join(" ")))
}

// ---------------------------------------------------------------------------
// 落盘与 systemctl
// ---------------------------------------------------------------------------

pub(crate) fn require_systemd() -> anyhow::Result<()> {
    if !cfg!(target_os = "linux") {
        bail!(
            "守护进程只支持 Linux + systemd（当前系统是 {}）。\n\
             agent 要跑在集群节点上；在这台机器上可以用 `pawpulse discover` 生成配置。",
            std::env::consts::OS
        );
    }
    if !has_systemd() {
        bail!("没有检测到 systemd（/run/systemd/system 不存在），无法安装守护进程");
    }
    Ok(())
}

/// 给权限错误补上"请用 sudo"的提示。
pub(crate) fn privileged<T>(result: std::io::Result<T>, what: &str) -> anyhow::Result<T> {
    result.map_err(|e| {
        if e.kind() == std::io::ErrorKind::PermissionDenied {
            anyhow::anyhow!("{what}：权限不足，请用 sudo 运行")
        } else {
            anyhow::anyhow!("{what}：{e}")
        }
    })
}

pub(crate) fn set_mode(path: &Path, mode: u32) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
        Ok(())
    }
}

/// 先写临时文件再 rename，避免留下写了一半的文件；权限在内容写入前就收紧。
pub(crate) fn write_file(path: &Path, content: &str, mode: u32) -> anyhow::Result<()> {
    let what = format!("写入 {}", path.display());
    let tmp = path.with_extension("pawpulse-tmp");
    let write = || -> std::io::Result<()> {
        use std::io::Write;
        let mut file = create_exclusive(&tmp)?;
        set_mode(&tmp, mode)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&tmp, path)
    };
    privileged(cleanup_on_error(write(), &tmp), &what)
}

/// 新建临时文件。`create_new` 遇到已存在的路径（包括别人预先放好的符号链接）会失败而不是
/// 跟着链接去截断别的文件；上次中断留下的残留先删掉。
fn create_exclusive(tmp: &Path) -> std::io::Result<std::fs::File> {
    match std::fs::remove_file(tmp) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(tmp)
}

fn cleanup_on_error<T>(result: std::io::Result<T>, tmp: &Path) -> std::io::Result<T> {
    if result.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    result
}

fn write_if_absent(path: &Path, content: &str, mode: u32) -> anyhow::Result<bool> {
    if path.exists() {
        return Ok(false);
    }
    write_file(path, content, mode)?;
    Ok(true)
}

/// 把当前可执行文件装到 [`BIN_PATH`]。已经是它自己时不动。
pub(crate) fn install_binary() -> anyhow::Result<bool> {
    let current = std::env::current_exe().context("无法确定当前可执行文件的路径")?;
    let current = current.canonicalize().unwrap_or(current);
    let dest = Path::new(BIN_PATH);
    if dest.canonicalize().ok().as_deref() == Some(current.as_path()) {
        return Ok(false);
    }
    let what = format!("安装 {BIN_PATH}");
    // 运行中的二进制不能原地覆盖（ETXTBSY），所以也是先写旁边再 rename。
    let tmp = dest.with_extension("pawpulse-tmp");
    let copy = || -> std::io::Result<()> {
        let mut out = create_exclusive(&tmp)?;
        std::io::copy(&mut std::fs::File::open(&current)?, &mut out)?;
        out.sync_all()?;
        set_mode(&tmp, 0o755)?;
        std::fs::rename(&tmp, dest)
    };
    privileged(cleanup_on_error(copy(), &tmp), &what)?;
    Ok(true)
}

pub(crate) fn systemctl(args: &[&str]) -> anyhow::Result<()> {
    let status = Command::new("systemctl")
        .args(args)
        .status()
        .context("无法执行 systemctl")?;
    if !status.success() {
        bail!(
            "`systemctl {}` 失败（{status}）；没用 sudo 的话请加上",
            args.join(" ")
        );
    }
    Ok(())
}

fn install(args: InstallArgs) -> anyhow::Result<()> {
    require_systemd()?;
    let existing = HostEnv::load(Path::new(ENV_FILE));
    if let Some(e) = &existing.error {
        bail!("读取 {ENV_FILE} 失败（{e}），请用 sudo 运行");
    }
    let first_install = !existing.loaded;

    // 写进环境文件的路径必须是绝对的：守护进程的工作目录是 /，相对路径到那边就找不到了。
    let mut args = args;
    if let Some(p) = &args.kubeconfig {
        let abs = std::path::absolute(p)
            .with_context(|| format!("无法解析 kubeconfig 路径 {}", p.display()))?;
        args.kubeconfig = Some(abs);
    }

    // 先把必填项确定下来，缺了就在动任何文件之前报错。
    let env_text = if first_install {
        let cluster = args
            .cluster
            .clone()
            .context("首次安装需要指定集群名：sudo pawpulse service install --cluster <名称>")?;
        let kubeconfig = match &args.kubeconfig {
            Some(p) => p.clone(),
            None => KUBECONFIG_CANDIDATES
                .iter()
                .map(PathBuf::from)
                .find(|p| p.exists())
                .with_context(|| {
                    format!(
                        "找不到 kubeconfig（找过：{}）。\n\
                         agent 节点上通常没有管理员 kubeconfig，请按部署文档生成一份只读的，\n\
                         放到 {CONFIG_DIR}/kubeconfig 或用 --kubeconfig 指定。",
                        KUBECONFIG_CANDIDATES.join("、")
                    )
                })?,
        };
        render_env(&cluster, args.node_name.as_deref(), &kubeconfig)
    } else {
        // 重装 / 升级：保留现有文件，只改这次明确给出的项。
        let mut text =
            std::fs::read_to_string(ENV_FILE).with_context(|| format!("读取 {ENV_FILE} 失败"))?;
        if let Some(v) = &args.cluster {
            text = upsert_env(&text, "CLUSTER", v);
        }
        if let Some(v) = &args.node_name {
            text = upsert_env(&text, "NODE_NAME", v);
        }
        if let Some(v) = &args.kubeconfig {
            text = upsert_env(&text, "KUBECONFIG", &v.display().to_string());
        }
        text
    };
    // 守护进程读不了的文件现在就报出来，而不是装完之后在日志里反复重启。
    let vars = host::parse_env_file(&env_text);
    for key in ["KUBECONFIG", "TARGETS_FILE", "HEARTBEATS_FILE"] {
        let Some(path) = vars.get(key).map(PathBuf::from) else {
            continue;
        };
        if key == "KUBECONFIG" && !path.exists() {
            bail!("kubeconfig {} 不存在", path.display());
        }
        host::daemon_can_read(&path).map_err(|e| anyhow::anyhow!(e))?;
    }

    style::step("安装二进制");
    if install_binary()? {
        style::ok(&format!("{BIN_PATH}（v{}）", env!("CARGO_PKG_VERSION")));
    } else {
        style::ok(&format!("{BIN_PATH} 已是当前版本"));
    }

    style::step("写入配置");
    let dir = Path::new(CONFIG_DIR);
    privileged(std::fs::create_dir_all(dir), &format!("创建 {CONFIG_DIR}"))?;
    privileged(set_mode(dir, 0o750), &format!("创建 {CONFIG_DIR}"))?;
    write_file(Path::new(ENV_FILE), &env_text, 0o600)?;
    style::ok(&format!(
        "{ENV_FILE}{}",
        if first_install {
            ""
        } else {
            "（已保留原有内容）"
        }
    ));
    for (path, template, mode) in [
        (TARGETS_FILE, TARGETS_TEMPLATE, 0o644),
        (HEARTBEATS_FILE, HEARTBEATS_TEMPLATE, 0o600),
    ] {
        if write_if_absent(Path::new(path), template, mode)? {
            style::ok(&format!("{path}（模板）"));
        } else {
            style::ok(&format!("{path} 已存在，保留"));
        }
    }

    style::step("注册 systemd 服务");
    write_file(
        Path::new(UNIT_PATH),
        &render_unit(BIN_PATH, ENV_FILE),
        0o644,
    )?;
    systemctl(&["daemon-reload"])?;
    systemctl(&["enable", UNIT_NAME])?;
    if args.no_start {
        style::ok(&format!("{UNIT_NAME} 已 enable，未启动（--no-start）"));
    } else {
        // restart 而不是 start：升级时要换上新二进制。
        systemctl(&["restart", UNIT_NAME])?;
        style::ok(&format!("{UNIT_NAME} 已启动，并设为开机自启"));
    }
    // 升级时面板如果开着，也要换上新二进制；没开就不动它。
    let _ = systemctl_captured(&["try-restart", host::PANEL_UNIT]);

    eprintln!();
    eprintln!("{}", style::bold("接下来"));
    eprintln!("  1. 选择要监控的服务   sudo pawpulse discover -o {TARGETS_FILE}");
    eprintln!("  2. 填入心跳 URL       sudo ${{EDITOR:-vi}} {HEARTBEATS_FILE}");
    eprintln!("  3. 体检               sudo pawpulse check");
    eprintln!("  4. 看日志             pawpulse service logs");
    style::hint("配置文件改动会自动生效，不需要重启服务。");
    Ok(())
}

fn uninstall(purge: bool) -> anyhow::Result<()> {
    require_systemd()?;
    // 监控都卸了，就不该再留一个挂在公网上的管理面板。
    crate::cli::tunnel::remove(false, true)?;
    style::step("移除 systemd 服务");
    if Path::new(UNIT_PATH).exists() {
        // 服务本来就没在跑时 disable --now 也可能报错，所以不看它的返回值，而是直接确认
        // 进程确实停了：还在跑就不能删单元文件和配置，否则会留下一个没人管的进程。
        let _ = Command::new("systemctl")
            .args(["disable", "--now", UNIT_NAME])
            .status();
        if matches!(daemon_status(), DaemonStatus::Active { .. }) {
            bail!(
                "{UNIT_NAME} 没能停下来，已中止卸载；请先执行 sudo systemctl stop {UNIT_NAME} 并查看日志"
            );
        }
        privileged(
            std::fs::remove_file(UNIT_PATH),
            &format!("删除 {UNIT_PATH}"),
        )?;
        systemctl(&["daemon-reload"])?;
        style::ok(&format!("{UNIT_NAME} 已停止并移除"));
    } else {
        style::ok(&format!("{UNIT_NAME} 本来就没有安装"));
    }
    if purge {
        style::step("清理配置与二进制");
        for path in [CONFIG_DIR, BIN_PATH] {
            let p = Path::new(path);
            let result = if p.is_dir() {
                std::fs::remove_dir_all(p)
            } else {
                std::fs::remove_file(p)
            };
            match result {
                Ok(()) => style::ok(&format!("已删除 {path}")),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => privileged(Err(e), &format!("删除 {path}"))?,
            }
        }
    } else {
        style::hint(&format!(
            "保留了 {CONFIG_DIR} 和 {BIN_PATH}；要一并删除请加 --purge。"
        ));
    }
    Ok(())
}

/// 把 systemctl / journalctl 的输出直接交给终端，退出码原样带出去。
fn passthrough(program: &str, args: &[String]) -> anyhow::Result<()> {
    require_systemd()?;
    let status = Command::new(program)
        .args(args)
        .status()
        .with_context(|| format!("无法执行 {program}"))?;
    if !status.success() {
        std::process::exit(status.code().unwrap_or(1));
    }
    Ok(())
}

pub fn status() -> anyhow::Result<()> {
    passthrough(
        "systemctl",
        &["status".into(), UNIT_NAME.into(), "--no-pager".into()],
    )
}

pub fn logs(lines: u32, follow: bool) -> anyhow::Result<()> {
    unit_logs(UNIT_NAME, lines, follow)
}

pub(crate) fn unit_logs(unit: &str, lines: u32, follow: bool) -> anyhow::Result<()> {
    let mut args = vec![
        "-u".to_owned(),
        unit.to_owned(),
        "-n".to_owned(),
        lines.to_string(),
    ];
    if follow {
        args.push("-f".to_owned());
    } else {
        args.push("--no-pager".to_owned());
    }
    passthrough("journalctl", &args)
}

pub fn run(args: ServiceArgs) -> anyhow::Result<()> {
    match args.action {
        ServiceAction::Install(a) => install(a),
        ServiceAction::Uninstall { purge } => uninstall(purge),
        ServiceAction::Start => require_systemd().and_then(|()| systemctl(&["start", UNIT_NAME])),
        ServiceAction::Stop => require_systemd().and_then(|()| systemctl(&["stop", UNIT_NAME])),
        ServiceAction::Restart => {
            require_systemd().and_then(|()| systemctl(&["restart", UNIT_NAME]))
        }
        ServiceAction::Status => status(),
        ServiceAction::Logs { lines, no_follow } => logs(lines, !no_follow),
    }
}

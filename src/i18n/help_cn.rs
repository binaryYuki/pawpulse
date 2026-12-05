//! 命令行帮助的中文翻译：英文原文 → 中文。
//!
//! clap 的帮助文字来自各参数上的文档注释，那里写的是英文（默认语言）。中文在这里按原文查表，
//! 由 [`localize`] 在解析命令行之前换上。新增或改动帮助文字时要同步这张表：
//! `tests/i18n.rs` 会检查每一条帮助都查得到。

/// (英文原文, 中文)
pub const HELP: &[(&str, &str)] = &[
    (
        "List Services through a kubeconfig, pick the ones to monitor, and write a targets file",
        "用 kubeconfig 列出 Service，多选后生成 targets 文件",
    ),
    (
        "Run the agent: evaluate the selected Services and report heartbeats (this is what the daemon runs)",
        "运行 agent：评估选中的服务并上报心跳（守护进程执行的就是它）",
    ),
    (
        "Preflight: validate the targets file, the heartbeats file and cluster connectivity",
        "体检：校验 targets、心跳文件和集群连通性",
    ),
    (
        "Show or change settings of monitored Services: list / set (for example what to report when scaled to zero)",
        "查看、调整已纳管服务的设置：list / set（例如缩到 0 时上报正常还是异常）",
    ),
    (
        "Manage the systemd daemon: install / uninstall / start / stop / restart / status / logs",
        "管理 systemd 守护进程：install / uninstall / start / stop / restart / status / logs",
    ),
    (
        "Publish the web panel through a Cloudflare Tunnel: wizard, on / off / status / token / logs",
        "用 Cloudflare Tunnel 把 Web 管理面板放到公网：向导、on / off / status / token / logs",
    ),
    (
        "Upgrade to the latest release and restart the running services; --check only checks",
        "升级到最新发布的版本并重启在跑的服务；--check 只检查",
    ),
    (
        "Run the web panel (loopback only; normally started by the systemd unit that `pawpulse tunnel` sets up)",
        "运行 Web 管理面板（只监听本机；通常由 `pawpulse tunnel` 配好的 systemd 单元启动）",
    ),
    (
        "The daemon's environment file; CLUSTER, KUBECONFIG, TARGETS_FILE and the like are taken from it",
        "守护进程的环境文件；其中的 CLUSTER、KUBECONFIG、TARGETS_FILE 等会被采用",
    ),
    (
        "Targets file (default: TARGETS_FILE from the environment file, otherwise the ConfigMap in the cluster)",
        "targets 文件（缺省：环境文件里的 TARGETS_FILE，否则读集群里的 ConfigMap）",
    ),
    (
        "Heartbeats file (default: HEARTBEATS_FILE from the environment file)",
        "心跳文件（缺省：环境文件里的 HEARTBEATS_FILE）",
    ),
    (
        "Validate local files only; do not connect to the cluster",
        "只校验本地文件，不连集群",
    ),
    (
        "ConfigMap manifest file to write",
        "输出的 ConfigMap 清单文件",
    ),
    (
        "Existing targets file (ConfigMap manifest or plain targets.yaml); its entries are preselected and kept as they are. Defaults to the --output file if that already exists.",
        "已有的 targets 文件（ConfigMap 清单或纯 targets.yaml）；其中的条目会被预选并原样保留。缺省时如果 --output 指向的文件已存在就用它。",
    ),
    ("Namespace of the ConfigMap", "ConfigMap 所在 namespace"),
    ("Name of the ConfigMap", "ConfigMap 名"),
    (
        "Only print what was discovered; no selection, no file written",
        "只打印发现结果，不选择、不写文件",
    ),
    (
        "Check only, write nothing: exit non-zero if any Service in the existing targets file has backends without a readinessProbe. Meant for CI.",
        "只检查不生成：已有 targets 文件里只要有后端没配 readinessProbe 的 Service 就以非零状态退出。适合放进 CI。",
    ),
    (
        "Skip the prompt and select these Services (comma-separated ns/name)",
        "跳过交互，直接选中这些 Service（逗号分隔的 ns/name）",
    ),
    (
        "Sinks used by newly added entries",
        "新增条目默认使用的 sink",
    ),
    (
        "Kubeconfig for the cluster. By default tries KUBECONFIG, the daemon's environment file, ~/.kube/config, then the admin kubeconfig of k3s / rke2 / kubeadm / microk8s",
        "访问集群用的 kubeconfig。缺省依次尝试 KUBECONFIG、守护进程的环境文件、~/.kube/config、k3s / rke2 / kubeadm / microk8s 的管理员 kubeconfig",
    ),
    (
        "Seconds to wait for the first cluster sync",
        "等待集群首次同步的超时秒数",
    ),
    (
        "Install (or upgrade) the systemd service and start it; safe to rerun, existing config is kept",
        "安装（或升级）systemd 服务并启动；可重复执行，已有配置会保留",
    ),
    (
        "Stop and remove the systemd service",
        "停止并移除 systemd 服务",
    ),
    (
        "Also delete /etc/pawpulse (including heartbeat URLs) and /usr/local/bin/pawpulse",
        "同时删除 /etc/pawpulse（含心跳 URL）和 /usr/local/bin/pawpulse",
    ),
    ("Follow the journald log", "跟随查看 journald 日志"),
    ("How many recent lines to show first", "先显示最近多少行"),
    ("Print and exit instead of following", "打印后退出，不跟随"),
    (
        "Cluster name, used as a metric tag. Required on first install; later runs reuse the value in the environment file",
        "集群名，进指标 tag。首次安装必填，之后沿用环境文件里的值",
    ),
    (
        "Node name; must match `kubectl get nodes`. Defaults to the lowercased hostname",
        "节点名，必须与 `kubectl get nodes` 一致。缺省由守护进程取小写主机名",
    ),
    (
        "Kubeconfig for the cluster. By default looks for the admin kubeconfig of k3s / rke2 / kubeadm / microk8s",
        "访问集群用的 kubeconfig。缺省自动查找 k3s / rke2 / kubeadm / microk8s 的管理员 kubeconfig",
    ),
    (
        "Install and enable only; do not start",
        "只安装和 enable，不启动",
    ),
    (
        "Turn the configured tunnel and panel back on and print a new login link",
        "重新打开已配置好的 tunnel 和面板，并给出新的登录链接",
    ),
    (
        "Turn the tunnel and panel off (the panel leaves the internet at once; config is kept, so `on` works again)",
        "关闭 tunnel 和面板（面板立即从公网消失；配置保留，可以再 on）",
    ),
    (
        "Also delete the tunnel config (including the Cloudflare token) and both systemd units",
        "同时删除 tunnel 配置（含 Cloudflare token）和两个 systemd 单元",
    ),
    (
        "Show the mode, the public address and the state of both units",
        "查看模式、公网地址和两个单元的状态",
    ),
    (
        "Create a new one-time login link (valid for 10 minutes, usable once)",
        "生成一个新的一次性登录链接（10 分钟内有效，只能用一次）",
    ),
    ("Show the cloudflared log", "查看 cloudflared 的日志"),
    (
        "Use a temporary address (*.trycloudflare.com); no Cloudflare account needed",
        "用临时地址（*.trycloudflare.com），不需要 Cloudflare 账号",
    ),
    (
        "Read the Cloudflare tunnel token from a file (with --hostname, for scripts)",
        "从文件读取 Cloudflare tunnel token（配合 --hostname，用于脚本）",
    ),
    (
        "Public hostname configured for this tunnel in the Cloudflare dashboard, for example pawpulse.example.com",
        "在 Cloudflare 后台给这个 tunnel 配的公网域名，例如 pawpulse.example.com",
    ),
    ("Local address the panel listens on", "面板监听的本机地址"),
    (
        "Path to cloudflared. By default searches common locations and PATH, and offers to download it if missing",
        "cloudflared 的路径。缺省在常见位置和 PATH 里找，找不到就询问是否下载",
    ),
    (
        "Download cloudflared without asking when it is needed",
        "需要下载 cloudflared 时不询问，直接下载",
    ),
    (
        "List monitored Services and their settings",
        "列出已纳管的服务及其设置",
    ),
    (
        "Change a setting of one monitored Service; the daemon picks it up within 10 seconds",
        "修改一个已纳管服务的设置；守护进程 10 秒内自动生效",
    ),
    ("Service to change (ns/name)", "要修改的服务（ns/name）"),
    (
        "What to report when KEDA has scaled the idle Service to zero (Services not scaled by KEDA are always unhealthy without Pods): up = healthy (default), down = unhealthy",
        "服务被 KEDA 空闲缩到 0 时上报什么（不由 KEDA 伸缩的服务没有 Pod 一律报异常）：up = 正常（默认），down = 异常",
    ),
    (
        "Targets file (plain targets.yaml or a ConfigMap manifest). Defaults to TARGETS_FILE from the daemon's environment file",
        "targets 文件（纯 targets.yaml 或 ConfigMap 清单）。缺省用守护进程环境文件里的 TARGETS_FILE",
    ),
    (
        "Listen address; must be a loopback address",
        "监听地址，必须是回环地址",
    ),
    (
        "File holding the pending login token",
        "待使用的登录 token 记录文件",
    ),
    ("The daemon's environment file", "守护进程的环境文件"),
    (
        "Only check whether a newer version exists; do not install",
        "只检查有没有新版本，不安装",
    ),
    (
        "Install a specific version (such as v0.3.1) instead of the latest release. Can be used to downgrade",
        "安装指定版本（如 v0.3.1），缺省为最新发布。可以用来降级",
    ),
    (
        "Reinstall even when the version is the same",
        "版本相同也重新安装",
    ),
    (
        "Do not restart the daemon and the panel afterwards",
        "装完不重启守护进程和面板",
    ),
    (
        "Name of this node. Injected by the downward API (spec.nodeName) in a cluster; defaults to the lowercased hostname on a host",
        "本节点名。集群内由 downward API（spec.nodeName）注入；宿主机上缺省取小写主机名",
    ),
    (
        "IP of this node (downward API status.hostIP)",
        "本节点 IP（downward API status.hostIP）",
    ),
    (
        "Namespace the agent runs in, used to find the targets ConfigMap",
        "agent 所在 namespace，用于查找 targets ConfigMap",
    ),
    ("Cluster name, used as a metric tag", "集群名，进指标 tag"),
    (
        "Read targets from a local file and hot-reload it (host mode); when unset, watch the ConfigMap above",
        "从本地文件读 targets 并热加载（宿主机模式）；不设则 watch 上面的 ConfigMap",
    ),
    (
        "In-cluster service health and heartbeat agent",
        "集群内服务探测与心跳 agent",
    ),
    (
        "Run without a subcommand to open the interactive home screen.",
        "不带子命令运行会打开交互式首页。",
    ),
    (
        "Change PawPulse's own settings: language",
        "调整 PawPulse 自身的设置：language",
    ),
    (
        "Show or set the interface language (en or cn). Without a value, prints the current one",
        "查看或设置界面语言（en 或 cn）。不带值时显示当前语言",
    ),
    (
        "Language to switch to: en or cn",
        "要切换到的语言：en 或 cn",
    ),
    ("Print help", "显示帮助"),
    ("Print version", "显示版本号"),
    (
        "Print this message or the help of the given subcommand(s)",
        "显示本帮助，或指定子命令的帮助",
    ),
];

pub fn lookup(en: &str) -> Option<&'static str> {
    // clap 会去掉文档注释末尾的句号，比较时两边都不带。
    let key = |s: &'static str| s.trim_end_matches('.');
    let en = en.trim_end_matches('.');
    HELP.iter().find(|(k, _)| key(k) == en).map(|(_, cn)| *cn)
}

fn translated(text: Option<&clap::builder::StyledStr>) -> Option<&'static str> {
    lookup(text?.to_string().trim())
}

/// 把一棵命令树的帮助文字换成中文；查不到的保持英文。
pub fn localize(mut command: clap::Command) -> clap::Command {
    // 先 build：clap 自己加的 `--help` / `--version` / `help` 子命令这时才出现，才能一并翻译。
    command.build();
    translate(command)
}

fn translate(command: clap::Command) -> clap::Command {
    let mut command = command.mut_args(|arg| {
        let help = translated(arg.get_help());
        let long = translated(arg.get_long_help());
        let arg = match help {
            Some(cn) => arg.help(cn),
            None => arg,
        };
        match long {
            Some(cn) => arg.long_help(cn),
            None => arg,
        }
    });
    if let Some(cn) = translated(command.get_about()) {
        command = command.about(cn);
    }
    if let Some(cn) = translated(command.get_long_about()) {
        command = command.long_about(cn);
    }
    if let Some(cn) = translated(command.get_after_help()) {
        command = command.after_help(cn);
    }
    command.mut_subcommands(translate)
}

/// 命令树里所有帮助文字的英文原文（给测试核对翻译表用）。
pub fn help_texts(command: &clap::Command, out: &mut Vec<String>) {
    let mut push = |text: Option<&clap::builder::StyledStr>| {
        if let Some(t) = text {
            out.push(t.to_string().trim().to_owned());
        }
    };
    push(command.get_about());
    push(command.get_long_about());
    push(command.get_after_help());
    for arg in command.get_arguments() {
        push(arg.get_help());
        push(arg.get_long_help());
    }
    for sub in command.get_subcommands() {
        help_texts(sub, out);
    }
}

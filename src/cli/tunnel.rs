//! `pawpulse tunnel`：用 Cloudflare Tunnel 把管理面板（`pawpulse panel`）临时或长期暴露到公网。
//!
//! 两个 systemd 单元，都和监控守护进程分开，不影响它的加固：
//! - [`PANEL_UNIT`]：面板，只监听回环地址；
//! - [`TUNNEL_UNIT`]：cloudflared，把公网域名反代到面板。
//!
//! 两种模式：
//! - `token`：在 Cloudflare Zero Trust 后台建好 tunnel，把 token 交给这里，域名固定；
//! - `quick`：不需要账号，cloudflared 临时分配一个 `*.trycloudflare.com` 地址，每次启动都变。
//!
//! 生成内容和输入校验是纯函数，落盘、下载和 systemctl 在 [`run`] 里。

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{Context, bail};
use clap::{Args, Subcommand};

use crate::cli::service::{
    self, DaemonStatus, install_binary, privileged, require_systemd, set_mode, systemctl,
    unit_status, write_file,
};
use crate::cli::style;
use crate::host::{
    self, BIN_PATH, CONFIG_DIR, LOGIN_TOKEN_FILE, PANEL_LISTEN, PANEL_UNIT, TUNNEL_ENV_FILE,
    TUNNEL_UNIT,
};
use crate::panel::auth;
use crate::{t, tf};

const CLOUDFLARED_INSTALL_PATH: &str = "/usr/local/bin/cloudflared";
const CLOUDFLARED_SEARCH: &[&str] = &[
    "/usr/local/bin/cloudflared",
    "/usr/bin/cloudflared",
    "/opt/homebrew/bin/cloudflared",
];
const CLOUDFLARED_RELEASES: &str =
    "https://github.com/cloudflare/cloudflared/releases/latest/download";

#[derive(Debug, Clone, Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct TunnelArgs {
    #[command(subcommand)]
    pub action: Option<TunnelAction>,
    #[command(flatten)]
    pub setup: SetupArgs,
}

#[derive(Debug, Clone, Subcommand)]
pub enum TunnelAction {
    /// Turn the configured tunnel and panel back on and print a new login link
    On,
    /// Turn the tunnel and panel off (the panel leaves the internet at once; config is kept, so `on` works again)
    Off {
        /// Also delete the tunnel config (including the Cloudflare token) and both systemd units
        #[arg(long)]
        purge: bool,
    },
    /// Show the mode, the public address and the state of both units
    Status,
    /// Create a new one-time login link (valid for 10 minutes, usable once)
    Token,
    /// Show the cloudflared log
    Logs {
        #[arg(long, short = 'n', default_value_t = 100)]
        lines: u32,
        #[arg(long)]
        no_follow: bool,
    },
}

/// 不带子命令时进入配置向导；给了 `--quick` 或 `--token-file` 就不再提问。
#[derive(Debug, Clone, Args)]
pub struct SetupArgs {
    /// Use a temporary address (*.trycloudflare.com); no Cloudflare account needed
    #[arg(long, conflicts_with_all = ["token_file", "hostname"])]
    pub quick: bool,
    /// Read the Cloudflare tunnel token from a file (with --hostname, for scripts)
    #[arg(long, requires = "hostname")]
    pub token_file: Option<PathBuf>,
    /// Public hostname configured for this tunnel in the Cloudflare dashboard, for example pawpulse.example.com
    #[arg(long)]
    pub hostname: Option<String>,
    /// Local address the panel listens on
    #[arg(long, default_value = PANEL_LISTEN)]
    pub listen: SocketAddr,
    /// Path to cloudflared. By default searches common locations and PATH, and offers to download it if missing
    #[arg(long)]
    pub cloudflared: Option<PathBuf>,
    /// Download cloudflared without asking when it is needed
    #[arg(long, short = 'y')]
    pub yes: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Token,
    Quick,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Token => "token",
            Self::Quick => "quick",
        }
    }
}

// ---------------------------------------------------------------------------
// 纯函数：校验与生成
// ---------------------------------------------------------------------------

/// 整理用户粘贴的 tunnel token。后台给的是一整条命令
/// （`cloudflared service install eyJ...`），直接粘过来也认：取最后一段。
pub fn normalize_token(input: &str) -> Result<String, String> {
    let token = input.split_whitespace().next_back().unwrap_or_default();
    let valid_chars = token
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=' | b'-' | b'_'));
    if token.len() < 40 || !valid_chars {
        return Err(t!(
            "This does not look like a Cloudflare tunnel token: it is a long string starting with eyJ, shown when you create the tunnel in the Zero Trust dashboard",
            "这不像 Cloudflare 的 tunnel token：它是一长串以 eyJ 开头的字符，在 Zero Trust 后台创建 tunnel 时给出"
        )
        .into());
    }
    Ok(token.to_owned())
}

/// 整理公网域名：去掉协议、路径和首尾空白，转小写。
pub fn normalize_hostname(input: &str) -> Result<String, String> {
    let host = input.trim();
    let host = host
        .strip_prefix("https://")
        .or_else(|| host.strip_prefix("http://"))
        .unwrap_or(host);
    let host = host
        .split('/')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let label_ok = |label: &str| {
        !label.is_empty()
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    };
    if host.len() > 253 || !host.contains('.') || !host.split('.').all(label_ok) {
        return Err(tf!(
            "`{}` is not a valid hostname; expected something like pawpulse.example.com",
            "`{}` 不是有效的域名，应形如 pawpulse.example.com",
            input.trim()
        ));
    }
    Ok(host)
}

/// tunnel 的环境文件。`TUNNEL_TOKEN` 是 cloudflared 自己认的变量名，其余只给本程序看。
pub fn render_tunnel_env(
    mode: Mode,
    token: Option<&str>,
    hostname: Option<&str>,
    listen: SocketAddr,
) -> String {
    // 只有这一行注释按界面语言生成，其余每一行与语言无关。
    let comment = t!(
        "# Generated by `pawpulse tunnel`; reconfiguring overwrites it. Holds the Cloudflare tunnel token, keep mode 0600.",
        "# 由 `pawpulse tunnel` 生成，重新配置会覆盖。里面有 Cloudflare 的 tunnel token，权限保持 0600。"
    );
    let mut text = format!(
        "{comment}\n\
         PAWPULSE_TUNNEL_MODE={}\n\
         PAWPULSE_PANEL_LISTEN={listen}\n",
        mode.as_str()
    );
    if let Some(h) = hostname {
        text.push_str(&format!("PAWPULSE_TUNNEL_HOSTNAME={h}\n"));
    }
    if let Some(t) = token {
        text.push_str(&format!("TUNNEL_TOKEN={t}\n"));
    }
    text
}

/// 面板的单元。它要写 /etc/pawpulse、调用 systemctl，所以保留 root 的 capability，
/// 但文件系统除了配置目录都是只读的。
///
/// 只有 `#` 开头的注释行按界面语言生成，其余每一行与语言无关。
pub fn render_panel_unit(bin: &str, env_file: &str, config_dir: &str) -> String {
    let c_head = t!(
        "# Generated by `pawpulse tunnel`; reconfiguring overwrites it.",
        "# 由 `pawpulse tunnel` 生成，重新配置会覆盖。"
    );
    let c_home = t!(
        "# read-only rather than true: the kubeconfig may live under /root and must be the same file the daemon sees",
        "# read-only 而不是 true：kubeconfig 可能就放在 /root 下，要和守护进程看到同样的文件"
    );
    format!(
        "{c_head}\n\
[Unit]\n\
Description=PawPulse management panel (loopback only)\n\
Documentation=https://github.com/binaryYuki/pawpulse\n\
After=network-online.target\n\
\n\
[Service]\n\
Type=simple\n\
EnvironmentFile={env_file}\n\
ExecStart={bin} panel\n\
Restart=on-failure\n\
RestartSec=5\n\
MemoryMax=256M\n\
\n\
NoNewPrivileges=true\n\
ProtectSystem=strict\n\
ReadWritePaths={config_dir}\n\
{c_home}\n\
ProtectHome=read-only\n\
PrivateTmp=true\n\
PrivateDevices=true\n\
ProtectKernelTunables=true\n\
ProtectKernelModules=true\n\
ProtectControlGroups=true\n\
ProtectClock=true\n\
ProtectHostname=true\n\
RestrictNamespaces=true\n\
RestrictRealtime=true\n\
RestrictSUIDSGID=true\n\
LockPersonality=true\n\
SystemCallArchitectures=native\n\
\n\
[Install]\n\
WantedBy=multi-user.target\n"
    )
}

/// cloudflared 的单元。它只需要出站网络，用临时的无特权用户运行；
/// token 由 systemd 以 root 身份从环境文件读入后再降权，cloudflared 自己读不到那个文件。
/// 只有 `#` 开头的注释行按界面语言生成，其余每一行与语言无关。
pub fn render_tunnel_unit(
    cloudflared: &str,
    env_file: &str,
    mode: Mode,
    listen: SocketAddr,
) -> String {
    let exec = match mode {
        Mode::Token => format!("{cloudflared} tunnel --no-autoupdate run"),
        Mode::Quick => format!("{cloudflared} tunnel --no-autoupdate --url http://{listen}"),
    };
    let c_head = t!(
        "# Generated by `pawpulse tunnel`; reconfiguring overwrites it.",
        "# 由 `pawpulse tunnel` 生成，重新配置会覆盖。"
    );
    let c_wants = t!(
        "# Wants rather than Requires: restarting the panel (for example on upgrade) does not restart cloudflared, so a temporary address does not change",
        "# Wants 而不是 Requires：面板重启（例如升级）时不连带重启 cloudflared，临时地址不会因此改变"
    );
    format!(
        "{c_head}\n\
[Unit]\n\
Description=PawPulse panel tunnel (cloudflared, {mode})\n\
Documentation=https://github.com/binaryYuki/pawpulse\n\
Wants=network-online.target\n\
{c_wants}\n\
Wants={PANEL_UNIT}\n\
After=network-online.target {PANEL_UNIT}\n\
\n\
[Service]\n\
Type=simple\n\
EnvironmentFile={env_file}\n\
ExecStart={exec}\n\
Restart=on-failure\n\
RestartSec=5\n\
\n\
DynamicUser=true\n\
NoNewPrivileges=true\n\
CapabilityBoundingSet=\n\
AmbientCapabilities=\n\
ProtectSystem=strict\n\
ProtectHome=true\n\
PrivateTmp=true\n\
PrivateDevices=true\n\
ProtectKernelTunables=true\n\
ProtectKernelModules=true\n\
ProtectControlGroups=true\n\
RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX AF_NETLINK\n\
RestrictNamespaces=true\n\
RestrictSUIDSGID=true\n\
LockPersonality=true\n\
\n\
[Install]\n\
WantedBy=multi-user.target\n",
        mode = mode.as_str()
    )
}

/// 从 cloudflared 的日志里找临时地址（取最后一个：重连后可能换新地址）。
pub fn find_quick_url(log: &str) -> Option<String> {
    const SUFFIX: &str = ".trycloudflare.com";
    log.split(|c: char| c.is_whitespace() || c == '|')
        .filter_map(|word| {
            let start = word.find("https://")?;
            let rest = &word[start..];
            let end = rest.find(SUFFIX)? + SUFFIX.len();
            let host = &rest["https://".len()..end];
            let name = host.strip_suffix(SUFFIX)?;
            let valid =
                !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
            valid.then(|| rest[..end].to_owned())
        })
        .next_back()
}

/// 登录链接。token 放在 `#` 后面：片段不会发给服务器，也就不会进 Cloudflare 或任何代理的访问日志。
pub fn login_url(base: &str, token: &str) -> String {
    format!("{}/login#{token}", base.trim_end_matches('/'))
}

/// 官方发布页上对应当前架构的文件名。
pub fn cloudflared_asset(os: &str, arch: &str) -> Option<&'static str> {
    match (os, arch) {
        ("linux", "x86_64") => Some("cloudflared-linux-amd64"),
        ("linux", "aarch64") => Some("cloudflared-linux-arm64"),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// 状态
// ---------------------------------------------------------------------------

/// 已落盘的 tunnel 配置（不含 token 本身）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TunnelConfig {
    pub mode: Mode,
    pub hostname: Option<String>,
    pub listen: String,
}

pub fn parse_tunnel_config(env_text: &str) -> Option<TunnelConfig> {
    let vars = host::parse_env_file(env_text);
    let mode = match vars.get("PAWPULSE_TUNNEL_MODE").map(String::as_str) {
        Some("token") => Mode::Token,
        Some("quick") => Mode::Quick,
        _ => return None,
    };
    Some(TunnelConfig {
        mode,
        hostname: vars.get("PAWPULSE_TUNNEL_HOSTNAME").cloned(),
        listen: vars
            .get("PAWPULSE_PANEL_LISTEN")
            .cloned()
            .unwrap_or_else(|| PANEL_LISTEN.to_owned()),
    })
}

fn load_config() -> Option<TunnelConfig> {
    parse_tunnel_config(&std::fs::read_to_string(TUNNEL_ENV_FILE).ok()?)
}

/// 面板和命令行都要展示的 tunnel 概况。会执行 systemctl / journalctl，阻塞。
#[derive(Debug, Clone)]
pub struct TunnelInfo {
    pub config: Option<TunnelConfig>,
    pub tunnel: DaemonStatus,
    pub panel: DaemonStatus,
    /// 公网地址；临时模式下要等 cloudflared 分配，可能暂时没有。
    pub url: Option<String>,
}

pub fn info() -> TunnelInfo {
    let config = load_config();
    let tunnel = unit_status(TUNNEL_UNIT);
    let url = match &config {
        Some(TunnelConfig {
            mode: Mode::Token,
            hostname: Some(h),
            ..
        }) => Some(format!("https://{h}")),
        Some(TunnelConfig {
            mode: Mode::Quick, ..
        }) if matches!(tunnel, DaemonStatus::Active { .. }) => quick_url(),
        _ => None,
    };
    TunnelInfo {
        config,
        tunnel,
        panel: unit_status(PANEL_UNIT),
        url,
    }
}

/// 当前这次运行分配到的临时地址。按 systemd 的 InvocationID 取日志，避免读到上一次运行的旧地址。
fn quick_url() -> Option<String> {
    let id = Command::new("systemctl")
        .args(["show", TUNNEL_UNIT, "-p", "InvocationID", "--value"])
        .output()
        .ok()?;
    let id = String::from_utf8_lossy(&id.stdout).trim().to_owned();
    if id.is_empty() {
        return None;
    }
    let log = Command::new("journalctl")
        .arg(format!("_SYSTEMD_INVOCATION_ID={id}"))
        .args(["-o", "cat", "--no-pager"])
        .output()
        .ok()?;
    find_quick_url(&String::from_utf8_lossy(&log.stdout))
}

fn status_text(status: &DaemonStatus) -> String {
    match status {
        DaemonStatus::Active { .. } => style::paint(t!("running", "运行中"), style::GREEN),
        DaemonStatus::Failed => style::paint(t!("failed", "已失败"), style::RED),
        DaemonStatus::Inactive(state) => style::paint(
            &tf!("not running ({state})", "未运行（{state}）"),
            style::DIM,
        ),
        DaemonStatus::NotInstalled => style::paint(t!("not configured", "未配置"), style::DIM),
        DaemonStatus::Unsupported => style::paint(
            t!("unsupported (no systemd)", "不支持（没有 systemd）"),
            style::DIM,
        ),
    }
}

// ---------------------------------------------------------------------------
// cloudflared
// ---------------------------------------------------------------------------

fn find_cloudflared(explicit: Option<&Path>) -> anyhow::Result<Option<PathBuf>> {
    if let Some(p) = explicit {
        if !p.is_file() {
            bail!(tf!(
                "{} given by --cloudflared does not exist",
                "--cloudflared 指定的 {} 不存在",
                p.display()
            ));
        }
        // 单元文件里要写绝对路径。
        return Ok(Some(std::path::absolute(p)?));
    }
    let in_path = std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .map(|dir| dir.join("cloudflared"));
    Ok(CLOUDFLARED_SEARCH
        .iter()
        .map(PathBuf::from)
        .chain(in_path)
        .find(|p| p.is_file() && p.is_absolute()))
}

/// 从 Cloudflare 的官方发布页下载 cloudflared。发布页不提供校验和文件，
/// 完整性靠的是到 github.com 的 TLS；下载完跑一次 `--version` 确认它是个能执行的 cloudflared。
async fn download_cloudflared() -> anyhow::Result<PathBuf> {
    let asset =
        cloudflared_asset(std::env::consts::OS, std::env::consts::ARCH).with_context(|| {
            tf!(
                "no prebuilt cloudflared for {}/{}; install it yourself and pass its path with --cloudflared",
                "没有适用于 {}/{} 的 cloudflared 预编译包，请自行安装后用 --cloudflared 指定路径",
                std::env::consts::OS,
                std::env::consts::ARCH
            )
        })?;
    let url = format!("{CLOUDFLARED_RELEASES}/{asset}");
    style::step(&tf!("Downloading {url}", "下载 {url}"));
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(300))
        .build()
        .context(t!("failed to set up the downloader", "初始化下载失败"))?;
    let response = client
        .get(&url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .context(t!(
            "failed to download cloudflared (can this machine reach github.com?)",
            "下载 cloudflared 失败（这台机器能访问 github.com 吗？）"
        ))?;
    let bytes = response.bytes().await.context(t!(
        "download of cloudflared was interrupted",
        "下载 cloudflared 中断"
    ))?;
    if bytes.len() < 1024 * 1024 {
        bail!(tf!(
            "the downloaded file is only {} bytes; it does not look like cloudflared",
            "下载到的文件只有 {} 字节，不像 cloudflared",
            bytes.len()
        ));
    }

    let dest = Path::new(CLOUDFLARED_INSTALL_PATH);
    let tmp = dest.with_extension("pawpulse-tmp");
    let what = tf!(
        "install {CLOUDFLARED_INSTALL_PATH}",
        "安装 {CLOUDFLARED_INSTALL_PATH}"
    );
    let _ = std::fs::remove_file(&tmp);
    let write = || -> std::io::Result<()> {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        set_mode(&tmp, 0o755)
    };
    privileged(write(), &what)?;
    let version = Command::new(&tmp).arg("--version").output();
    let ok = version.as_ref().is_ok_and(|o| {
        o.status.success() && String::from_utf8_lossy(&o.stdout).contains("cloudflared")
    });
    if !ok {
        let _ = std::fs::remove_file(&tmp);
        bail!(t!(
            "the downloaded file does not run as cloudflared; discarded",
            "下载到的文件无法作为 cloudflared 运行，已丢弃"
        ));
    }
    privileged(std::fs::rename(&tmp, dest), &what)?;
    let version = version.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned());
    style::ok(&format!(
        "{CLOUDFLARED_INSTALL_PATH} ({})",
        version.unwrap_or_default()
    ));
    Ok(dest.to_owned())
}

// ---------------------------------------------------------------------------
// 向导
// ---------------------------------------------------------------------------

struct Plan {
    mode: Mode,
    token: Option<String>,
    hostname: Option<String>,
}

fn interactive() -> bool {
    use std::io::IsTerminal;
    std::io::stdin().is_terminal() && std::io::stderr().is_terminal()
}

fn cancelled(e: inquire::InquireError) -> anyhow::Error {
    anyhow::anyhow!(tf!("cancelled ({e})", "已取消（{e}）"))
}

fn ask_plan(args: &SetupArgs) -> anyhow::Result<Plan> {
    if args.quick {
        return Ok(Plan {
            mode: Mode::Quick,
            token: None,
            hostname: None,
        });
    }
    if let Some(path) = &args.token_file {
        let text = std::fs::read_to_string(path)
            .with_context(|| tf!("failed to read {}", "读取 {} 失败", path.display()))?;
        let hostname = args.hostname.as_deref().unwrap_or_default();
        return Ok(Plan {
            mode: Mode::Token,
            token: Some(normalize_token(&text).map_err(|e| anyhow::anyhow!(e))?),
            hostname: Some(normalize_hostname(hostname).map_err(|e| anyhow::anyhow!(e))?),
        });
    }
    if !interactive() {
        bail!(t!(
            "The setup wizard needs a terminal. In scripts use --quick, or --token-file <file> --hostname <hostname>",
            "配置向导需要在终端里运行。脚本里请用 --quick，或 --token-file <文件> --hostname <域名>"
        ));
    }

    let with_account = t!(
        "Fixed hostname: use my Cloudflare account (create a tunnel in the Zero Trust dashboard)",
        "固定域名：用我的 Cloudflare 账号（需要在 Zero Trust 后台建 tunnel）"
    );
    let quick = t!(
        "Temporary address: *.trycloudflare.com, no account needed, changes every time",
        "临时地址：*.trycloudflare.com，不需要账号，每次打开地址都会变"
    );
    let choice = inquire::Select::new(
        t!(
            "How should the panel be put on the internet?",
            "怎么把面板放到公网？"
        ),
        vec![with_account, quick],
    )
    .prompt()
    .map_err(cancelled)?;
    if choice == quick {
        return Ok(Plan {
            mode: Mode::Quick,
            token: None,
            hostname: None,
        });
    }

    eprintln!();
    eprintln!(
        "{}",
        style::bold(t!(
            "Prepare the tunnel in the Cloudflare dashboard",
            "在 Cloudflare 后台准备 tunnel"
        ))
    );
    eprintln!(
        "{}",
        t!(
            "  1. Open https://one.dash.cloudflare.com → Networks → Tunnels → Create a tunnel",
            "  1. 打开 https://one.dash.cloudflare.com → Networks → Tunnels → Create a tunnel"
        )
    );
    eprintln!(
        "{}",
        t!(
            "  2. Choose Cloudflared and name it. After saving, the page shows an install command; the eyJ… string in it is the token",
            "  2. 类型选 Cloudflared，起个名字，保存后页面上会给出一条安装命令，里面那串 eyJ… 就是 token"
        )
    );
    eprintln!(
        "{}",
        tf!(
            "  3. Under Public Hostname add an entry: any hostname you like, Service HTTP, {}",
            "  3. 在 Public Hostname 里加一条：域名自选，Service 填 HTTP、{}",
            args.listen
        )
    );
    style::hint(t!(
        "Consider adding a Cloudflare Access policy (email verification) for this hostname, with the login token as the second layer.",
        "建议再给这个域名加一条 Cloudflare Access 策略（邮箱验证），登录 token 作为第二道。"
    ));
    eprintln!();
    let token = inquire::Password::new(t!(
        "Paste the tunnel token (or the whole install command):",
        "粘贴 tunnel token（或整条安装命令）："
    ))
    .without_confirmation()
    .with_display_mode(inquire::PasswordDisplayMode::Masked)
    .with_validator(|input: &str| match normalize_token(input) {
        Ok(_) => Ok(inquire::validator::Validation::Valid),
        Err(e) => Ok(inquire::validator::Validation::Invalid(e.into())),
    })
    .prompt()
    .map_err(cancelled)?;
    let mut hostname = inquire::Text::new(t!(
        "The public hostname you set in step 3 above:",
        "上面第 3 步配的公网域名："
    ))
    .with_placeholder("pawpulse.example.com")
    .with_validator(|input: &str| match normalize_hostname(input) {
        Ok(_) => Ok(inquire::validator::Validation::Valid),
        Err(e) => Ok(inquire::validator::Validation::Invalid(e.into())),
    });
    if let Some(h) = &args.hostname {
        hostname = hostname.with_initial_value(h);
    }
    let hostname = hostname.prompt().map_err(cancelled)?;
    Ok(Plan {
        mode: Mode::Token,
        token: Some(normalize_token(&token).map_err(|e| anyhow::anyhow!(e))?),
        hostname: Some(normalize_hostname(&hostname).map_err(|e| anyhow::anyhow!(e))?),
    })
}

async fn setup(args: SetupArgs) -> anyhow::Result<()> {
    require_systemd()?;
    if !args.listen.ip().is_loopback() {
        bail!(tf!(
            "The panel may only listen on a loopback address (got {}): the only way in from outside is the tunnel",
            "面板只允许监听回环地址（给的是 {}）：对外的入口只有 tunnel",
            args.listen
        ));
    }
    // 先确认有写权限，免得用户答完一串问题才发现要 sudo。
    let dir = Path::new(CONFIG_DIR);
    privileged(
        std::fs::create_dir_all(dir),
        &tf!("create {CONFIG_DIR}", "创建 {CONFIG_DIR}"),
    )?;
    privileged(
        std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(dir.join(".pawpulse-write-test"))
            .and_then(|_| std::fs::remove_file(dir.join(".pawpulse-write-test"))),
        &tf!("write to {CONFIG_DIR}", "写入 {CONFIG_DIR}"),
    )?;

    let plan = ask_plan(&args)?;

    style::step(t!("Preparing cloudflared", "准备 cloudflared"));
    let cloudflared = match find_cloudflared(args.cloudflared.as_deref())? {
        Some(p) => {
            style::ok(&tf!("Using {}", "使用 {}", p.display()));
            p
        }
        None => {
            let go = args.yes
                || (interactive()
                    && inquire::Confirm::new(t!(
                        "cloudflared not found. Download it from Cloudflare's official release page (github.com/cloudflare/cloudflared)?",
                        "没有找到 cloudflared。从 Cloudflare 的官方发布页（github.com/cloudflare/cloudflared）下载吗？"
                    ))
                    .with_default(true)
                    .prompt()
                    .map_err(cancelled)?);
            if !go {
                bail!(t!(
                    "cloudflared is required. Install it and retry (or pass --cloudflared <path>; --yes allows automatic download)",
                    "需要 cloudflared。请自行安装后重试（或用 --cloudflared 指定路径，--yes 允许自动下载）"
                ));
            }
            download_cloudflared().await?
        }
    };

    style::step(t!("Writing configuration", "写入配置"));
    if install_binary()? {
        style::ok(&format!("{BIN_PATH} (v{})", env!("CARGO_PKG_VERSION")));
    }
    let env_text = render_tunnel_env(
        plan.mode,
        plan.token.as_deref(),
        plan.hostname.as_deref(),
        args.listen,
    );
    write_file(Path::new(TUNNEL_ENV_FILE), &env_text, 0o600)?;
    style::ok(TUNNEL_ENV_FILE);
    for (unit, text) in [
        (
            PANEL_UNIT,
            render_panel_unit(BIN_PATH, TUNNEL_ENV_FILE, CONFIG_DIR),
        ),
        (
            TUNNEL_UNIT,
            render_tunnel_unit(
                &cloudflared.display().to_string(),
                TUNNEL_ENV_FILE,
                plan.mode,
                args.listen,
            ),
        ),
    ] {
        let path = format!("/etc/systemd/system/{unit}");
        write_file(Path::new(&path), &text, 0o644)?;
        style::ok(&path);
    }
    systemctl(&["daemon-reload"])?;

    let config = TunnelConfig {
        mode: plan.mode,
        hostname: plan.hostname,
        listen: args.listen.to_string(),
    };
    start(&config, true)
}

/// 启动两个单元并给出登录链接。`restart`：重新配置后要换上新的单元内容。
fn start(config: &TunnelConfig, restart: bool) -> anyhow::Result<()> {
    style::step(t!("Starting the panel and tunnel", "启动面板和 tunnel"));
    let verb = if restart { "restart" } else { "start" };
    systemctl(&[verb, PANEL_UNIT])?;
    systemctl(&[verb, TUNNEL_UNIT])?;
    match config.mode {
        // 固定域名是长期入口，开机自启；临时地址每次都变，重启后自动打开没有意义。
        Mode::Token => systemctl(&["enable", PANEL_UNIT, TUNNEL_UNIT])?,
        Mode::Quick => {
            let _ = service::systemctl_captured(&["disable", PANEL_UNIT, TUNNEL_UNIT]);
        }
    }
    if !wait_for(Duration::from_secs(10), || {
        config.listen.parse::<SocketAddr>().ok().and_then(|addr| {
            std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(1)).ok()
        })
    }) {
        bail!(tf!(
            "The panel did not come up on {}; check: journalctl -u {PANEL_UNIT} -n 50",
            "面板没有在 {} 上起来，请查看：journalctl -u {PANEL_UNIT} -n 50",
            config.listen
        ));
    }
    style::ok(&tf!(
        "Panel is listening on {} (local only)",
        "面板已在 {} 监听（仅本机）",
        config.listen
    ));

    let base = match config.mode {
        Mode::Token => config.hostname.as_ref().map(|h| format!("https://{h}")),
        Mode::Quick => {
            eprintln!(
                "{}",
                t!(
                    "  Waiting for Cloudflare to assign a temporary address…",
                    "  等待 Cloudflare 分配临时地址…"
                )
            );
            let mut found = None;
            wait_for(Duration::from_secs(45), || {
                found = quick_url();
                found.is_some().then_some(())
            });
            found
        }
    };
    let Some(base) = base else {
        bail!(t!(
            "cloudflared did not get a public address; check: pawpulse tunnel logs.\n\
             Once the address is up, run `sudo pawpulse tunnel token` to create a login link.",
            "cloudflared 没有拿到公网地址，请查看：pawpulse tunnel logs。\n\
             地址出来后用 `sudo pawpulse tunnel token` 生成登录链接。"
        ));
    };
    style::ok(&tf!("Public address {base}", "公网地址 {base}"));
    print_login(&base, &config.listen)
}

fn wait_for<T>(timeout: Duration, mut probe: impl FnMut() -> Option<T>) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        if probe().is_some() {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn print_login(base: &str, listen: &str) -> anyhow::Result<()> {
    let token = auth::issue_login_token(Path::new(LOGIN_TOKEN_FILE))?;
    eprintln!();
    eprintln!(
        "{}",
        style::bold(t!(
            "One-time login link (valid for 10 minutes, usable once, will not be shown again)",
            "一次性登录链接（10 分钟内有效，只能用一次，不会再显示）"
        ))
    );
    // 链接本身走 stdout，方便脚本取用；其余说明走 stderr。
    println!("{}", login_url(base, &token));
    eprintln!();
    if !base.starts_with("http://") {
        style::hint(&tf!(
            "To avoid the internet you can use SSH forwarding instead: ssh -L 7781:{listen} <server>, then open {}",
            "不想走公网时也可以用 SSH 转发：ssh -L 7781:{listen} <服务器>，然后打开 {}",
            login_url("http://127.0.0.1:7781", &token)
        ));
    }
    if base.ends_with(".trycloudflare.com") {
        style::hint(t!(
            "The temporary address was just assigned; DNS may take a few dozen seconds to resolve. If it does not open, wait and refresh.",
            "临时地址刚分配，DNS 可能要等几十秒才能解析；打不开就稍等再刷新。"
        ));
    }
    style::hint(t!(
        "When done, turn it off with `sudo pawpulse tunnel off`, or from the Tunnel page in the panel.",
        "配置完成后用 `sudo pawpulse tunnel off` 关闭，或在面板的 Tunnel 页面里关闭。"
    ));
    Ok(())
}

fn require_config() -> anyhow::Result<TunnelConfig> {
    load_config().with_context(|| {
        tf!(
            "The tunnel is not configured yet (or {TUNNEL_ENV_FILE} cannot be read; sudo needed). Run sudo pawpulse tunnel first",
            "还没有配置 tunnel（或读不了 {TUNNEL_ENV_FILE}，需要 sudo）。先运行 sudo pawpulse tunnel"
        )
    })
}

fn token() -> anyhow::Result<()> {
    let info = info();
    let listen = info
        .config
        .as_ref()
        .map_or(PANEL_LISTEN, |c| c.listen.as_str())
        .to_owned();
    match info.url {
        Some(base) => print_login(&base, &listen),
        // 没有 tunnel（或还没拿到地址）时给本机链接：面板也可以只经 SSH 转发使用。
        None => {
            if info.config.is_some() {
                style::warn(&tf!(
                    "The tunnel has no public address right now ({}); here is a local link",
                    "tunnel 当前没有公网地址（{}），下面是本机链接",
                    status_text(&info.tunnel)
                ));
            }
            print_login(&format!("http://{listen}"), &listen)
        }
    }
}

/// 停掉两个单元。`quiet`：供卸载流程调用，本来就没装时不出声。
pub fn stop(quiet: bool) -> anyhow::Result<()> {
    let installed = [TUNNEL_UNIT, PANEL_UNIT].iter().any(|u| {
        !matches!(
            unit_status(u),
            DaemonStatus::NotInstalled | DaemonStatus::Unsupported
        )
    });
    if installed {
        // 先停 tunnel：公网入口先消失，再停面板。
        let _ = service::systemctl_captured(&["disable", "--now", TUNNEL_UNIT]);
        let _ = service::systemctl_captured(&["disable", "--now", PANEL_UNIT]);
        for unit in [TUNNEL_UNIT, PANEL_UNIT] {
            if matches!(unit_status(unit), DaemonStatus::Active { .. }) {
                bail!(tf!(
                    "{unit} did not stop; run sudo systemctl stop {unit} and check the logs",
                    "{unit} 没能停下来，请执行 sudo systemctl stop {unit} 并查看日志"
                ));
            }
        }
    }
    // 没用掉的登录链接一并作废。
    auth::revoke_login_token(Path::new(LOGIN_TOKEN_FILE))?;
    if installed {
        style::ok(t!(
            "Tunnel and panel are off; the public entry is gone",
            "tunnel 和面板已关闭，公网入口已消失"
        ));
    } else if !quiet {
        style::ok(t!("The tunnel was not configured", "tunnel 本来就没有配置"));
    }
    Ok(())
}

/// 删除两个单元文件（先停）。`purge_config` 连 tunnel 配置一起删。
pub fn remove(purge_config: bool, quiet: bool) -> anyhow::Result<()> {
    stop(quiet)?;
    let mut removed = false;
    for unit in [TUNNEL_UNIT, PANEL_UNIT] {
        let path = format!("/etc/systemd/system/{unit}");
        match std::fs::remove_file(&path) {
            Ok(()) => removed = true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => privileged(Err(e), &tf!("delete {path}", "删除 {path}"))?,
        }
    }
    if removed {
        systemctl(&["daemon-reload"])?;
    }
    if purge_config {
        match std::fs::remove_file(TUNNEL_ENV_FILE) {
            Ok(()) => style::ok(&tf!(
                "Deleted {TUNNEL_ENV_FILE}",
                "已删除 {TUNNEL_ENV_FILE}"
            )),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => privileged(
                Err(e),
                &tf!("delete {TUNNEL_ENV_FILE}", "删除 {TUNNEL_ENV_FILE}"),
            )?,
        }
    }
    Ok(())
}

fn status() -> anyhow::Result<()> {
    let info = info();
    let Some(config) = &info.config else {
        eprintln!(
            "{}",
            t!(
                "The tunnel is not configured yet. Run sudo pawpulse tunnel to start.",
                "还没有配置 tunnel。运行 sudo pawpulse tunnel 开始。"
            )
        );
        return Ok(());
    };
    let mode = match config.mode {
        Mode::Token => t!(
            "fixed hostname (Cloudflare account)",
            "固定域名（Cloudflare 账号）"
        ),
        Mode::Quick => t!(
            "temporary address (trycloudflare.com)",
            "临时地址（trycloudflare.com）"
        ),
    };
    eprintln!("{}", tf!("  Mode     {mode}", "  模式     {mode}"));
    eprintln!("  tunnel   {}", status_text(&info.tunnel));
    eprintln!(
        "{}",
        tf!(
            "  Panel    {}  {}",
            "  面板     {}  {}",
            status_text(&info.panel),
            config.listen
        )
    );
    eprintln!(
        "{}",
        tf!(
            "  Address  {}",
            "  公网地址 {}",
            info.url.as_deref().unwrap_or(t!("(none yet)", "（暂无）"))
        )
    );
    Ok(())
}

pub async fn run(args: TunnelArgs) -> anyhow::Result<()> {
    match args.action {
        None => setup(args.setup).await,
        Some(TunnelAction::On) => {
            require_systemd()?;
            start(&require_config()?, false)
        }
        Some(TunnelAction::Off { purge }) => {
            require_systemd()?;
            if purge {
                remove(true, false)
            } else {
                stop(false)
            }
        }
        Some(TunnelAction::Status) => status(),
        Some(TunnelAction::Token) => token(),
        Some(TunnelAction::Logs { lines, no_follow }) => {
            service::unit_logs(TUNNEL_UNIT, lines, !no_follow)
        }
    }
}

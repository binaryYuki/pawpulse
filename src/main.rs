use std::io::IsTerminal;

use clap::builder::styling::{AnsiColor, Effects, Styles};
use clap::{CommandFactory, Parser, Subcommand};
use pawpulse::cli::check::CheckArgs;
use pawpulse::cli::discover::DiscoverArgs;
use pawpulse::cli::home::{self, Action};
use pawpulse::cli::service::{self, ServiceArgs};
use pawpulse::cli::style;
use pawpulse::cli::target::TargetArgs;
use pawpulse::cli::tunnel::TunnelArgs;
use pawpulse::host;
use pawpulse::panel::PanelArgs;
use pawpulse::runtime::RunArgs;

const HELP_STYLES: Styles = Styles::styled()
    .header(AnsiColor::BrightMagenta.on_default().effects(Effects::BOLD))
    .usage(AnsiColor::BrightMagenta.on_default().effects(Effects::BOLD))
    .literal(AnsiColor::BrightRed.on_default().effects(Effects::BOLD))
    .placeholder(AnsiColor::Cyan.on_default());

#[derive(Parser)]
#[command(
    name = "pawpulse",
    version,
    about = "集群内服务探测与心跳 agent",
    after_help = "不带子命令运行会打开交互式首页。",
    styles = HELP_STYLES
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// 用 kubeconfig 列出 Service，多选后生成 targets 文件
    Discover(DiscoverArgs),
    /// 运行 agent：评估选中的服务并上报心跳（守护进程执行的就是它）
    Run(RunArgs),
    /// 体检：校验 targets、心跳文件和集群连通性
    Check(CheckArgs),
    /// 查看、调整已纳管服务的设置：list / set（例如缩到 0 时上报正常还是异常）
    Target(TargetArgs),
    /// 管理 systemd 守护进程：install / uninstall / start / stop / restart / status / logs
    Service(ServiceArgs),
    /// 用 Cloudflare Tunnel 把 Web 管理面板放到公网：向导、on / off / status / token / logs
    Tunnel(TunnelArgs),
    /// 升级到最新发布的版本并重启在跑的服务；--check 只检查
    Upgrade(pawpulse::cli::upgrade::UpgradeArgs),
    /// 运行 Web 管理面板（只监听本机；通常由 `pawpulse tunnel` 配好的 systemd 单元启动）
    Panel(PanelArgs),
}

#[tokio::main]
async fn main() {
    // reqwest、kube 和探测都用 rustls：显式装一次进程级 provider，避免多 provider 并存时 panic。
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    if let Err(e) = dispatch(Cli::parse().command).await {
        style::fail(&format!("{e:#}"));
        std::process::exit(1);
    }
}

async fn dispatch(command: Option<Command>) -> anyhow::Result<()> {
    match command {
        Some(Command::Discover(args)) => pawpulse::cli::discover::run(args).await,
        Some(Command::Run(args)) => pawpulse::runtime::run(args).await,
        Some(Command::Check(args)) => pawpulse::cli::check::run(args).await,
        Some(Command::Target(args)) => pawpulse::cli::target::run(args),
        Some(Command::Service(args)) => service::run(args),
        Some(Command::Tunnel(args)) => pawpulse::cli::tunnel::run(args).await,
        Some(Command::Upgrade(args)) => pawpulse::cli::upgrade::run(args).await,
        Some(Command::Panel(args)) => pawpulse::panel::run(args).await,
        None => home_screen().await,
    }
}

/// 首页只在交互式终端里打开；被管道或脚本调用时退回打印帮助。
async fn home_screen() -> anyhow::Result<()> {
    if !std::io::stdout().is_terminal() || !std::io::stdin().is_terminal() {
        Cli::command().print_help()?;
        return Ok(());
    }
    // 首页里选的命令按不带参数的缺省方式执行，等同于在命令行直接敲它。
    let parse =
        |args: &[&str]| Cli::parse_from(std::iter::once("pawpulse").chain(args.iter().copied()));
    match home::run().await? {
        Action::Quit => Ok(()),
        Action::Check => Box::pin(dispatch(parse(&["check"]).command)).await,
        Action::Status => service::status(),
        Action::Logs => service::logs(100, true),
        Action::Discover => {
            // 宿主机模式下直接写守护进程在读的那份文件，保存后 10 秒内生效。
            let env = host::HostEnv::load(std::path::Path::new(host::ENV_FILE));
            let output = host::Settings::resolve(env).targets_file;
            let output = output
                .as_deref()
                .and_then(|p| p.to_str())
                .unwrap_or("targets.yaml");
            Box::pin(dispatch(parse(&["discover", "-o", output]).command)).await
        }
    }
}

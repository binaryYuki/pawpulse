use std::io::IsTerminal;

use clap::builder::styling::{AnsiColor, Effects, Styles};
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use pawpulse::cli::check::CheckArgs;
use pawpulse::cli::discover::DiscoverArgs;
use pawpulse::cli::home::{self, Action};
use pawpulse::cli::service::{self, ServiceArgs};
use pawpulse::cli::style;
use pawpulse::cli::target::TargetArgs;
use pawpulse::cli::tunnel::TunnelArgs;
use pawpulse::host;
use pawpulse::i18n::{self, Lang};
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
    about = "In-cluster service health and heartbeat agent",
    after_help = "Run without a subcommand to open the interactive home screen.",
    styles = HELP_STYLES
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// List Services through a kubeconfig, pick the ones to monitor, and write a targets file
    Discover(DiscoverArgs),
    /// Run the agent: evaluate the selected Services and report heartbeats (this is what the daemon runs)
    Run(RunArgs),
    /// Preflight: validate the targets file, the heartbeats file and cluster connectivity
    Check(CheckArgs),
    /// Show or change settings of monitored Services: list / set (for example what to report when scaled to zero)
    Target(TargetArgs),
    /// Manage the systemd daemon: install / uninstall / start / stop / restart / status / logs
    Service(ServiceArgs),
    /// Publish the web panel through a Cloudflare Tunnel: wizard, on / off / status / token / logs
    Tunnel(TunnelArgs),
    /// Change PawPulse's own settings: language
    Set(pawpulse::cli::set::SetArgs),
    /// Upgrade to the latest release and restart the running services; --check only checks
    Upgrade(pawpulse::cli::upgrade::UpgradeArgs),
    /// Run the web panel (loopback only; normally started by the systemd unit that `pawpulse tunnel` sets up)
    Panel(PanelArgs),
}

/// 命令树，帮助文字按当前语言。
fn command() -> clap::Command {
    match i18n::lang() {
        Lang::En => Cli::command(),
        Lang::Cn => i18n::help_cn::localize(Cli::command()),
    }
}

/// 解析命令行；出错或 `--help` 时按 clap 的惯例打印并退出。
fn parse_cli(args: impl IntoIterator<Item = std::ffi::OsString>) -> Cli {
    let matches = command().get_matches_from(args);
    Cli::from_arg_matches(&matches).unwrap_or_else(|e| e.exit())
}

#[tokio::main]
async fn main() {
    // reqwest、kube 和探测都用 rustls：显式装一次进程级 provider，避免多 provider 并存时 panic。
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    if let Err(e) = dispatch(parse_cli(std::env::args_os()).command).await {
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
        Some(Command::Set(args)) => pawpulse::cli::set::run(args),
        Some(Command::Upgrade(args)) => pawpulse::cli::upgrade::run(args).await,
        Some(Command::Panel(args)) => pawpulse::panel::run(args).await,
        None => home_screen().await,
    }
}

/// 首页只在交互式终端里打开；被管道或脚本调用时退回打印帮助。
async fn home_screen() -> anyhow::Result<()> {
    if !std::io::stdout().is_terminal() || !std::io::stdin().is_terminal() {
        command().print_help()?;
        return Ok(());
    }
    // 首页里选的命令按不带参数的缺省方式执行，等同于在命令行直接敲它。
    let parse = |args: &[&str]| {
        parse_cli(
            std::iter::once("pawpulse")
                .chain(args.iter().copied())
                .map(std::ffi::OsString::from),
        )
    };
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

#[cfg(test)]
mod tests {
    use super::*;

    /// 每一条英文帮助都要在中文表里查得到，否则中文界面会夹着英文。
    #[test]
    fn every_help_text_has_a_chinese_translation() {
        let mut command = Cli::command();
        command.build();
        let mut texts = Vec::new();
        i18n::help_cn::help_texts(&command, &mut texts);
        assert!(texts.len() > 60, "命令树没有遍历到：{}", texts.len());
        let missing: Vec<&String> = texts
            .iter()
            .filter(|t| !t.is_empty() && i18n::help_cn::lookup(t).is_none())
            // 本来就不含自然语言的（如 `systemctl status`）不需要翻译。
            .filter(|t| t.as_str() != "systemctl status")
            .collect();
        assert!(missing.is_empty(), "缺少中文翻译：{missing:#?}");
    }

    #[test]
    fn localized_help_is_chinese() {
        let mut command = i18n::help_cn::localize(Cli::command());
        let help = command.render_help().to_string();
        assert!(help.contains("升级到最新发布的版本"), "{help}");
        assert!(help.contains("不带子命令运行会打开交互式首页"), "{help}");
        assert!(!help.contains("Upgrade to the latest release"), "{help}");
    }
}

use clap::{Parser, Subcommand};
use pawpulse::{cli::discover::DiscoverArgs, runtime::RunArgs};

#[derive(Parser)]
#[command(name = "pawpulse", version, about = "集群内服务探测与心跳 agent")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// 用本机 kubeconfig 列出 Service，多选后生成 targets ConfigMap
    Discover(DiscoverArgs),
    /// 集群内运行：探测选中的服务并上报心跳
    Run(RunArgs),
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // reqwest、kube 和探测都用 rustls：显式装一次进程级 provider，避免多 provider 并存时 panic。
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    match Cli::parse().command {
        Command::Discover(args) => pawpulse::cli::discover::run(args).await,
        Command::Run(args) => pawpulse::runtime::run(args).await,
    }
}

//! `pawpulse set`：调整 PawPulse 自身的设置。目前只有界面语言。

use std::path::{Path, PathBuf};

use anyhow::Context;
use clap::{Args, Subcommand};

use crate::cli::service::{self, write_file};
use crate::cli::style;
use crate::host::{PANEL_UNIT, UNIT_NAME};
use crate::i18n::{self, Lang};
use crate::{t, tf};

#[derive(Debug, Clone, Args)]
pub struct SetArgs {
    #[command(subcommand)]
    pub setting: Setting,
}

#[derive(Debug, Clone, Subcommand)]
pub enum Setting {
    /// Show or set the interface language (en or cn). Without a value, prints the current one
    Language {
        /// Language to switch to: en or cn
        #[arg(value_name = "en|cn")]
        lang: Option<Lang>,
    },
}

/// 语言设置写到哪里：有权限就写全机的（守护进程和面板也读它），否则写当前用户的。
fn destination() -> anyhow::Result<PathBuf> {
    let system = Path::new(i18n::SYSTEM_FILE);
    let dir = system.parent().unwrap_or(Path::new("/"));
    if std::fs::create_dir_all(dir).is_ok() && writable(dir) {
        return Ok(system.to_owned());
    }
    let user = i18n::user_file().context(t!(
        "cannot find a place to store the setting: HOME is not set",
        "找不到保存设置的位置：没有设置 HOME"
    ))?;
    if let Some(parent) = user.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| tf!("cannot create {}", "无法创建 {}", parent.display()))?;
    }
    Ok(user)
}

/// 目录里能不能建文件。用实际创建来判断，而不是看权限位（只读挂载、ACL 都会骗过权限位）。
fn writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".pawpulse-write-test-{}", std::process::id()));
    let ok = std::fs::write(&probe, b"").is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

fn set_language(lang: Lang) -> anyhow::Result<()> {
    let path = destination()?;
    write_file(&path, &format!("{}\n", lang.as_str()), 0o644)?;
    // 从这里开始用新语言回话。
    i18n::set(lang);
    style::ok(&tf!(
        "Language set to {} ({})",
        "语言已设为 {}（{}）",
        lang.label(),
        path.display()
    ));

    let system = path == Path::new(i18n::SYSTEM_FILE);
    if !system {
        style::hint(t!(
            "This applies to your user only. Run it with sudo to change it for the daemon and the panel too.",
            "只对当前用户生效。要让守护进程和面板也换语言，请用 sudo 运行。"
        ));
    } else if service::has_systemd() {
        // 守护进程和面板在启动时读语言：在跑的要重启才会换。
        let running: Vec<&str> = [UNIT_NAME, PANEL_UNIT]
            .into_iter()
            .filter(|unit| {
                matches!(
                    service::unit_status(unit),
                    service::DaemonStatus::Active { .. }
                )
            })
            .collect();
        if !running.is_empty() {
            style::hint(&tf!(
                "Running services keep the old language until restarted: sudo systemctl restart {}",
                "在运行的服务要重启后才会换语言：sudo systemctl restart {}",
                running.join(" ")
            ));
        }
    }
    if std::env::var(i18n::ENV).is_ok_and(|v| Lang::parse(&v).is_some_and(|l| l != lang)) {
        style::warn(&tf!(
            "The environment variable {} is set and takes precedence over this setting.",
            "环境变量 {} 已设置，它的优先级高于这项设置。",
            i18n::ENV
        ));
    }
    Ok(())
}

pub fn run(args: SetArgs) -> anyhow::Result<()> {
    match args.setting {
        Setting::Language { lang: Some(lang) } => set_language(lang),
        Setting::Language { lang: None } => {
            let current = i18n::lang();
            println!("{}", current.as_str());
            style::hint(&tf!(
                "Current language: {}. Change it with: pawpulse set language <en|cn>",
                "当前语言：{}。切换：pawpulse set language <en|cn>",
                current.label()
            ));
            Ok(())
        }
    }
}

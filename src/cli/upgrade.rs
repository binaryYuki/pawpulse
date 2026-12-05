//! `pawpulse upgrade`：把宿主机上的二进制升级到 GitHub Release 的最新版，并重启在跑的单元。
//!
//! 和安装脚本（`scripts/install.sh`）走同一条路：下载当前平台的 tar.gz 与 `SHA256SUMS`，
//! 校验一致才安装；新二进制先写到目标旁边、能跑出预期的版本号后才 `rename` 覆盖。
//!
//! 面板的"升级版本"按钮执行的也是这条命令（通过 `systemd-run` 在面板的沙箱之外运行），
//! 而且只能升级到官方仓库的最新版：面板不接受版本号或下载地址。

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{Context, bail};
use clap::Args;

use crate::cli::service::{self, privileged, set_mode};
use crate::cli::style;
use crate::host::{PANEL_UNIT, UNIT_NAME};
use crate::{t, tf};

pub const REPO: &str = "binaryYuki/pawpulse";
/// 当前二进制的版本号（不带 `v`）。
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
/// 镜像站或内网地址，含义与安装脚本相同：目录下要有 tar.gz 和 `SHA256SUMS`。
pub const BASE_URL_ENV: &str = "PAWPULSE_BASE_URL";
/// 面板启动升级时用的临时单元名。
pub const UPGRADE_UNIT: &str = "pawpulse-upgrade.service";

const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);
const CHECK_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Args)]
pub struct UpgradeArgs {
    /// Only check whether a newer version exists; do not install
    #[arg(long)]
    pub check: bool,
    /// Install a specific version (such as v0.3.1) instead of the latest release. Can be used to downgrade
    #[arg(long, value_name = "TAG")]
    pub version: Option<String>,
    /// Reinstall even when the version is the same
    #[arg(long)]
    pub force: bool,
    /// Do not restart the daemon and the panel afterwards
    #[arg(long)]
    pub no_restart: bool,
}

// ---------- 纯函数 ----------

/// 发布包的文件名。`os`/`arch` 取 `std::env::consts` 的写法。
pub fn asset_name(os: &str, arch: &str) -> Option<&'static str> {
    match (os, arch) {
        ("linux", "x86_64") => Some("pawpulse-linux-amd64.tar.gz"),
        ("linux", "aarch64") => Some("pawpulse-linux-arm64.tar.gz"),
        ("macos", "aarch64") => Some("pawpulse-darwin-arm64.tar.gz"),
        _ => None,
    }
}

/// 从 `releases/latest` 的重定向地址里取 tag：`…/releases/tag/v0.3.1` → `v0.3.1`。
pub fn tag_from_location(location: &str) -> Option<String> {
    let tag = location.split_once("/releases/tag/")?.1;
    let tag = tag.split(['?', '#', '/']).next()?;
    is_valid_tag(tag).then(|| tag.to_owned())
}

/// tag 会被拼进下载地址，只接受版本号里会出现的字符。
pub fn is_valid_tag(tag: &str) -> bool {
    !tag.is_empty()
        && tag.len() <= 64
        && tag
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+' | '_'))
}

/// `v1.2.3` / `1.2.3-rc1` → 可比较的键。正式版排在同号的预发布版之后。
fn version_key(version: &str) -> Option<(u64, u64, u64, bool, &str)> {
    let v = version.strip_prefix('v').unwrap_or(version);
    let v = v.split_once('+').map_or(v, |(core, _)| core);
    let (core, pre) = match v.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (v, None),
    };
    let mut parts = core.split('.').map(|p| p.parse::<u64>().ok());
    let key = (parts.next()??, parts.next()??, parts.next()??);
    parts
        .next()
        .is_none()
        .then_some((key.0, key.1, key.2, pre.is_none(), pre.unwrap_or_default()))
}

/// `candidate` 是否比 `current` 新。任一个不是 `x.y.z` 形式时返回 `None`。
pub fn is_newer(current: &str, candidate: &str) -> Option<bool> {
    Some(version_key(candidate)? > version_key(current)?)
}

/// 两个版本号是否相同（忽略前缀 `v`）。
pub fn same_version(a: &str, b: &str) -> bool {
    a.strip_prefix('v').unwrap_or(a) == b.strip_prefix('v').unwrap_or(b)
}

/// 在 `SHA256SUMS` 里找 `asset` 的校验和（小写十六进制）。
pub fn expected_sha256(sums: &str, asset: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let mut fields = line.split_whitespace();
        let (sum, name) = (fields.next()?, fields.next()?);
        let hex = sum.len() == 64 && sum.chars().all(|c| c.is_ascii_hexdigit());
        (hex && name.trim_start_matches('*') == asset).then(|| sum.to_ascii_lowercase())
    })
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// `pawpulse --version` 的输出（`pawpulse 0.3.1`）里的版本号。
pub fn version_from_output(output: &str) -> Option<&str> {
    output.trim().strip_prefix("pawpulse ")
}

// ---------- 检查 ----------

/// 从哪里下载。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// 官方仓库的某个 tag。
    Release(String),
    /// `PAWPULSE_BASE_URL` 指向的目录：事先不知道里面是哪个版本。
    Mirror(String),
}

impl Source {
    fn base(&self) -> String {
        match self {
            Source::Release(tag) => format!("https://github.com/{REPO}/releases/download/{tag}"),
            Source::Mirror(base) => base.trim_end_matches('/').to_owned(),
        }
    }
}

pub fn mirror() -> Option<String> {
    std::env::var(BASE_URL_ENV).ok().filter(|v| !v.is_empty())
}

/// 最新正式版的 tag。读 `releases/latest` 的重定向，不走有频率限制的 GitHub API。
pub async fn latest_tag() -> anyhow::Result<String> {
    let client = reqwest::Client::builder()
        .timeout(CHECK_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .context(t!("failed to set up the HTTP client", "初始化请求失败"))?;
    let url = format!("https://github.com/{REPO}/releases/latest");
    let response = client.get(&url).send().await.context(t!(
        "failed to look up the latest version (can this machine reach github.com?)",
        "查询最新版本失败（这台机器能访问 github.com 吗？）"
    ))?;
    response
        .headers()
        .get(reqwest::header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .and_then(tag_from_location)
        .with_context(|| {
            tf!(
                "could not get the latest version from {url} (HTTP {}): the repository may have no release yet",
                "没能从 {url} 得到最新版本（HTTP {}）：仓库可能还没有发布过正式版",
                response.status()
            )
        })
}

// ---------- 安装 ----------

async fn download(client: &reqwest::Client, url: &str) -> anyhow::Result<bytes::Bytes> {
    let response = client
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .with_context(|| tf!("failed to download {url}", "下载 {url} 失败"))?;
    response
        .bytes()
        .await
        .with_context(|| tf!("download of {url} was interrupted", "下载 {url} 中断"))
}

/// 下载、校验并解出新二进制，返回它的临时路径（在 `dir` 里）和它自报的版本号。
async fn fetch_binary(source: &Source, dir: &Path) -> anyhow::Result<(PathBuf, String)> {
    let asset = asset_name(std::env::consts::OS, std::env::consts::ARCH).with_context(|| {
        tf!(
            "no release package for {}/{}; build from source",
            "没有适用于 {}/{} 的发布包，请从源码构建",
            std::env::consts::OS,
            std::env::consts::ARCH
        )
    })?;
    let base = source.base();
    let client = reqwest::Client::builder()
        .timeout(DOWNLOAD_TIMEOUT)
        .build()
        .context(t!("failed to set up the downloader", "初始化下载失败"))?;

    style::step(&tf!("Downloading {base}/{asset}", "下载 {base}/{asset}"));
    let archive = download(&client, &format!("{base}/{asset}")).await?;
    let sums = download(&client, &format!("{base}/SHA256SUMS")).await?;
    let expected = expected_sha256(&String::from_utf8_lossy(&sums), asset).with_context(|| {
        tf!(
            "SHA256SUMS has no entry for {asset}",
            "SHA256SUMS 里没有 {asset}"
        )
    })?;
    let actual = sha256_hex(&archive);
    if expected != actual {
        bail!(tf!(
            "checksum mismatch (expected {expected}, got {actual}); aborted",
            "校验和不一致（期望 {expected}，实际 {actual}），已中止"
        ));
    }
    style::ok(t!("Checksum matches", "校验和一致"));

    let archive_path = dir.join(asset);
    std::fs::write(&archive_path, &archive)
        .context(t!("failed to write the temporary file", "写入临时文件失败"))?;
    // 只解出 `pawpulse` 这一个成员：包里即使有别的路径也不会落盘。
    let status = Command::new("tar")
        .arg("-xzf")
        .arg(&archive_path)
        .arg("-C")
        .arg(dir)
        .arg("pawpulse")
        .status()
        .context(t!("cannot run tar", "无法执行 tar"))?;
    let binary = dir.join("pawpulse");
    if !status.success() || !binary.is_file() {
        bail!(t!(
            "extraction failed: the archive has no pawpulse binary",
            "解压失败：压缩包里没有 pawpulse"
        ));
    }
    set_mode(&binary, 0o755).context(t!("failed to set permissions", "设置权限失败"))?;

    let output = Command::new(&binary).arg("--version").output().context(t!(
        "the new binary cannot run; discarded",
        "新版本无法运行，已丢弃"
    ))?;
    let text = String::from_utf8_lossy(&output.stdout);
    let version = version_from_output(&text)
        .filter(|_| output.status.success())
        .context(t!(
            "the downloaded file does not run as pawpulse; discarded",
            "下载到的文件无法作为 pawpulse 运行，已丢弃"
        ))?
        .to_owned();
    Ok((binary, version))
}

/// 用 `new` 替换 `dest`：先拷到同目录再 rename，正在运行的旧进程不受影响。
fn replace_binary(new: &Path, dest: &Path) -> anyhow::Result<()> {
    let what = tf!("install {}", "安装 {}", dest.display());
    let staged = dest.with_extension("pawpulse-new");
    let _ = std::fs::remove_file(&staged);
    let stage = || -> std::io::Result<()> {
        std::fs::copy(new, &staged)?;
        set_mode(&staged, 0o755)?;
        std::fs::rename(&staged, dest)
    };
    let result = stage();
    if result.is_err() {
        let _ = std::fs::remove_file(&staged);
    }
    privileged(result, &what)
}

/// 当前二进制的真实路径。
///
/// 升级后还没重启的进程，Linux 会把它的 exe 报成 `… (deleted)`（旧 inode 已被 rename 顶掉）：
/// 去掉这个后缀，指回新文件所在的位置。
pub fn current_binary() -> anyhow::Result<PathBuf> {
    let exe = std::env::current_exe().context(t!(
        "cannot determine the location of the current binary",
        "无法确定当前二进制的位置"
    ))?;
    let exe = match exe.to_str().and_then(|s| s.strip_suffix(" (deleted)")) {
        Some(stripped) => PathBuf::from(stripped),
        None => exe,
    };
    std::fs::canonicalize(&exe).with_context(|| tf!("cannot find {}", "找不到 {}", exe.display()))
}

/// 在面板的沙箱之外启动一次升级（临时 systemd 单元），立即返回。只升级到最新发布，不接受参数。
///
/// 面板的单元是 `ProtectSystem=strict`，自己写不了 `/usr/local/bin`；升级过程还要重启面板，
/// 所以不能是面板的子进程。日志在 `journalctl -u pawpulse-upgrade`。
pub fn start_detached() -> Result<(), String> {
    if !service::has_systemd() {
        return Err(t!(
            "this machine has no systemd; run pawpulse upgrade on the command line",
            "这台机器没有 systemd，请在命令行运行 pawpulse upgrade"
        )
        .into());
    }
    let exe = current_binary().map_err(|e| format!("{e:#}"))?;
    // 上次失败留下的同名单元会挡住新的；没有时这条命令失败，忽略。
    let _ = service::systemctl_captured(&["reset-failed", UPGRADE_UNIT]);
    let mut command = Command::new("systemd-run");
    command
        .arg(format!("--unit={UPGRADE_UNIT}"))
        .arg("--description=PawPulse upgrade (started from the panel)")
        .arg("--no-block")
        .arg("--quiet");
    if let Some(base) = mirror() {
        command.arg(format!("--setenv={BASE_URL_ENV}={base}"));
    }
    let out = command
        .arg(exe)
        .arg("upgrade")
        .output()
        .map_err(|e| tf!("cannot run systemd-run: {e}", "无法执行 systemd-run：{e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    Err(tf!(
        "failed to start the upgrade: {}",
        "启动升级失败：{}",
        stderr.lines().last().unwrap_or_default().trim()
    ))
}

/// 重启正在运行的单元（`try-restart`：没在跑的不会被拉起来）。
fn restart_units() {
    if !service::has_systemd() {
        return;
    }
    for unit in [UNIT_NAME, PANEL_UNIT] {
        if !matches!(
            service::unit_status(unit),
            service::DaemonStatus::Active { .. }
        ) {
            continue;
        }
        match service::systemctl_captured(&["try-restart", unit]) {
            Ok(()) => style::ok(&tf!("Restarted {unit}", "已重启 {unit}")),
            Err(e) => style::warn(&tf!(
                "{e}; run systemctl restart {unit} manually",
                "{e}；请手动执行 systemctl restart {unit}"
            )),
        }
    }
}

pub async fn run(args: UpgradeArgs) -> anyhow::Result<()> {
    if std::env::var_os("KUBERNETES_SERVICE_HOST").is_some() {
        bail!(t!(
            "this is a container deployment: the binary is in the image; change the DaemonSet image tag to upgrade",
            "这是容器部署：二进制在镜像里，升级请修改 DaemonSet 的镜像 tag"
        ));
    }
    if let Some(tag) = &args.version
        && !is_valid_tag(tag)
    {
        bail!(tf!(
            "invalid version `{tag}` (expected something like v0.3.1)",
            "版本号 `{tag}` 无效（应形如 v0.3.1）"
        ));
    }

    let source = match (mirror(), &args.version) {
        (Some(base), version) => {
            if version.is_some() {
                style::warn(&tf!(
                    "{BASE_URL_ENV} is set, so --version has no effect",
                    "设置了 {BASE_URL_ENV}，--version 不起作用"
                ));
            }
            if args.check {
                bail!(tf!(
                    "with {BASE_URL_ENV} set, the mirror's version is not known in advance; run pawpulse upgrade directly",
                    "设置了 {BASE_URL_ENV} 时无法事先知道镜像里的版本，请直接运行 pawpulse upgrade"
                ));
            }
            Source::Mirror(base)
        }
        (None, Some(tag)) => Source::Release(tag.clone()),
        (None, None) => Source::Release(latest_tag().await?),
    };

    if let Source::Release(tag) = &source {
        let newer = is_newer(CURRENT, tag);
        if args.check {
            match newer {
                Some(true) => style::ok(&tf!(
                    "New version {tag} available (current v{CURRENT}); run sudo pawpulse upgrade",
                    "有新版本 {tag}（当前 v{CURRENT}），运行 sudo pawpulse upgrade 升级"
                )),
                _ => style::ok(&tf!(
                    "Up to date (current v{CURRENT}, latest release {tag})",
                    "已是最新（当前 v{CURRENT}，最新发布 {tag}）"
                )),
            }
            return Ok(());
        }
        // 指定了 --version 就照装（包括降级）；没指定时只在确实更新的情况下才装。
        let wanted = if args.version.is_some() {
            !same_version(CURRENT, tag)
        } else {
            newer == Some(true)
        };
        if !wanted && !args.force {
            style::ok(&tf!(
                "Current v{CURRENT} needs no upgrade (target {tag}); add --force to reinstall",
                "当前 v{CURRENT} 不需要升级（目标 {tag}）；要重新安装请加 --force"
            ));
            return Ok(());
        }
    }

    let dest = current_binary()?;
    let dir = std::env::temp_dir().join(format!("pawpulse-upgrade-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir(&dir).context(t!(
        "failed to create the temporary directory",
        "创建临时目录失败"
    ))?;
    let fetched = fetch_binary(&source, &dir).await;
    let result = fetched.and_then(|(binary, version)| {
        if let Source::Release(tag) = &source
            && !same_version(&version, tag)
        {
            bail!(tf!(
                "the downloaded binary reports version {version}, which does not match {tag}; aborted",
                "下载到的二进制自报版本 {version}，与 {tag} 不符，已中止"
            ));
        }
        if same_version(&version, CURRENT) && !args.force {
            style::ok(&tf!(
                "The mirror has the current version v{CURRENT}; nothing changed",
                "镜像里的版本就是当前的 v{CURRENT}，没有改动"
            ));
            return Ok(None);
        }
        replace_binary(&binary, &dest)?;
        Ok(Some(version))
    });
    let _ = std::fs::remove_dir_all(&dir);

    let Some(version) = result? else {
        return Ok(());
    };
    style::ok(&tf!(
        "Installed v{version} (was v{CURRENT}) to {}",
        "已安装 v{version}（原 v{CURRENT}）到 {}",
        dest.display()
    ));
    if args.no_restart {
        style::step(t!(
            "Services not restarted: the new version takes effect after sudo pawpulse service restart",
            "没有重启服务：sudo pawpulse service restart 后新版本才生效"
        ));
    } else {
        restart_units();
    }
    Ok(())
}

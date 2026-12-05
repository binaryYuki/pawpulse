//! 界面语言（decisions.md D15）。默认英文，可切到中文。
//!
//! 语言按这个顺序决定，先找到的生效：
//! 1. 环境变量 `PAWPULSE_LANG`；
//! 2. 全机设置 `/etc/pawpulse/lang`（`sudo pawpulse set language cn` 写它，守护进程和面板也读它）；
//! 3. 当前用户的设置 `~/.config/pawpulse/lang`（没有 root 权限时写这里）；
//! 4. 英文。
//!
//! 文案写在用到它的地方，两种语言并排：`t!("English", "中文")`；带参数的用
//! `tf!("{n} items", "{n} 项")`。不设资源文件：这个项目的文案量不大，放在一起便于对照着改。
//!
//! 不翻译的：上报给监控平台的失败原因、指标名和日志字段名（它们是给机器和告警规则用的）。

pub mod help_cn;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};

pub const ENV: &str = "PAWPULSE_LANG";
/// 全机的语言设置。和 `/etc/pawpulse/pawpulse.env` 分开放：后者是否存在代表"装没装守护进程"。
pub const SYSTEM_FILE: &str = "/etc/pawpulse/lang";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    Cn,
}

impl Lang {
    /// 写进设置文件、环境变量和接口里的名字。
    pub fn as_str(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Cn => "cn",
        }
    }

    /// 给人看的名字（用它自己的语言）。
    pub fn label(self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::Cn => "中文",
        }
    }

    /// 接受常见写法：`en` / `english` / `cn` / `zh` / `zh-CN` / `zh_CN.UTF-8` / `chinese`。
    pub fn parse(input: &str) -> Option<Lang> {
        let s = input.trim().to_ascii_lowercase();
        let head = s.split(['-', '_', '.']).next().unwrap_or_default();
        match head {
            "en" | "english" => Some(Lang::En),
            "cn" | "zh" | "chinese" | "中文" => Some(Lang::Cn),
            _ => None,
        }
    }
}

impl std::str::FromStr for Lang {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Lang::parse(s).ok_or_else(|| format!("unknown language `{s}` (expected en or cn)"))
    }
}

const UNSET: u8 = 0;
static CURRENT: AtomicU8 = AtomicU8::new(UNSET);

fn encode(lang: Lang) -> u8 {
    match lang {
        Lang::En => 1,
        Lang::Cn => 2,
    }
}

/// 当前语言。第一次调用时按模块说明里的顺序解析，之后不再读文件。
pub fn lang() -> Lang {
    match CURRENT.load(Ordering::Relaxed) {
        1 => Lang::En,
        2 => Lang::Cn,
        _ => {
            let resolved = load();
            // 并发的首次调用解析出的结果相同，谁写都一样；已经被 `set` 改过就不覆盖。
            let _ = CURRENT.compare_exchange(
                UNSET,
                encode(resolved),
                Ordering::Relaxed,
                Ordering::Relaxed,
            );
            match CURRENT.load(Ordering::Relaxed) {
                2 => Lang::Cn,
                _ => Lang::En,
            }
        }
    }
}

/// 覆盖当前进程的语言（测试，以及 `set language` 写完后立刻用新语言回话）。
pub fn set(lang: Lang) {
    CURRENT.store(encode(lang), Ordering::Relaxed);
}

pub fn user_file() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("pawpulse").join("lang"))
}

/// 三个来源里第一个能认出来的；都没有就是英文。认不出来的值当作没设。
pub fn resolve(env: Option<&str>, system: Option<&str>, user: Option<&str>) -> Lang {
    [env, system, user]
        .into_iter()
        .flatten()
        .find_map(Lang::parse)
        .unwrap_or(Lang::En)
}

fn read(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

fn load() -> Lang {
    resolve(
        std::env::var(ENV).ok().as_deref(),
        read(Path::new(SYSTEM_FILE)).as_deref(),
        user_file().and_then(|p| read(&p)).as_deref(),
    )
}

/// 按当前语言二选一：`t!("English", "中文")`。两边可以是任意同类型的表达式。
#[macro_export]
macro_rules! t {
    ($en:expr, $cn:expr $(,)?) => {
        match $crate::i18n::lang() {
            $crate::i18n::Lang::En => $en,
            $crate::i18n::Lang::Cn => $cn,
        }
    };
}

/// 按当前语言格式化成 `String`：`tf!("{n} items", "{n} 项")`，也可以带位置参数。
/// 两个格式串用到的参数要一致。
#[macro_export]
macro_rules! tf {
    ($en:literal, $cn:literal $(, $($arg:tt)*)?) => {
        match $crate::i18n::lang() {
            $crate::i18n::Lang::En => format!($en $(, $($arg)*)?),
            $crate::i18n::Lang::Cn => format!($cn $(, $($arg)*)?),
        }
    };
}

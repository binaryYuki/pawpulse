//! 普通命令（非全屏界面）的彩色输出。遵守 `NO_COLOR`，输出不是终端时不着色。

use std::io::IsTerminal;
use std::sync::OnceLock;

pub const BRAND: (u8, u8, u8) = (255, 138, 101);
pub const GREEN: (u8, u8, u8) = (126, 211, 133);
pub const YELLOW: (u8, u8, u8) = (240, 198, 116);
pub const RED: (u8, u8, u8) = (240, 113, 120);
pub const BLUE: (u8, u8, u8) = (130, 170, 255);
pub const PINK: (u8, u8, u8) = (240, 98, 146);
pub const VIOLET: (u8, u8, u8) = (149, 117, 205);
pub const DIM: (u8, u8, u8) = (128, 134, 150);

pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("NO_COLOR").is_none() && std::io::stderr().is_terminal())
}

/// 终端是否声明支持 24 位色。没声明时退回 256 色（老版本的 macOS 终端、部分 SSH 会话）。
pub fn truecolor() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("COLORTERM").is_ok_and(|v| v.contains("truecolor") || v.contains("24bit"))
    })
}

/// RGB 折算到 xterm 256 色的 6×6×6 色块里最近的一格。
pub fn to_256((r, g, b): (u8, u8, u8)) -> u8 {
    const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let nearest = |c: u8| {
        (0..6u8)
            .min_by_key(|i| LEVELS[*i as usize].abs_diff(c))
            .unwrap_or(0)
    };
    16 + 36 * nearest(r) + 6 * nearest(g) + nearest(b)
}

pub fn paint(text: &str, rgb: (u8, u8, u8)) -> String {
    if !enabled() {
        return text.to_owned();
    }
    if truecolor() {
        let (r, g, b) = rgb;
        format!("\x1b[38;2;{r};{g};{b}m{text}\x1b[0m")
    } else {
        format!("\x1b[38;5;{}m{text}\x1b[0m", to_256(rgb))
    }
}

pub fn bold(text: &str) -> String {
    if enabled() {
        format!("\x1b[1m{text}\x1b[0m")
    } else {
        text.to_owned()
    }
}

/// 步骤标题，例如 `▸ 写入 systemd 单元`。
pub fn step(text: &str) {
    eprintln!("{} {text}", paint("▸", BRAND));
}

pub fn ok(text: &str) {
    eprintln!("{} {text}", paint("✓", GREEN));
}

pub fn warn(text: &str) {
    eprintln!("{} {text}", paint("!", YELLOW));
}

pub fn fail(text: &str) {
    eprintln!("{} {text}", paint("✗", RED));
}

pub fn hint(text: &str) {
    eprintln!("  {}", paint(text, DIM));
}

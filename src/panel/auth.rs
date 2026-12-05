//! 面板的登录：命令行签发的一次性 token 换浏览器会话。
//!
//! - 登录 token 由 `pawpulse tunnel token` 生成，只在终端显示一次；磁盘上只存它的 SHA-256
//!   和过期时间（[`LOGIN_TOKEN_FILE`](crate::host::LOGIN_TOKEN_FILE)）。同一时刻只有一个待用
//!   token，再签发一个会顶掉上一个。
//! - 用掉即删。删除成功的那一个请求才算登录成功，所以并发提交同一个 token 也只有一个能进。
//! - 会话只存在面板进程的内存里：面板重启（或关闭 tunnel）后全部失效。

use crate::{t, tf};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Context;
use aws_lc_rs::rand::{SecureRandom, SystemRandom};
use aws_lc_rs::{constant_time, digest};

/// 登录 token 签发后多久不用就作废。
pub const LOGIN_TTL: Duration = Duration::from_secs(10 * 60);
pub const SESSION_TTL: Duration = Duration::from_secs(12 * 60 * 60);
const MAX_SESSIONS: usize = 8;
/// 每个窗口内允许的登录失败次数。token 是 256 位随机数，猜不出来；这只是不让人白白消耗 CPU。
const MAX_FAILURES: u32 = 10;
const FAILURE_WINDOW: Duration = Duration::from_secs(60);

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha256_hex(text: &str) -> String {
    hex(digest::digest(&digest::SHA256, text.as_bytes()).as_ref())
}

/// 256 位随机数的十六进制。
pub fn random_token() -> anyhow::Result<String> {
    let mut bytes = [0u8; 32];
    SystemRandom::new().fill(&mut bytes).map_err(|_| {
        anyhow::anyhow!(t!(
            "system random number generator unavailable",
            "系统随机数不可用"
        ))
    })?;
    Ok(hex(&bytes))
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

/// 落盘的记录：`<token 的 sha256> <过期的 unix 秒>`。
pub fn render_login_record(token: &str, expires_at: u64) -> String {
    format!("{} {expires_at}\n", sha256_hex(token))
}

/// 提交的 token 是否与记录相符且没过期。
pub fn verify_login_record(record: &str, presented: &str, now: u64) -> bool {
    let mut parts = record.split_whitespace();
    let (Some(hash), Some(expires)) = (parts.next(), parts.next()) else {
        return false;
    };
    let Ok(expires) = expires.parse::<u64>() else {
        return false;
    };
    let presented = sha256_hex(presented);
    now < expires
        && constant_time::verify_slices_are_equal(hash.as_bytes(), presented.as_bytes()).is_ok()
}

/// 签发一个新的登录 token，返回明文（调用方只应显示一次）。
pub fn issue_login_token(path: &Path) -> anyhow::Result<String> {
    let token = random_token()?;
    let record = render_login_record(&token, unix_now() + LOGIN_TTL.as_secs());
    crate::cli::service::write_file(path, &record, 0o600)?;
    Ok(token)
}

/// 校验并作废登录 token。只有亲手删掉记录文件的调用才返回 `true`。
pub fn consume_login_token(path: &Path, presented: &str, now: u64) -> bool {
    let Ok(record) = std::fs::read_to_string(path) else {
        return false;
    };
    verify_login_record(&record, presented, now) && std::fs::remove_file(path).is_ok()
}

pub fn revoke_login_token(path: &Path) -> anyhow::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(e).with_context(|| tf!("failed to delete {}", "删除 {} 失败", path.display()))
        }
        _ => Ok(()),
    }
}

/// 内存里的浏览器会话。键是会话 token 的哈希，进程内存被读到也拿不到能用的 cookie。
#[derive(Default)]
pub struct Sessions {
    inner: Mutex<HashMap<String, Instant>>,
}

impl Sessions {
    pub fn create(&self, now: Instant) -> anyhow::Result<String> {
        let token = random_token()?;
        let mut map = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|_, expires| *expires > now);
        // 满了就挤掉最早过期的：登录本身要一次性 token，不会被外人刷满。
        while map.len() >= MAX_SESSIONS {
            let Some(oldest) = map.iter().min_by_key(|(_, e)| **e).map(|(k, _)| k.clone()) else {
                break;
            };
            map.remove(&oldest);
        }
        map.insert(sha256_hex(&token), now + SESSION_TTL);
        Ok(token)
    }

    pub fn valid(&self, token: &str, now: Instant) -> bool {
        let map = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        map.get(&sha256_hex(token))
            .is_some_and(|expires| *expires > now)
    }

    pub fn revoke(&self, token: &str) {
        let mut map = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        map.remove(&sha256_hex(token));
    }
}

/// 登录失败的限速。
#[derive(Default)]
pub struct Throttle {
    inner: Mutex<Option<(Instant, u32)>>,
}

impl Throttle {
    /// 当前是否还允许尝试。
    pub fn allowed(&self, now: Instant) -> bool {
        let state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        match *state {
            Some((start, count)) => {
                now.duration_since(start) >= FAILURE_WINDOW || count < MAX_FAILURES
            }
            None => true,
        }
    }

    pub fn record_failure(&self, now: Instant) {
        let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        *state = match *state {
            Some((start, count)) if now.duration_since(start) < FAILURE_WINDOW => {
                Some((start, count + 1))
            }
            _ => Some((now, 1)),
        };
    }
}

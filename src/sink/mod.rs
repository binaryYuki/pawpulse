//! 输出端：心跳（T06）、指标（T10）。

use crate::{t, tf};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;

use crate::model::{Heartbeats, Sink, SinkError};

pub mod betterstack;
pub mod gatus;
pub mod metrics;
pub mod pulsetic;

pub use betterstack::BetterStackHeartbeat;
pub use gatus::GatusHeartbeat;
pub use metrics::BetterStackMetrics;
pub use pulsetic::PulseticHeartbeat;

/// 出站请求超时。
pub(crate) const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// 重试退避基数：1s、2s、4s，共 3 次重试。
pub(crate) const DEFAULT_RETRY_BASE: Duration = Duration::from_secs(1);
pub(crate) const MAX_RETRIES: u32 = 3;

/// 构造三个心跳 sink（Better Stack、Pulsetic、Gatus）。
pub fn build_heartbeat_sinks(
    client: reqwest::Client,
    heartbeats: watch::Receiver<Arc<Heartbeats>>,
) -> Vec<Arc<dyn Sink>> {
    vec![
        Arc::new(BetterStackHeartbeat::new(
            client.clone(),
            heartbeats.clone(),
        )),
        Arc::new(PulseticHeartbeat::new(client.clone(), heartbeats.clone())),
        Arc::new(GatusHeartbeat::new(client, heartbeats)),
    ]
}

/// 构造全部 sink：前者是三个心跳 sink，后者是指标 sink（未配置 metrics 段时自行空操作）。
pub fn build_sinks(
    client: reqwest::Client,
    heartbeats: watch::Receiver<Arc<Heartbeats>>,
) -> (Vec<Arc<dyn Sink>>, Arc<BetterStackMetrics>) {
    let metrics = Arc::new(BetterStackMetrics::new(client.clone(), heartbeats.clone()));
    (build_heartbeat_sinks(client, heartbeats), metrics)
}

/// 按字符边界把字符串截断到不超过 `max` 字节。
pub(crate) fn truncate_utf8(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// 把 reqwest 错误归类成不含 URL 的描述。
pub(crate) fn describe_reqwest_error(e: &reqwest::Error) -> &'static str {
    if e.is_timeout() {
        t!("request timed out", "请求超时")
    } else if e.is_connect() {
        t!("connection failed", "连接失败")
    } else {
        t!("request failed", "请求失败")
    }
}

/// 带重试的发送：网络错误和 5xx 按 base、2base、4base 重试最多 3 次；4xx 不重试。
/// `build` 每次尝试都会被调用以生成新的请求。返回错误不含 URL。
pub(crate) async fn send_with_retry(
    sink: &'static str,
    service: &str,
    retry_base: Duration,
    build: impl Fn() -> reqwest::RequestBuilder,
) -> Result<(), SinkError> {
    let mut attempt = 0u32;
    loop {
        let (status, message) = match build().timeout(REQUEST_TIMEOUT).send().await {
            Ok(resp) => {
                let st = resp.status();
                if st.is_success() {
                    return Ok(());
                }
                if !st.is_server_error() {
                    return Err(SinkError {
                        sink,
                        service: service.to_owned(),
                        status: Some(st.as_u16()),
                        message: tf!(
                            "server rejected the request, status {}, not retrying",
                            "服务端拒绝请求，状态码 {}，不重试",
                            st.as_u16()
                        ),
                    });
                }
                (
                    Some(st.as_u16()),
                    tf!(
                        "server error, status {}",
                        "服务端错误，状态码 {}",
                        st.as_u16()
                    ),
                )
            }
            Err(e) => (None, describe_reqwest_error(&e).to_owned()),
        };
        if attempt >= MAX_RETRIES {
            return Err(SinkError {
                sink,
                service: service.to_owned(),
                status,
                message: tf!(
                    "giving up after {MAX_RETRIES} retries: {message}",
                    "重试 {MAX_RETRIES} 次后放弃: {message}"
                ),
            });
        }
        tokio::time::sleep(retry_base * 2u32.pow(attempt)).await;
        attempt += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_respects_char_boundary() {
        let s = "界".repeat(10); // 30 字节
        let t = truncate_utf8(&s, 8);
        assert_eq!(t.len(), 6);
        assert_eq!(truncate_utf8("abc", 10), "abc");
        assert_eq!(truncate_utf8("界", 2), "");
    }
}

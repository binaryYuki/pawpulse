//! Better Stack 心跳 sink。
//!
//! Up   -> `GET <url>`
//! Down -> `POST <url>/fail`，body = reason（decisions Q4：上线前需人工验证，必要时改成 `/1`）
//! Unknown -> 不发请求

use crate::t;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::watch;

use super::{DEFAULT_RETRY_BASE, send_with_retry, truncate_utf8};
use crate::model::{Health, Heartbeats, Sink, SinkError, SinkKind, Target, TargetState};

/// 失败路径后缀。Q4 若验证 body 不可见，改成 `"/1"` 即可。
pub const FAIL_SUFFIX: &str = "/fail";
/// `/fail` body 的最大字节数。
pub const MAX_REASON_BYTES: usize = 2000;

pub struct BetterStackHeartbeat {
    client: reqwest::Client,
    heartbeats: watch::Receiver<Arc<Heartbeats>>,
    retry_base: Duration,
}

impl BetterStackHeartbeat {
    pub fn new(client: reqwest::Client, heartbeats: watch::Receiver<Arc<Heartbeats>>) -> Self {
        Self {
            client,
            heartbeats,
            retry_base: DEFAULT_RETRY_BASE,
        }
    }

    /// 覆盖重试退避基数（默认 1s），主要给测试用。
    pub fn with_retry_base(mut self, base: Duration) -> Self {
        self.retry_base = base;
        self
    }
}

#[async_trait]
impl Sink for BetterStackHeartbeat {
    fn name(&self) -> &'static str {
        "betterstack"
    }

    async fn report_state(&self, target: &Target, state: &TargetState) -> Result<(), SinkError> {
        if !target.sinks.contains(&SinkKind::Betterstack) {
            return Ok(());
        }
        if state.health == Health::Unknown {
            return Ok(());
        }
        // 每次读最新值，心跳文件重载后自动生效；不跨 await 持有 watch 的读锁。
        let url = {
            let hb = self.heartbeats.borrow();
            hb.url(&target.service, SinkKind::Betterstack)
                .map(|s| s.expose().trim_end_matches('/').to_owned())
        };
        let Some(url) = url else {
            tracing::warn!(service = %target.service, sink = "betterstack", "{}", t!("no URL for this service in the heartbeats file, skipping", "心跳文件中没有该 service 的 URL，跳过"));
            return Ok(());
        };
        let service = target.service.to_string();
        match state.health {
            Health::Up => {
                send_with_retry("betterstack", &service, self.retry_base, || {
                    self.client.get(&url)
                })
                .await
            }
            Health::Down => {
                let fail_url = format!("{url}{FAIL_SUFFIX}");
                let body = truncate_utf8(state.reason.as_deref().unwrap_or(""), MAX_REASON_BYTES)
                    .to_owned();
                send_with_retry("betterstack", &service, self.retry_base, || {
                    self.client
                        .post(&fail_url)
                        .header("Content-Type", "text/plain; charset=utf-8")
                        .body(body.clone())
                })
                .await
            }
            Health::Unknown => Ok(()),
        }
    }
}

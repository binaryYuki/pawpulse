//! Gatus 心跳 sink（自建的 external endpoint）。
//!
//! 每个 service 的 URL 是它在 Gatus 里 external endpoint 的推送地址，
//! `https://<gatus>/api/v1/endpoints/<key>/external`；token 是心跳文件里共用的 `gatus.token`，
//! 即 endpoint 配置里的 `token`。
//!
//! Up -> `POST <url>?success=true`；Down -> `POST <url>?success=false&error=<reason>`；
//! Unknown -> 不发请求，长时间没有推送由 Gatus 的 `heartbeat.interval` 判为失败。

use crate::t;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::watch;

use super::{DEFAULT_RETRY_BASE, send_with_retry, truncate_utf8};
use crate::model::{Health, Heartbeats, Sink, SinkError, SinkKind, Target, TargetState};

/// 失败原因的上限（编码前的字节数）。它进 URL 的查询串，编码后最多约三倍，
/// 比 Better Stack 的请求体留得紧一些。
pub const MAX_ERROR_BYTES: usize = 1000;

pub struct GatusHeartbeat {
    client: reqwest::Client,
    heartbeats: watch::Receiver<Arc<Heartbeats>>,
    retry_base: Duration,
}

impl GatusHeartbeat {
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
impl Sink for GatusHeartbeat {
    fn name(&self) -> &'static str {
        "gatus"
    }

    async fn report_state(&self, target: &Target, state: &TargetState) -> Result<(), SinkError> {
        if !target.sinks.contains(&SinkKind::Gatus) {
            return Ok(());
        }
        let success = match state.health {
            Health::Up => true,
            Health::Down => false,
            Health::Unknown => return Ok(()),
        };
        // 每次读最新值，心跳文件重载后自动生效；不跨 await 持有 watch 的读锁。
        let (url, token) = {
            let hb = self.heartbeats.borrow();
            (
                hb.url(&target.service, SinkKind::Gatus)
                    .map(|s| s.expose().to_owned()),
                hb.gatus().map(|g| g.token.expose().to_owned()),
            )
        };
        let Some(url) = url else {
            tracing::warn!(service = %target.service, sink = "gatus", "{}", t!("no URL for this service in the heartbeats file, skipping", "心跳文件中没有该 service 的 URL，跳过"));
            return Ok(());
        };
        let service = target.service.to_string();
        let Some(token) = token else {
            return Err(SinkError {
                sink: "gatus",
                service,
                status: None,
                message: t!(
                    "the heartbeats file has no gatus.token",
                    "心跳文件里没有 gatus.token"
                )
                .to_owned(),
            });
        };
        // 解析失败的原因里会带 URL，只报一句固定的话。
        let Ok(mut push) = reqwest::Url::parse(&url) else {
            return Err(SinkError {
                sink: "gatus",
                service,
                status: None,
                message: t!(
                    "the gatus URL in the heartbeats file is not a valid URL",
                    "心跳文件里的 gatus URL 不是合法的 URL"
                )
                .to_owned(),
            });
        };
        {
            let mut query = push.query_pairs_mut();
            query.append_pair("success", if success { "true" } else { "false" });
            if !success {
                let reason = state.reason.as_deref().unwrap_or("");
                if !reason.is_empty() {
                    query.append_pair("error", truncate_utf8(reason, MAX_ERROR_BYTES));
                }
            }
        }
        send_with_retry("gatus", &service, self.retry_base, || {
            self.client.post(push.clone()).bearer_auth(&token)
        })
        .await
    }
}

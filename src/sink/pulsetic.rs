//! Pulsetic 心跳 sink。
//!
//! Up -> `GET <url>`；Down / Unknown -> 不发请求，靠心跳超时触发告警（decisions Q1）。

use crate::t;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::watch;

use super::{DEFAULT_RETRY_BASE, send_with_retry};
use crate::model::{Health, Heartbeats, Sink, SinkError, SinkKind, Target, TargetState};

pub struct PulseticHeartbeat {
    client: reqwest::Client,
    heartbeats: watch::Receiver<Arc<Heartbeats>>,
    retry_base: Duration,
}

impl PulseticHeartbeat {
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
impl Sink for PulseticHeartbeat {
    fn name(&self) -> &'static str {
        "pulsetic"
    }

    async fn report_state(&self, target: &Target, state: &TargetState) -> Result<(), SinkError> {
        if !target.sinks.contains(&SinkKind::Pulsetic) || state.health != Health::Up {
            return Ok(());
        }
        let url = {
            let hb = self.heartbeats.borrow();
            hb.url(&target.service, SinkKind::Pulsetic)
                .map(|s| s.expose().to_owned())
        };
        let Some(url) = url else {
            tracing::warn!(service = %target.service, sink = "pulsetic", "{}", t!("no URL for this service in the heartbeats file, skipping", "心跳文件中没有该 service 的 URL，跳过"));
            return Ok(());
        };
        send_with_retry(
            "pulsetic",
            &target.service.to_string(),
            self.retry_base,
            || self.client.get(&url),
        )
        .await
    }
}

//! Better Stack 指标 sink（decisions F1）。
//!
//! `push_samples` 只入缓冲，达到 500 条时触发发送；runtime 每 15s 调 `flush`。
//! 响应处理：202 成功；403/406 丢弃该批并记 error；413 对半拆分重发；
//! 网络错误和 5xx 保留在缓冲里下轮再发。

use crate::{t, tf};
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use tokio::sync::{Mutex as AsyncMutex, watch};

use super::{REQUEST_TIMEOUT, describe_reqwest_error};
use crate::model::{Heartbeats, MetricKind, MetricsEndpoint, Sample, Sink, SinkError};

/// 缓冲条数上限。
pub const MAX_BUFFER: usize = 10_000;
/// 样本最长保留时间。
pub const MAX_AGE: Duration = Duration::from_secs(5 * 60);
/// 每批最多条数，同时是触发发送的阈值。
pub const BATCH_SIZE: usize = 500;

pub struct BetterStackMetrics {
    client: reqwest::Client,
    heartbeats: watch::Receiver<Arc<Heartbeats>>,
    buffer: std::sync::Mutex<VecDeque<Sample>>,
    /// 串行化 flush，避免并发发送同一批。
    flush_lock: AsyncMutex<()>,
    dropped: AtomicU64,
    dropped_logged: AtomicU64,
    disabled_logged: AtomicBool,
}

enum ChunkOutcome {
    Sent,
    /// 该批被丢弃（403/406/单条 413），带状态码。
    Discarded(u16),
    /// 需要保留重发的样本，以及原因。
    Retain(Vec<Sample>, SinkError),
}

fn metrics_url(ep: &MetricsEndpoint) -> String {
    let host = ep.host.trim_end_matches('/');
    if host.contains("://") {
        format!("{host}/metrics")
    } else {
        format!("https://{host}/metrics")
    }
}

/// 序列化为 NDJSON。返回 (body, 序列化的条数)；非有限值的样本被跳过。
fn encode_ndjson(batch: &[Sample]) -> (String, usize) {
    let mut out = String::new();
    let mut skipped = 0;
    for s in batch {
        if !s.value.is_finite() {
            skipped += 1;
            continue;
        }
        let dt =
            s.at.duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
        let value = serde_json::json!({ "value": s.value });
        let key = match s.kind {
            MetricKind::Gauge => "gauge",
            MetricKind::Counter => "counter",
        };
        let mut obj = serde_json::Map::new();
        obj.insert("name".into(), s.name.into());
        obj.insert(key.into(), value);
        obj.insert("tags".into(), serde_json::json!(s.tags));
        obj.insert("dt".into(), dt.into());
        // Map 序列化不会失败；万一失败就跳过该条。
        match serde_json::to_string(&obj) {
            Ok(line) => {
                out.push_str(&line);
                out.push('\n');
            }
            Err(_) => skipped += 1,
        }
    }
    (out, batch.len() - skipped)
}

fn sink_err(status: Option<u16>, message: String) -> SinkError {
    SinkError {
        sink: "betterstack-metrics",
        service: "-".to_owned(),
        status,
        message,
    }
}

impl BetterStackMetrics {
    pub fn new(client: reqwest::Client, heartbeats: watch::Receiver<Arc<Heartbeats>>) -> Self {
        Self {
            client,
            heartbeats,
            buffer: std::sync::Mutex::new(VecDeque::new()),
            flush_lock: AsyncMutex::new(()),
            dropped: AtomicU64::new(0),
            dropped_logged: AtomicU64::new(0),
            disabled_logged: AtomicBool::new(false),
        }
    }

    /// 累计被丢弃的样本数（缓冲溢出、过期、被 403/406 拒绝、非有限值）。
    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    /// 当前缓冲中的样本数。
    pub fn buffered(&self) -> usize {
        self.lock_buffer().len()
    }

    fn lock_buffer(&self) -> std::sync::MutexGuard<'_, VecDeque<Sample>> {
        // 中毒时数据仍然可用，直接取出。
        self.buffer.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn endpoint(&self) -> Option<MetricsEndpoint> {
        self.heartbeats.borrow().metrics().cloned()
    }

    fn add_dropped(&self, n: usize) {
        if n > 0 {
            self.dropped.fetch_add(n as u64, Ordering::Relaxed);
        }
    }

    /// 丢最旧的直到满足条数上限，并清掉过期样本。调用者持有缓冲锁。
    fn enforce_limits(&self, buf: &mut VecDeque<Sample>) {
        let mut dropped = 0;
        if let Some(cutoff) = SystemTime::now().checked_sub(MAX_AGE) {
            // 缓冲大体按时间有序，从队首清过期的。
            while buf.front().is_some_and(|s| s.at < cutoff) {
                buf.pop_front();
                dropped += 1;
            }
        }
        while buf.len() > MAX_BUFFER {
            buf.pop_front();
            dropped += 1;
        }
        self.add_dropped(dropped);
    }

    /// 发送缓冲中的全部样本，每批至多 500 条。由 runtime 每 15s 调用。
    pub async fn flush(&self) -> Result<(), SinkError> {
        let _guard = self.flush_lock.lock().await;
        let Some(ep) = self.endpoint() else {
            return Ok(());
        };
        let url = metrics_url(&ep);
        let mut first_err: Option<SinkError> = None;

        loop {
            let batch: Vec<Sample> = {
                let mut buf = self.lock_buffer();
                self.enforce_limits(&mut buf);
                let n = buf.len().min(BATCH_SIZE);
                buf.drain(..n).collect()
            };
            if batch.is_empty() {
                break;
            }
            match self.send_chunk(&url, &ep, batch).await {
                ChunkOutcome::Sent => {}
                ChunkOutcome::Discarded(status) => {
                    first_err.get_or_insert_with(|| {
                        sink_err(
                            Some(status),
                            tf!(
                                "batch rejected by the server ({status}), dropped",
                                "批次被服务端拒绝（{status}），已丢弃"
                            ),
                        )
                    });
                }
                ChunkOutcome::Retain(samples, err) => {
                    // 放回队首，下轮再发；本轮不再继续。
                    let mut buf = self.lock_buffer();
                    for s in samples.into_iter().rev() {
                        buf.push_front(s);
                    }
                    self.enforce_limits(&mut buf);
                    first_err.get_or_insert(err);
                    break;
                }
            }
        }

        let total = self.dropped();
        let prev = self.dropped_logged.swap(total, Ordering::Relaxed);
        if total > prev {
            tracing::warn!(
                dropped_total = total,
                dropped_now = total - prev,
                "{}",
                t!("metric samples dropped", "指标样本被丢弃")
            );
        }
        match first_err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    async fn send_chunk(
        &self,
        url: &str,
        ep: &MetricsEndpoint,
        chunk: Vec<Sample>,
    ) -> ChunkOutcome {
        let (body, sent) = encode_ndjson(&chunk);
        self.add_dropped(chunk.len() - sent);
        if sent == 0 {
            return ChunkOutcome::Sent;
        }
        let resp = self
            .client
            .post(url)
            .bearer_auth(ep.token.expose())
            .header("Content-Type", "application/x-ndjson")
            .timeout(REQUEST_TIMEOUT)
            .body(body)
            .send()
            .await;
        let status = match resp {
            Ok(r) => r.status().as_u16(),
            Err(e) => {
                let msg = describe_reqwest_error(&e);
                tracing::warn!(
                    samples = chunk.len(),
                    reason = msg,
                    "{}",
                    t!(
                        "metrics push failed, keeping samples for the next round",
                        "指标推送失败，保留样本待下轮重发"
                    )
                );
                return ChunkOutcome::Retain(chunk, sink_err(None, msg.to_owned()));
            }
        };
        match status {
            200..=299 => ChunkOutcome::Sent,
            413 if chunk.len() > 1 => {
                let mut right = chunk;
                let left: Vec<Sample> = right.drain(..right.len() / 2).collect();
                let mut retained = Vec::new();
                let mut last_err = None;
                let mut discarded = None;
                for half in [left, right] {
                    // 异步递归需要装箱。
                    match Box::pin(self.send_chunk(url, ep, half)).await {
                        ChunkOutcome::Sent => {}
                        ChunkOutcome::Discarded(s) => discarded = Some(s),
                        ChunkOutcome::Retain(s, e) => {
                            retained.extend(s);
                            last_err = Some(e);
                        }
                    }
                }
                match (last_err, discarded) {
                    (Some(e), _) => ChunkOutcome::Retain(retained, e),
                    (None, Some(s)) => ChunkOutcome::Discarded(s),
                    (None, None) => ChunkOutcome::Sent,
                }
            }
            403 | 406 | 413 => {
                tracing::error!(
                    status,
                    samples = chunk.len(),
                    "{}",
                    t!(
                        "metrics batch rejected and dropped (config or format problem, retrying will not help)",
                        "指标批次被拒绝，已丢弃（配置或格式问题，重试无意义）"
                    )
                );
                self.add_dropped(chunk.len());
                ChunkOutcome::Discarded(status)
            }
            s => {
                tracing::warn!(
                    status = s,
                    samples = chunk.len(),
                    "{}",
                    t!(
                        "metrics push failed, keeping samples for the next round",
                        "指标推送失败，保留样本待下轮重发"
                    )
                );
                ChunkOutcome::Retain(
                    chunk,
                    sink_err(
                        Some(s),
                        tf!("server returned status {s}", "服务端返回状态码 {s}"),
                    ),
                )
            }
        }
    }
}

#[async_trait]
impl Sink for BetterStackMetrics {
    fn name(&self) -> &'static str {
        "betterstack-metrics"
    }

    async fn push_samples(&self, samples: &[Sample]) -> Result<(), SinkError> {
        if self.endpoint().is_none() {
            if !self.disabled_logged.swap(true, Ordering::Relaxed) {
                tracing::info!(
                    "{}",
                    t!(
                        "no metrics section in the heartbeats file, metrics sink disabled",
                        "心跳文件没有 metrics 段，指标 sink 未启用"
                    )
                );
            }
            return Ok(());
        }
        let should_flush = {
            let mut buf = self.lock_buffer();
            buf.extend(samples.iter().cloned());
            self.enforce_limits(&mut buf);
            buf.len() >= BATCH_SIZE
        };
        if should_flush {
            self.flush().await?;
        }
        Ok(())
    }
}

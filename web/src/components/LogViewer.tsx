import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { api } from '../api/client';
import type { LogUnit } from '../api/types';
import { t } from '../i18n';

const MAX_LINES = 2000;
const POLL_MS = 2000;

function levelClass(line: string): string {
  if (/\b(ERROR|FATAL|panic)\b/i.test(line)) return 'log-err';
  if (/\bWARN(ING)?\b/i.test(line)) return 'log-warn';
  return '';
}

export function LogViewer({ unit }: { unit: LogUnit }) {
  const [lines, setLines] = useState<string[]>([]);
  const [loaded, setLoaded] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [stick, setStick] = useState(true);
  const boxRef = useRef<HTMLDivElement>(null);
  const stickRef = useRef(true);

  useEffect(() => {
    setLines([]);
    setLoaded(false);
    setError(null);
    let cancelled = false;
    let cursor: string | null = null;
    let timer: number | undefined;
    let inflight = false;

    const schedule = () => {
      if (cancelled) return;
      window.clearTimeout(timer);
      timer = window.setTimeout(poll, POLL_MS);
    };

    async function poll() {
      if (cancelled || inflight) return;
      if (document.hidden) return; // 不可见时暂停；visibilitychange 会恢复
      inflight = true;
      try {
        const page = await api.logs(unit, cursor);
        if (cancelled) return;
        setError(null);
        setLoaded(true);
        if (page.cursor !== null) cursor = page.cursor;
        if (page.lines.length > 0) {
          setLines((prev) => {
            const next = prev.concat(page.lines);
            return next.length > MAX_LINES ? next.slice(next.length - MAX_LINES) : next;
          });
        }
      } catch (e) {
        if (cancelled) return;
        setError(e instanceof Error ? e.message : t('Failed to read logs', '读取日志失败'));
      } finally {
        inflight = false;
        schedule();
      }
    }

    const onVisible = () => {
      if (!document.hidden && !inflight) {
        window.clearTimeout(timer);
        void poll();
      }
    };
    document.addEventListener('visibilitychange', onVisible);
    void poll();
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
      document.removeEventListener('visibilitychange', onVisible);
    };
  }, [unit]);

  useLayoutEffect(() => {
    const el = boxRef.current;
    if (el && stickRef.current) el.scrollTop = el.scrollHeight;
  }, [lines]);

  const onScroll = useCallback(() => {
    const el = boxRef.current;
    if (!el) return;
    const atBottom = el.scrollHeight - el.scrollTop - el.clientHeight < 24;
    stickRef.current = atBottom;
    setStick(atBottom);
  }, []);

  function jumpBottom() {
    const el = boxRef.current;
    if (el) el.scrollTop = el.scrollHeight;
    stickRef.current = true;
    setStick(true);
  }

  return (
    <div className="logview">
      <div className="logview-bar small">
        <span className={`conn ${error ? 'conn-retry' : loaded ? 'conn-live' : 'conn-connecting'}`}>
          <span aria-hidden="true">{error ? '!' : loaded ? '●' : '…'}</span>
          {error ? t('Read failed, retrying in 2s', '读取失败，2 秒后重试') : loaded ? t('Refreshes every 2s', '每 2 秒刷新') : t('Loading…', '加载中…')}
        </span>
        <span className="muted">{t(`${lines.length} lines (last ${MAX_LINES} kept)`, `${lines.length} 行（最多保留 ${MAX_LINES}）`)}</span>
        {!stick && (
          <button type="button" className="btn btn-sm" onClick={jumpBottom}>
            {t('Auto-scroll paused · Jump to bottom', '已暂停自动滚动 · 回到底部')}
          </button>
        )}
      </div>
      {error && (
        <div className="log-error" role="alert">
          <span aria-hidden="true">✗ </span>
          {error}
        </div>
      )}
      <div ref={boxRef} className="logbox mono" onScroll={onScroll} role="log" aria-label={t(`${unit} logs`, `${unit} 日志`)} tabIndex={0}>
        {lines.length === 0 && <div className="log-empty">{loaded ? t('No logs yet', '暂无日志') : t('Waiting for logs…', '等待日志…')}</div>}
        {lines.map((l, i) => (
          <div key={i} className={`log-line ${levelClass(l)}`}>{l}</div>
        ))}
      </div>
    </div>
  );
}

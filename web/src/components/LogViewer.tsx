import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { api } from '../api/client';
import type { LogUnit } from '../api/types';
import { ArrowDownToLine } from 'lucide-react';
import { t } from '../i18n';
import { cn } from '../lib/cn';
import { Dot } from './ui/badge';
import { Button } from './ui/button';

const MAX_LINES = 2000;
const POLL_MS = 2000;

function levelClass(line: string): string {
  if (/\b(ERROR|FATAL|panic)\b/i.test(line)) return 'text-bad';
  if (/\bWARN(ING)?\b/i.test(line)) return 'text-warn';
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

  const conn = error ? 'text-warn' : loaded ? 'text-ok' : 'text-info';
  return (
    <div className="overflow-hidden rounded-xl border border-line bg-log-bg shadow-card">
      <div className="flex min-h-11 flex-wrap items-center gap-x-4 gap-y-1 border-b border-line bg-surface px-3 py-2 text-[12.5px]">
        <span className={cn('inline-flex items-center gap-1.5 font-semibold', conn)}>
          <Dot tone={error ? 'warn' : loaded ? 'ok' : 'info'} pulse={!error && loaded} />
          {error ? t('Read failed, retrying in 2s', '读取失败，2 秒后重试') : loaded ? t('Refreshes every 2s', '每 2 秒刷新') : t('Loading…', '加载中…')}
        </span>
        <span className="text-fg-2">{t(`${lines.length} lines (last ${MAX_LINES} kept)`, `${lines.length} 行（最多保留 ${MAX_LINES}）`)}</span>
        {!stick && (
          <Button size="sm" className="ml-auto" onClick={jumpBottom}>
            <ArrowDownToLine aria-hidden="true" />
            {t('Auto-scroll paused · Jump to bottom', '已暂停自动滚动 · 回到底部')}
          </Button>
        )}
      </div>
      {error && (
        <div className="border-b border-line bg-bad/8 px-3 py-1.5 text-[12.5px] text-bad" role="alert">
          {error}
        </div>
      )}
      <div
        ref={boxRef}
        className="h-[440px] max-h-[60vh] overflow-auto px-3 py-2 font-mono text-xs leading-[1.6] text-log-fg"
        onScroll={onScroll}
        role="log"
        aria-label={t(`${unit} logs`, `${unit} 日志`)}
        tabIndex={0}
      >
        {lines.length === 0 && <div className="text-dim">{loaded ? t('No logs yet', '暂无日志') : t('Waiting for logs…', '等待日志…')}</div>}
        {lines.map((l, i) => (
          <div key={i} className={cn('break-words whitespace-pre-wrap [overflow-wrap:anywhere]', levelClass(l))}>{l}</div>
        ))}
      </div>
    </div>
  );
}

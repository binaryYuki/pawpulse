import { useState } from 'react';
import type { Dashboard, TargetStatus } from '../../api/types';
import { t } from '../../i18n';
import { cn } from '../../lib/cn';
import { STATUS_ORDER, splitService, statusMeta } from './status';

interface Span {
  start: number;
  end: number;
  status: TargetStatus;
}

/**
 * 把采样段换成画在轴上的区间：一段一直延续到下一段开始；
 * 采样中断过（面板被挂起）的地方留空，不假装连续。
 */
function spans(segments: Dashboard['timeline']['series'][number]['segments'], tl: Dashboard['timeline']): Span[] {
  const origin = tl.now - tl.window_secs;
  const maxGap = tl.step_secs * 3;
  return segments
    .map((seg, i) => {
      const next = segments[i + 1]?.from ?? tl.now;
      const end = next - seg.to > maxGap ? seg.to + tl.step_secs : next;
      const start = Math.max(seg.from, origin);
      // 刚采到的一段首尾是同一秒：至少画一个采样周期宽，不让它消失。
      return { start, end: Math.max(Math.min(end, tl.now), start + tl.step_secs), status: seg.status };
    })
    .filter((s) => s.end > origin);
}

function clock(unix: number): string {
  return new Date(unix * 1000).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
}

const GRID = 'grid grid-cols-[minmax(0,7rem)_minmax(0,1fr)] items-center gap-x-3 sm:grid-cols-[minmax(0,11rem)_minmax(0,1fr)_7rem]';

/**
 * 状态时间线：每个纳管服务一条，横轴是最近一小时。
 * 指针移到图上（或聚焦后按左右方向键）会出现一条竖线，右侧一列随之显示那一刻各服务的状态。
 */
export function Timeline({ timeline: tl, services }: { timeline: Dashboard['timeline']; services: string[] }) {
  // 游标位置：0（窗口最左）到 1（此刻）。null 表示没有在查看，右侧一列显示当前状态。
  const [cursor, setCursor] = useState<number | null>(null);
  const metas = statusMeta();
  const origin = tl.now - tl.window_secs;
  const rows = services.map((service) => ({
    service,
    spans: spans(tl.series.find((s) => s.service === service)?.segments ?? [], tl),
  }));
  const present = STATUS_ORDER.filter((s) => rows.some((r) => r.spans.some((sp) => sp.status === s)));
  const at = cursor === null ? null : origin + cursor * tl.window_secs;
  const minute = 60 / tl.window_secs;

  const track = {
    onPointerMove: (e: React.PointerEvent<HTMLDivElement>) => {
      const box = e.currentTarget.getBoundingClientRect();
      setCursor(Math.min(1, Math.max(0, (e.clientX - box.left) / box.width)));
    },
    onPointerLeave: () => setCursor(null),
  };

  if (rows.every((r) => r.spans.length === 0)) {
    return (
      <p className="rounded-lg border border-dashed border-line-2 px-4 py-6 text-center text-fg-2">
        {t('Collecting status history. The first sample appears within 15 seconds.', '正在收集状态历史，15 秒内会出现第一个采样点。')}
      </p>
    );
  }

  return (
    <div
      className="flex flex-col gap-2 rounded-lg"
      role="group"
      tabIndex={0}
      aria-label={t('Status timeline. Use the left and right arrow keys to inspect a point in time.', '状态时间线。按左右方向键查看某一时刻。')}
      onKeyDown={(e) => {
        if (e.key === 'ArrowLeft' || e.key === 'ArrowRight') {
          e.preventDefault();
          const step = e.key === 'ArrowLeft' ? -minute : minute;
          setCursor((c) => Math.min(1, Math.max(0, (c ?? 1) + step)));
        } else if (e.key === 'Escape') {
          setCursor(null);
        }
      }}
      onBlur={() => setCursor(null)}
    >
      <ul className="flex flex-col gap-2">
        {rows.map((row) => {
          // "当前"只认还在延续的最后一段：采样停了一阵之后显示"无数据"，而不是很久以前的状态。
          const last = row.spans[row.spans.length - 1];
          const live = last && last.end >= tl.now - tl.step_secs * 3 ? last : undefined;
          const shown = at === null || cursor === 1 ? live : row.spans.find((s) => at >= s.start && at < s.end);
          const meta = shown ? metas[shown.status] : null;
          const changes = Math.max(0, row.spans.length - 1);
          const { namespace, name } = splitService(row.service);
          return (
            <li key={row.service} className={GRID}>
              <span className="truncate font-mono text-[12.5px]" title={row.service}>
                <span className="text-dim">{namespace}/</span>
                {name}
              </span>
              <div
                className="relative h-3 cursor-crosshair rounded-full bg-surface-2"
                role="img"
                aria-label={t(
                  `${row.service}: ${row.spans.length ? metas[row.spans[row.spans.length - 1]!.status].label : 'no data'} now, ${changes} status changes in the window`,
                  `${row.service}：当前${row.spans.length ? metas[row.spans[row.spans.length - 1]!.status].label : '无数据'}，窗口内状态变化 ${changes} 次`,
                )}
                {...track}
              >
                {row.spans.map((s, i) => {
                  const left = ((s.start - origin) / tl.window_secs) * 100;
                  const width = ((s.end - s.start) / tl.window_secs) * 100;
                  return (
                    <span
                      key={i}
                      className={cn('absolute inset-y-0 min-w-[3px] rounded-full', metas[s.status].bg)}
                      // 相邻两段之间留 2px 底色，不靠描边分隔。
                      style={{ left: `${left}%`, width: `calc(${width}% - 2px)` }}
                    />
                  );
                })}
                {cursor !== null && <span className="pointer-events-none absolute -inset-y-1 w-px bg-fg" style={{ left: `${cursor * 100}%` }} aria-hidden="true" />}
              </div>
              <span className={cn('hidden items-center gap-1.5 truncate text-[12.5px] sm:inline-flex', meta ? 'text-fg-2' : 'text-dim')}>
                {meta ? (
                  <>
                    <meta.Icon className={cn('size-3.5 shrink-0', meta.text)} aria-hidden="true" />
                    {meta.label}
                  </>
                ) : (
                  t('No data', '无数据')
                )}
              </span>
            </li>
          );
        })}
      </ul>

      <div className={cn(GRID, 'text-xs text-dim')}>
        <span />
        <div className="relative h-4">
          {cursor === null ? (
            <div className="flex justify-between font-mono tabular-nums" aria-hidden="true">
              {[0, 0.25, 0.5, 0.75].map((f) => <span key={f}>{clock(origin + f * tl.window_secs)}</span>)}
              <span>{t('now', '现在')}</span>
            </div>
          ) : (
            <span
              className="absolute top-0 -translate-x-1/2 rounded bg-surface-2 px-1.5 font-mono whitespace-nowrap text-fg tabular-nums"
              style={{ left: `clamp(1.5rem, ${cursor * 100}%, calc(100% - 1.5rem))` }}
              aria-hidden="true"
            >
              {clock(at!)}
            </span>
          )}
        </div>
        <span className="hidden sm:block">{cursor === null ? t('Current', '当前') : t('At cursor', '游标处')}</span>
      </div>

      {/* 给读屏的游标读数。这个区域始终挂载着：读屏只播报已存在的 live 区域里的变化。 */}
      <div className="sr-only" aria-live="polite">
        {at !== null &&
          `${clock(at)}: ${rows
            .map((r) => {
              const s = r.spans.find((sp) => at >= sp.start && at < sp.end);
              return `${r.service} ${s ? metas[s.status].label : t('no data', '无数据')}`;
            })
            .join(', ')}`}
      </div>

      <div className="flex flex-wrap items-center gap-x-4 gap-y-1 border-t border-line pt-2.5 text-xs text-dim">
        {present.map((s) => (
          <span key={s} className="inline-flex items-center gap-1.5" title={metas[s].hint}>
            <span className={cn('inline-block h-2 w-3.5 rounded-full', metas[s].bg)} aria-hidden="true" />
            {metas[s].label}
          </span>
        ))}
      </div>
    </div>
  );
}

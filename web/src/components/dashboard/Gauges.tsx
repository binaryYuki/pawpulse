import { cn } from '../../lib/cn';

export interface RingSegment {
  key: string;
  value: number;
  /** 描边颜色的类名，例如 stroke-ok。 */
  stroke: string;
  label: string;
}

const R = 42;
const CIRC = 2 * Math.PI * R;
/** 相邻两段之间留的空隙（沿圆周的长度），露出底色，不靠描边分隔。 */
const GAP = 3;

/**
 * 环形占比：中间是总数，一圈按各段的份额着色。下方由调用方放文字明细，
 * 所以读数不依赖颜色；整体对读屏是一张带说明的图。
 */
export function Ring({ total, segments, caption, children }: { total: number | null; segments: RingSegment[]; caption: string; children?: React.ReactNode }) {
  const shown = segments.filter((s) => s.value > 0);
  const sum = shown.reduce((n, s) => n + s.value, 0);
  const gap = shown.length > 1 ? GAP : 0;
  let offset = 0;
  const arcs = shown.map((s) => {
    const length = (s.value / sum) * CIRC;
    const arc = { ...s, dash: Math.max(length - gap, 1), offset };
    offset += length;
    return arc;
  });
  const summary = total === null ? caption : `${caption}: ${total}${shown.length ? ` (${shown.map((s) => `${s.label} ${s.value}`).join(', ')})` : ''}`;
  return (
    <div className="flex min-w-0 flex-col items-center gap-2 text-center">
      <div className="relative size-[104px]" role="img" aria-label={summary}>
        <svg viewBox="0 0 100 100" className="size-full -rotate-90" aria-hidden="true">
          <circle cx="50" cy="50" r={R} fill="none" strokeWidth="9" className="stroke-surface-2" />
          {arcs.map((a) => (
            <circle
              key={a.key}
              cx="50"
              cy="50"
              r={R}
              fill="none"
              strokeWidth="9"
              strokeDasharray={`${a.dash} ${CIRC - a.dash}`}
              strokeDashoffset={-a.offset}
              className={cn('transition-[stroke-dasharray,stroke-dashoffset] duration-500', a.stroke)}
            >
              <title>{`${a.label}: ${a.value}`}</title>
            </circle>
          ))}
        </svg>
        <span className="absolute inset-0 grid place-items-center text-[26px] leading-none font-semibold tracking-tight tabular-nums">
          {total ?? <span className="text-dim">—</span>}
        </span>
      </div>
      <div className="text-[13px] font-medium">{caption}</div>
      <div className="flex min-h-5 flex-wrap items-center justify-center gap-x-3 gap-y-0.5 text-[12.5px] text-fg-2">{children}</div>
    </div>
  );
}

/** 用量条：填充色随水位变化（常态 → 偏高 → 危险），阈值旁边始终有百分比数字。 */
export function Meter({ label, detail, percent, compact }: { label: string; detail?: string; percent: number | null; compact?: boolean }) {
  const known = percent !== null && Number.isFinite(percent);
  const value = known ? Math.max(0, percent) : 0;
  const fill = value >= 90 ? 'bg-bad' : value >= 70 ? 'bg-warn' : 'bg-info';
  return (
    <div className="min-w-0">
      <div className="flex items-baseline justify-between gap-2 text-[12.5px]">
        <span className="min-w-0 truncate text-fg-2">
          {label}
          {detail && <span className="text-dim"> · {detail}</span>}
        </span>
        <span className="font-mono tabular-nums">{known ? `${Math.round(value)}%` : '—'}</span>
      </div>
      <div
        className={cn('mt-1 overflow-hidden rounded-full bg-surface-2', compact ? 'h-1' : 'h-1.5')}
        role="meter"
        aria-label={label}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={known ? Math.min(100, Math.round(value)) : undefined}
        aria-valuetext={known ? `${Math.round(value)}%${detail ? `, ${detail}` : ''}` : undefined}
      >
        <div className={cn('h-full rounded-full transition-[width] duration-500', fill)} style={{ width: `${Math.min(100, value)}%` }} />
      </div>
    </div>
  );
}

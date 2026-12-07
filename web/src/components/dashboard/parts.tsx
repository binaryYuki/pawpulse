import type { LucideIcon } from 'lucide-react';

/** 顶部告警条里一条的样式；颜色由调用方补。 */
export const CHIP = 'inline-flex items-center gap-1.5 rounded-lg border px-2.5 py-1 text-[13px] font-medium no-underline hover:no-underline [&_svg]:size-4 [&_svg]:shrink-0';

/** 数量条里的一项：图标、数字、名称，可带一句补充。n 为 null 表示没能取到（不是 0）。 */
export function Count({ Icon, n, label, sub }: { Icon: LucideIcon; n: number | null; label: string; sub?: string }) {
  return (
    <div className="flex items-baseline gap-1.5 whitespace-nowrap">
      <Icon className="size-4 self-center text-dim" aria-hidden="true" />
      <span className="text-[15px] font-semibold tabular-nums">{n ?? <span className="text-dim">—</span>}</span>
      <span className="text-fg-2">{label}</span>
      {sub && n !== null && <span className="text-[12.5px] text-dim">({sub})</span>}
    </div>
  );
}

/** 字节 → GiB 的数字部分。 */
export function gib(bytes: number): string {
  const v = bytes / 1024 ** 3;
  return v >= 100 ? v.toFixed(0) : v.toFixed(1);
}

/** 毫核 → 核的数字部分。 */
export function cores(millis: number): string {
  const v = millis / 1000;
  return v >= 100 ? v.toFixed(0) : v.toFixed(1);
}

/** 秒数 → 6d / 3h / 12m 这样的短写。 */
export function shortAge(secs: number): string {
  if (secs >= 86400) return `${Math.floor(secs / 86400)}d`;
  if (secs >= 3600) return `${Math.floor(secs / 3600)}h`;
  if (secs >= 60) return `${Math.floor(secs / 60)}m`;
  return `${Math.max(0, Math.floor(secs))}s`;
}

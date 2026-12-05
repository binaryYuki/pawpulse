import { cva } from 'class-variance-authority';
import { cn } from '../../lib/cn';

export type Tone = 'ok' | 'warn' | 'bad' | 'info' | 'dim';

const badgeVariants = cva(
  'inline-flex items-center gap-1.5 border font-semibold whitespace-nowrap [&_svg]:shrink-0',
  {
    variants: {
      tone: {
        ok: 'border-ok/35 bg-ok/12 text-ok',
        warn: 'border-warn/35 bg-warn/12 text-warn',
        bad: 'border-bad/35 bg-bad/12 text-bad',
        info: 'border-info/35 bg-info/12 text-info',
        dim: 'border-line-2 bg-transparent text-dim',
      },
      size: {
        default: 'rounded-full px-2.5 py-0.5 text-[12.5px] [&_svg]:size-3.5',
        sm: 'rounded-md px-1.5 py-px text-xs font-medium [&_svg]:size-3',
      },
    },
    defaultVariants: { size: 'default' },
  },
);

export function Badge({
  tone,
  size,
  className,
  ...props
}: React.ComponentProps<'span'> & { tone: Tone; size?: 'default' | 'sm' }) {
  return <span className={cn(badgeVariants({ tone, size }), className)} {...props} />;
}

/** 状态圆点；运行中的状态带一圈呼吸光。 */
export function Dot({ tone, pulse }: { tone: Tone; pulse?: boolean }) {
  const color = { ok: 'bg-ok', warn: 'bg-warn', bad: 'bg-bad', info: 'bg-info', dim: 'bg-dim' }[tone];
  return (
    <span className="relative inline-flex size-2" aria-hidden="true">
      {pulse && <span className={cn('absolute inline-flex size-full animate-ping rounded-full opacity-60', color)} />}
      <span className={cn('relative inline-flex size-2 rounded-full', color)} />
    </span>
  );
}

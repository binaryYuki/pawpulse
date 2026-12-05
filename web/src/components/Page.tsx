import { CircleAlert, CircleCheck, Info, LoaderCircle, TriangleAlert } from 'lucide-react';
import { ApiError } from '../api/client';
import { t } from '../i18n';
import { cn } from '../lib/cn';
import { Button } from './ui/button';

export function PageHead({ title, desc, actions, actionsClassName }: { title: string; desc?: React.ReactNode; actions?: React.ReactNode; actionsClassName?: string }) {
  return (
    <div className="flex flex-wrap items-start justify-between gap-3">
      <div className="min-w-0">
        <h1 className="text-[22px] font-semibold tracking-tight">{title}</h1>
        {desc && <p className="mt-0.5 max-w-[68ch] text-fg-2">{desc}</p>}
      </div>
      {actions && <div className={cn('flex min-h-9 items-center gap-2', actionsClassName)}>{actions}</div>}
    </div>
  );
}

export function Spinner({ className }: { className?: string }) {
  return <LoaderCircle className={cn('size-4 animate-spin text-pink', className)} aria-hidden="true" />;
}

export function Loading({ text }: { text?: string }) {
  return (
    <div className="flex items-center gap-2.5 py-3 text-fg-2" role="status">
      <Spinner />
      {text ?? t('Loading…', '加载中…')}
    </div>
  );
}

type NoticeTone = 'ok' | 'warn' | 'bad' | 'info';

const NOTICE: Record<NoticeTone, { cls: string; Icon: typeof Info }> = {
  ok: { cls: 'border-ok/30 bg-ok/8 text-ok', Icon: CircleCheck },
  warn: { cls: 'border-warn/30 bg-warn/8 text-warn', Icon: TriangleAlert },
  bad: { cls: 'border-bad/30 bg-bad/8 text-bad', Icon: CircleAlert },
  info: { cls: 'border-info/30 bg-info/8 text-info', Icon: Info },
};

export function Notice({ tone, children, action }: { tone: NoticeTone; children: React.ReactNode; action?: React.ReactNode }) {
  const { cls, Icon } = NOTICE[tone];
  return (
    <div className={cn('flex items-start gap-2.5 rounded-xl border px-3.5 py-2.5 text-[13.5px] [&_a]:font-semibold [&_a]:text-inherit [&_a]:underline', cls)} role={tone === 'bad' ? 'alert' : 'status'}>
      <Icon className="mt-[3px] size-4 shrink-0" aria-hidden="true" />
      <span className="min-w-0 flex-1 [overflow-wrap:anywhere]">{children}</span>
      {action}
    </div>
  );
}

export function ErrorBox({ error, onRetry }: { error: unknown; onRetry?: () => void }) {
  const msg = error instanceof ApiError || error instanceof Error ? error.message : t('Request failed', '请求失败');
  return (
    <Notice tone="bad" action={onRetry && <Button size="sm" className="text-fg" onClick={onRetry}>{t('Retry', '重试')}</Button>}>
      {msg}
    </Notice>
  );
}

/** 空状态：虚线框里居中的一句话。 */
export function Empty({ children }: { children: React.ReactNode }) {
  return <div className="rounded-xl border border-dashed border-line-2 px-4 py-8 text-center text-fg-2">{children}</div>;
}

export function KVList({ children, className }: { children: React.ReactNode; className?: string }) {
  return <dl className={cn('grid gap-1.5', className)}>{children}</dl>;
}

export function KV({ k, children }: { k: string; children: React.ReactNode }) {
  return (
    <div className="grid grid-cols-[112px_minmax(0,1fr)] items-baseline gap-3">
      <dt className="text-[12.5px] text-dim">{k}</dt>
      <dd className="min-w-0">{children}</dd>
    </div>
  );
}

/** 等宽文本；放不下时长路径、地址可在词内折行（不影响表格列的最小宽度）。 */
export function Mono({ className, ...props }: React.ComponentProps<'span'>) {
  return <span className={cn('font-mono text-[0.93em] break-words', className)} {...props} />;
}

export function Dash() {
  return <span className="text-dim" aria-label={t('None', '无')}>—</span>;
}

import { CircleAlert, CircleCheck, Info, X } from 'lucide-react';
import { t } from '../i18n';
import { cn } from '../lib/cn';
import { dismissToast, useToasts, type ToastTone } from '../store';

const TONE: Record<ToastTone, { Icon: typeof Info; icon: string; border: string }> = {
  error: { Icon: CircleAlert, icon: 'text-bad', border: 'border-bad/50' },
  success: { Icon: CircleCheck, icon: 'text-ok', border: 'border-ok/45' },
  info: { Icon: Info, icon: 'text-info', border: 'border-line-2' },
};

export function Toasts() {
  const toasts = useToasts();
  return (
    <div
      className="pointer-events-none fixed inset-x-3 bottom-3 z-[100] mx-auto grid max-w-[420px] gap-2 sm:right-4 sm:bottom-4 sm:left-auto sm:mx-0 sm:w-[420px]"
      role="region"
      aria-label={t('Notifications', '通知')}
    >
      {toasts.map((toast) => {
        const { Icon, icon, border } = TONE[toast.tone];
        return (
          <div
            key={toast.id}
            className={cn('pointer-events-auto flex animate-toast-in items-start gap-2.5 rounded-xl border bg-surface py-2.5 pr-2 pl-3.5 shadow-pop', border)}
            role={toast.tone === 'error' ? 'alert' : 'status'}
          >
            <Icon className={cn('mt-[3px] size-4 shrink-0', icon)} aria-hidden="true" />
            <span className="min-w-0 flex-1 [overflow-wrap:anywhere]">{toast.text}</span>
            <button
              type="button"
              className="inline-flex size-6 shrink-0 items-center justify-center rounded-md text-dim hover:bg-surface-2 hover:text-fg"
              onClick={() => dismissToast(toast.id)}
              aria-label={t('Dismiss notification', '关闭通知')}
            >
              <X className="size-4" aria-hidden="true" />
            </button>
          </div>
        );
      })}
    </div>
  );
}

import { t } from '../i18n';
import { dismissToast, useToasts } from '../store';

const ICON = { error: '✗', success: '✓', info: 'i' } as const;

export function Toasts() {
  const toasts = useToasts();
  return (
    <div className="toasts" role="region" aria-label={t('Notifications', '通知')}>
      {toasts.map((toast) => (
        <div
          key={toast.id}
          className={`toast toast-${toast.tone}`}
          role={toast.tone === 'error' ? 'alert' : 'status'}
        >
          <span className="toast-icon" aria-hidden="true">{ICON[toast.tone]}</span>
          <span className="toast-text">{toast.text}</span>
          <button type="button" className="toast-close" onClick={() => dismissToast(toast.id)} aria-label={t('Dismiss notification', '关闭通知')}>
            ×
          </button>
        </div>
      ))}
    </div>
  );
}

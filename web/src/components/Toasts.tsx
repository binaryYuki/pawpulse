import { dismissToast, useToasts } from '../store';

const ICON = { error: '✗', success: '✓', info: 'i' } as const;

export function Toasts() {
  const toasts = useToasts();
  return (
    <div className="toasts" role="region" aria-label="通知">
      {toasts.map((t) => (
        <div
          key={t.id}
          className={`toast toast-${t.tone}`}
          role={t.tone === 'error' ? 'alert' : 'status'}
        >
          <span className="toast-icon" aria-hidden="true">{ICON[t.tone]}</span>
          <span className="toast-text">{t.text}</span>
          <button type="button" className="toast-close" onClick={() => dismissToast(t.id)} aria-label="关闭通知">
            ×
          </button>
        </div>
      ))}
    </div>
  );
}

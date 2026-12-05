import { ApiError } from '../api/client';
import { t } from '../i18n';

export function PageHead({ title, desc, actions }: { title: string; desc?: React.ReactNode; actions?: React.ReactNode }) {
  return (
    <div className="page-head">
      <div>
        <h1>{title}</h1>
        {desc && <p className="muted">{desc}</p>}
      </div>
      {actions && <div className="page-actions">{actions}</div>}
    </div>
  );
}

export function Loading({ text }: { text?: string }) {
  return (
    <div className="loading" role="status">
      <span className="spinner" aria-hidden="true" />
      {text ?? t('Loading…', '加载中…')}
    </div>
  );
}

export function ErrorBox({ error, onRetry }: { error: unknown; onRetry?: () => void }) {
  const msg = error instanceof ApiError || error instanceof Error ? error.message : t('Request failed', '请求失败');
  return (
    <div className="notice notice-bad" role="alert">
      <span aria-hidden="true">✗</span>
      <span className="grow">{msg}</span>
      {onRetry && (
        <button type="button" className="btn btn-sm" onClick={onRetry}>
          {t('Retry', '重试')}
        </button>
      )}
    </div>
  );
}

export function Notice({ tone, icon, children }: { tone: 'ok' | 'warn' | 'bad' | 'info'; icon: string; children: React.ReactNode }) {
  return (
    <div className={`notice notice-${tone}`} role={tone === 'bad' ? 'alert' : 'status'}>
      <span aria-hidden="true">{icon}</span>
      <span className="grow">{children}</span>
    </div>
  );
}

export function KV({ k, children }: { k: string; children: React.ReactNode }) {
  return (
    <div className="kv">
      <dt>{k}</dt>
      <dd>{children}</dd>
    </div>
  );
}

export function Dash() {
  return <span className="dim" aria-label={t('None', '无')}>—</span>;
}

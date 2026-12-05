import { useEffect, useRef, useState } from 'react';
import { useMutation } from '@tanstack/react-query';
import { useNavigate } from '@tanstack/react-router';
import { api } from '../api/client';
import { Logo } from '../components/Logo';
import { LangSwitch } from '../components/LangSwitch';
import { t } from '../i18n';
import { markSessionOk } from '../router';

export function LoginPage() {
  const navigate = useNavigate();
  const [token, setToken] = useState('');
  const handled = useRef(false);

  const login = useMutation({
    mutationFn: (t: string) => api.login(t),
    onSuccess: () => {
      markSessionOk();
      void navigate({ to: '/', replace: true });
    },
  });

  useEffect(() => {
    if (handled.current) return;
    handled.current = true;
    const hash = window.location.hash.replace(/^#/, '');
    if (!hash) return;
    // 无论成败，立刻把 token 从地址栏抹掉。
    history.replaceState(null, '', window.location.pathname + window.location.search);
    let t = hash;
    try { t = decodeURIComponent(hash); } catch { /* 保持原样 */ }
    login.mutate(t);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  function submit(e: React.FormEvent) {
    e.preventDefault();
    const t = token.trim();
    if (t) login.mutate(t);
  }

  return (
    <main className="login">
      <div className="login-card">
        <div className="login-lang"><LangSwitch /></div>
        <Logo />
        <h1>{t('Sign in to the panel', '登录管理面板')}</h1>
        {login.isPending ? (
          <p className="loading" role="status"><span className="spinner" aria-hidden="true" />{t('Signing in…', '正在登录…')}</p>
        ) : (
          <form onSubmit={submit}>
            <label htmlFor="token">{t('One-time sign-in token', '一次性登录 token')}</label>
            <input
              id="token"
              type="password"
              autoComplete="off"
              spellCheck={false}
              className="mono"
              value={token}
              onChange={(e) => setToken(e.target.value)}
              placeholder={t('Paste token', '粘贴 token')}
              autoFocus
            />
            {login.isError && <p className="err small" role="alert"><span aria-hidden="true">✗ </span>{login.error.message}</p>}
            <button type="submit" className="btn btn-primary block" disabled={!token.trim()}>{t('Sign in', '登录')}</button>
          </form>
        )}
        <p className="hint small muted">
          {t('Run ', '在服务器上运行 ')}<code>sudo pawpulse tunnel token</code>{t(' on the server to generate a one-time sign-in link. Each link works once and expires after 10 minutes.', ' 生成一次性登录链接；每个链接只能用一次，10 分钟内有效。')}
        </p>
      </div>
    </main>
  );
}

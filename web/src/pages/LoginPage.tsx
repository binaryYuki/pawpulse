import { useEffect, useRef, useState } from 'react';
import { useMutation } from '@tanstack/react-query';
import { useNavigate } from '@tanstack/react-router';
import { api } from '../api/client';
import { Logo } from '../components/Logo';
import { LangSwitch } from '../components/LangSwitch';
import { CircleAlert, KeyRound } from 'lucide-react';
import { Spinner } from '../components/Page';
import { Button } from '../components/ui/button';
import { Input } from '../components/ui/form';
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
    <main className="grid min-h-dvh place-items-center p-4 sm:p-6">
      <div className="w-full max-w-[400px]">
        <div className="mb-3 flex justify-end">
          <LangSwitch />
        </div>
        <div className="relative overflow-hidden rounded-2xl border border-line bg-surface shadow-card">
          <div className="brand-gradient h-1" aria-hidden="true" />
          <div className="flex flex-col gap-5 px-6 pt-7 pb-6">
            <div className="flex flex-col items-center gap-3 text-center">
              <Logo />
              <h1 className="text-lg font-semibold tracking-tight">{t('Sign in to the panel', '登录管理面板')}</h1>
            </div>
            {login.isPending ? (
              <p className="flex items-center justify-center gap-2.5 py-4 text-fg-2" role="status">
                <Spinner />
                {t('Signing in…', '正在登录…')}
              </p>
            ) : (
              <form onSubmit={submit} className="grid gap-2.5">
                <label htmlFor="token" className="text-[13px] text-fg-2">{t('One-time sign-in token', '一次性登录 token')}</label>
                <div className="relative">
                  <KeyRound className="pointer-events-none absolute top-1/2 left-3 size-4 -translate-y-1/2 text-dim" aria-hidden="true" />
                  <Input
                    id="token"
                    type="password"
                    autoComplete="off"
                    spellCheck={false}
                    className="h-10 pl-9 font-mono"
                    value={token}
                    onChange={(e) => setToken(e.target.value)}
                    placeholder={t('Paste token', '粘贴 token')}
                    autoFocus
                  />
                </div>
                {login.isError && (
                  <p className="flex items-start gap-1.5 text-[12.5px] text-bad" role="alert">
                    <CircleAlert className="mt-0.5 size-3.5 shrink-0" aria-hidden="true" />
                    {login.error.message}
                  </p>
                )}
                <Button type="submit" variant="primary" className="mt-1 h-10 w-full" disabled={!token.trim()}>{t('Sign in', '登录')}</Button>
              </form>
            )}
            <p className="border-t border-line pt-4 text-[12.5px] leading-relaxed text-fg-2">
              {t('Run ', '在服务器上运行 ')}<code>sudo pawpulse tunnel token</code>{t(' on the server to generate a one-time sign-in link. Each link works once and expires after 10 minutes.', ' 生成一次性登录链接；每个链接只能用一次，10 分钟内有效。')}
            </p>
          </div>
        </div>
      </div>
    </main>
  );
}

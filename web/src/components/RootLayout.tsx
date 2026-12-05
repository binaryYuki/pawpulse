import { Outlet } from '@tanstack/react-router';
import { CloudOff } from 'lucide-react';
import { useTunnelClosed } from '../store';
import { t } from '../i18n';
import { Toasts } from './Toasts';
import { Logo } from './Logo';

export function RootLayout() {
  const closed = useTunnelClosed();
  return (
    <>
      <Toasts />
      {closed ? <TunnelClosed /> : <Outlet />}
    </>
  );
}

function TunnelClosed() {
  return (
    <main className="grid min-h-dvh place-items-center p-6">
      <div className="flex max-w-md flex-col items-center gap-3 text-center">
        <Logo />
        <span className="mt-4 inline-flex size-12 items-center justify-center rounded-full bg-surface-2 text-dim" aria-hidden="true">
          <CloudOff className="size-6" />
        </span>
        <h1 className="text-2xl font-semibold tracking-tight">{t('Tunnel closed', 'tunnel 已关闭')}</h1>
        <p className="text-fg-2">{t('This panel can no longer be reached from the internet, and all refreshing has stopped.', '这个面板已无法通过公网访问，所有刷新已停止。')}</p>
        <p className="text-fg-2">
          {t('To reopen it, run ', '如需重新打开，请在服务器上运行 ')}<code>sudo pawpulse tunnel on</code>{t(' on the server.', '。')}
        </p>
      </div>
    </main>
  );
}

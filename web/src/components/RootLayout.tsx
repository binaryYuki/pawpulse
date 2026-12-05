import { Outlet } from '@tanstack/react-router';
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
    <main className="closed">
      <Logo />
      <h1>{t('Tunnel closed', 'tunnel 已关闭')}</h1>
      <p>{t('This panel can no longer be reached from the internet, and all refreshing has stopped.', '这个面板已无法通过公网访问，所有刷新已停止。')}</p>
      <p>
        {t('To reopen it, run ', '如需重新打开，请在服务器上运行 ')}<code>sudo pawpulse tunnel on</code>{t(' on the server.', '。')}
      </p>
    </main>
  );
}

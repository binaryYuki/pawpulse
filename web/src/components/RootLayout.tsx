import { Outlet } from '@tanstack/react-router';
import { useTunnelClosed } from '../store';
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
      <h1>tunnel 已关闭</h1>
      <p>这个面板已无法通过公网访问，所有刷新已停止。</p>
      <p>
        如需重新打开，请在服务器上运行 <code>sudo pawpulse tunnel on</code>。
      </p>
    </main>
  );
}

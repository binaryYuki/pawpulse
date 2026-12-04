import { Link, Outlet } from '@tanstack/react-router';
import { useMutation } from '@tanstack/react-query';
import { api } from '../api/client';
import { resetToLogin } from '../router';
import { Logo } from './Logo';

const NAV = [
  { to: '/', label: '总览' },
  { to: '/services', label: '选择服务' },
  { to: '/heartbeats', label: '心跳 URL' },
  { to: '/check', label: '体检' },
  { to: '/daemon', label: '守护进程' },
  { to: '/tunnel', label: 'Tunnel' },
] as const;

export function Shell() {
  const logout = useMutation({
    mutationFn: api.logout,
    onSettled: () => resetToLogin(),
  });
  return (
    <div className="shell">
      <header className="topbar">
        <Link to="/" className="brand" aria-label="PawPulse 首页">
          <Logo />
        </Link>
        <nav className="nav" aria-label="主导航">
          {NAV.map((n) => (
            <Link key={n.to} to={n.to} className="nav-link" activeProps={{ 'aria-current': 'page' }} activeOptions={{ exact: n.to === '/' }}>
              {n.label}
            </Link>
          ))}
        </nav>
        <button type="button" className="btn btn-ghost logout" onClick={() => logout.mutate()} disabled={logout.isPending}>
          退出登录
        </button>
      </header>
      <main className="main" id="main">
        <Outlet />
      </main>
    </div>
  );
}

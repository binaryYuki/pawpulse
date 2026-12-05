import { Link, Outlet } from '@tanstack/react-router';
import { useMutation } from '@tanstack/react-query';
import { api } from '../api/client';
import { resetToLogin } from '../router';
import { Logo } from './Logo';
import { LangSwitch } from './LangSwitch';
import { t } from '../i18n';

const navItems = () => [
  { to: '/', label: t('Overview', '总览') },
  { to: '/services', label: t('Services', '选择服务') },
  { to: '/heartbeats', label: t('Heartbeat URLs', '心跳 URL') },
  { to: '/check', label: t('Preflight', '体检') },
  { to: '/daemon', label: t('Daemon', '守护进程') },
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
        <Link to="/" className="brand" aria-label={t('PawPulse home', 'PawPulse 首页')}>
          <Logo />
        </Link>
        <nav className="nav" aria-label={t('Main navigation', '主导航')}>
          {navItems().map((n) => (
            <Link key={n.to} to={n.to} className="nav-link" activeProps={{ 'aria-current': 'page' }} activeOptions={{ exact: n.to === '/' }}>
              {n.label}
            </Link>
          ))}
        </nav>
        <div className="topbar-right">
          <LangSwitch />
          <button type="button" className="btn btn-ghost logout" onClick={() => logout.mutate()} disabled={logout.isPending}>
            {t('Sign out', '退出登录')}
          </button>
        </div>
      </header>
      <main className="main" id="main">
        <Outlet />
      </main>
    </div>
  );
}

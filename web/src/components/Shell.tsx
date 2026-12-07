import { useEffect, useRef } from 'react';
import { Link, Outlet, useRouterState } from '@tanstack/react-router';
import { useMutation } from '@tanstack/react-query';
import { Activity, Cloud, HeartPulse, LayoutDashboard, ListChecks, LogOut, Server, Stethoscope } from 'lucide-react';
import { api } from '../api/client';
import { resetToLogin } from '../router';
import { Logo } from './Logo';
import { LangSwitch } from './LangSwitch';
import { Button } from './ui/button';
import { t } from '../i18n';
import { cn } from '../lib/cn';

const navItems = () => [
  { to: '/', label: t('Overview', '总览'), Icon: LayoutDashboard },
  { to: '/dashboard', label: t('Dashboard', '仪表盘'), Icon: Activity },
  { to: '/services', label: t('Services', '选择服务'), Icon: ListChecks },
  { to: '/heartbeats', label: t('Heartbeat URLs', '心跳 URL'), Icon: HeartPulse },
  { to: '/check', label: t('Preflight', '体检'), Icon: Stethoscope },
  { to: '/daemon', label: t('Daemon', '守护进程'), Icon: Server },
  { to: '/tunnel', label: 'Tunnel', Icon: Cloud },
] as const;

/** 桌面：左侧固定侧栏；窄屏：顶栏 + 可横向滚动的导航。两处导航同一时刻只显示一处。 */
export function Shell() {
  const logout = useMutation({
    mutationFn: api.logout,
    onSettled: () => resetToLogin(),
  });
  const items = navItems();
  // 窄屏的导航可以横向滚动：换页后把当前项滚进可视范围。
  const pathname = useRouterState({ select: (st) => st.location.pathname });
  const mobileNav = useRef<HTMLElement>(null);
  useEffect(() => {
    mobileNav.current?.querySelector('[aria-current="page"]')?.scrollIntoView({ block: 'nearest', inline: 'center' });
  }, [pathname]);
  const signOut = (
    <Button variant="ghost" onClick={() => logout.mutate()} disabled={logout.isPending}>
      <LogOut aria-hidden="true" />
      {t('Sign out', '退出登录')}
    </Button>
  );
  return (
    <div className="min-h-dvh lg:grid lg:grid-cols-[232px_minmax(0,1fr)]">
      <aside className="sticky top-0 hidden h-dvh flex-col gap-1 border-r border-line bg-sidebar p-3 lg:flex">
        <Link to="/" className="mb-3 inline-flex rounded-lg px-2 py-2 hover:no-underline" aria-label={t('PawPulse home', 'PawPulse 首页')}>
          <Logo />
        </Link>
        <nav className="flex flex-col gap-0.5" aria-label={t('Main navigation', '主导航')}>
          {items.map(({ to, label, Icon }) => (
            <Link
              key={to}
              to={to}
              activeOptions={{ exact: to === '/' }}
              activeProps={{ 'aria-current': 'page' }}
              className="group relative flex items-center gap-2.5 rounded-lg px-2.5 py-2 font-medium text-fg-2 transition-colors hover:bg-surface hover:text-fg hover:no-underline aria-[current=page]:bg-surface-2 aria-[current=page]:text-fg"
            >
              <span className="brand-gradient absolute top-2 bottom-2 left-0 hidden w-[3px] rounded-full group-aria-[current=page]:block" aria-hidden="true" />
              <Icon className="size-4 text-dim group-hover:text-fg-2 group-aria-[current=page]:text-pink" aria-hidden="true" />
              {label}
            </Link>
          ))}
        </nav>
        <div className="mt-auto flex flex-col items-start gap-2 border-t border-line pt-3">
          <LangSwitch />
          <div className="flex w-full items-center justify-between gap-2">
            {signOut}
            <span className="pr-1 font-mono text-xs text-dim">v{__APP_VERSION__}</span>
          </div>
        </div>
      </aside>

      <div className="min-w-0">
        <header className="sticky top-0 z-20 border-b border-line bg-bg/85 backdrop-blur-md lg:hidden">
          <div className="flex items-center justify-between gap-2 px-3 pt-2">
            <Link to="/" className="inline-flex rounded-lg px-1 py-1 hover:no-underline" aria-label={t('PawPulse home', 'PawPulse 首页')}>
              <Logo />
            </Link>
            <div className="flex items-center gap-1">
              <LangSwitch />
              <Button variant="ghost" size="icon" onClick={() => logout.mutate()} disabled={logout.isPending} aria-label={t('Sign out', '退出登录')}>
                <LogOut aria-hidden="true" />
              </Button>
            </div>
          </div>
          <nav ref={mobileNav} className="no-scrollbar flex gap-1 overflow-x-auto px-3 py-2" aria-label={t('Main navigation', '主导航')}>
            {items.map(({ to, label, Icon }) => (
              <Link
                key={to}
                to={to}
                activeOptions={{ exact: to === '/' }}
                activeProps={{ 'aria-current': 'page' }}
                className="group flex shrink-0 items-center gap-1.5 rounded-lg px-2.5 py-1.5 font-medium whitespace-nowrap text-fg-2 hover:no-underline aria-[current=page]:bg-surface-2 aria-[current=page]:text-fg"
              >
                <Icon className="size-4 text-dim group-aria-[current=page]:text-pink" aria-hidden="true" />
                {label}
              </Link>
            ))}
          </nav>
        </header>
        {/* 仪表盘是多栏布局，给它更宽的版心；其余页面是表单和表格，窄一些更好读。 */}
        <main className={cn('mx-auto flex flex-col gap-4 px-3 pt-4 pb-10 sm:px-6 sm:pt-6 lg:px-8 lg:pt-8', pathname.startsWith('/dashboard') ? 'max-w-[1480px]' : 'max-w-[1080px]')} id="main">
          <Outlet />
        </main>
      </div>
    </div>
  );
}

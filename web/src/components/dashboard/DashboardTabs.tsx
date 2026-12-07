import { Link } from '@tanstack/react-router';
import { Boxes, HeartPulse } from 'lucide-react';
import { t } from '../../i18n';

/** 仪表盘的两个视图。用路由而不是页内状态：刷新、分享链接都留在同一个视图。 */
export function DashboardTabs() {
  const tabs = [
    { to: '/dashboard', label: t('Monitored Services', '纳管服务'), Icon: HeartPulse, exact: true },
    { to: '/dashboard/cluster', label: t('Whole cluster', '整个集群'), Icon: Boxes, exact: false },
  ] as const;
  return (
    <nav aria-label={t('Dashboard views', '仪表盘视图')} className="inline-flex w-fit gap-1 rounded-lg border border-line bg-surface-2/60 p-1">
      {tabs.map(({ to, label, Icon, exact }) => (
        <Link
          key={to}
          to={to}
          activeOptions={{ exact }}
          activeProps={{ 'aria-current': 'page' }}
          className="inline-flex items-center gap-1.5 rounded-md px-3 py-1.5 text-[13px] font-medium text-fg-2 transition-colors hover:text-fg hover:no-underline aria-[current=page]:bg-surface aria-[current=page]:text-fg aria-[current=page]:shadow-card aria-[current=page]:ring-1 aria-[current=page]:ring-line-2"
        >
          <Icon className="size-4" aria-hidden="true" />
          {label}
        </Link>
      ))}
    </nav>
  );
}

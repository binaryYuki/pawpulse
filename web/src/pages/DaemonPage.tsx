import { useEffect, useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { CircleArrowUp, Play, RefreshCw, RotateCw, ScrollText, Server, Square } from 'lucide-react';
import { api } from '../api/client';
import type { DaemonAction, LogUnit } from '../api/types';
import { t } from '../i18n';
import { UnitBadge } from '../components/Badge';
import { ConfirmDialog } from '../components/ConfirmDialog';
import { LogViewer } from '../components/LogViewer';
import { Dash, ErrorBox, KV, KVList, Loading, Mono, Notice, PageHead, Spinner } from '../components/Page';
import { Badge } from '../components/ui/badge';
import { Button } from '../components/ui/button';
import { Card, CardHeader } from '../components/ui/card';
import { Segmented } from '../components/ui/form';
import { useOverview } from '../hooks';
import { pushToast } from '../store';

const actionDone = (): Record<DaemonAction, string> => ({
  start: t('Daemon started', '已启动守护进程'),
  stop: t('Daemon stopped', '已停止守护进程'),
  restart: t('Daemon restarted', '已重启守护进程'),
});

const logUnits = (): ReadonlyArray<{ value: LogUnit; label: string }> => [
  { value: 'daemon', label: t('Daemon', '守护进程') },
  { value: 'tunnel', label: 'Tunnel' },
  { value: 'panel', label: t('Panel', '面板') },
  { value: 'upgrade', label: t('Upgrade', '升级') },
];

export function DaemonPage() {
  const qc = useQueryClient();
  const q = useOverview();
  const [unit, setUnit] = useState<LogUnit>('daemon');
  const [confirm, setConfirm] = useState<DaemonAction | null>(null);

  const act = useMutation({
    mutationFn: (a: DaemonAction) => api.daemon(a),
    onSuccess: (_d, a) => {
      pushToast('success', actionDone()[a]);
      void qc.invalidateQueries({ queryKey: ['overview'] });
    },
    onSettled: () => setConfirm(null),
  });

  const d = q.data?.daemon;
  const state = d?.state;
  const installed = state !== undefined && state !== 'not_installed' && state !== 'unsupported';

  return (
    <>
      <PageHead title={t('Daemon', '守护进程')} desc={t('Manage the pawpulse daemon (systemd service) and watch live logs.', '管理 pawpulse 守护进程（systemd 服务）并查看实时日志。')} />
      {q.isPending && <Loading />}
      {q.isError && !q.data && <ErrorBox error={q.error} onRetry={() => void q.refetch()} />}
      <div className="grid items-start gap-4 md:grid-cols-2">
        {d && (
          <Card aria-labelledby="h-state">
            <CardHeader id="h-state" icon={<Server aria-hidden="true" />} title={t('Status', '状态')}>
              <UnitBadge state={d.state} />
            </CardHeader>
            <KVList>
              <KV k={t('Details', '详情')}>{d.detail ? <Mono>{d.detail}</Mono> : <Dash />}</KV>
              <KV k={t('Version', '版本')}><Mono>{q.data?.version}</Mono></KV>
            </KVList>
            {!installed && (
              <Notice tone="warn">
                {state === 'unsupported'
                  ? t('This system does not support managing the daemon with systemd.', '当前系统不支持用 systemd 管理守护进程。')
                  : t('The daemon is not installed as a system service, so it cannot be controlled here.', '守护进程尚未安装为系统服务，无法在这里控制。')}
              </Notice>
            )}
            <div className="mt-1 flex flex-wrap items-center gap-2">
              <Button disabled={!installed || act.isPending || state === 'active'} onClick={() => act.mutate('start')}>
                <Play aria-hidden="true" />
                {t('Start', '启动')}
              </Button>
              <Button disabled={!installed || act.isPending || state !== 'active'} onClick={() => setConfirm('stop')}>
                <Square aria-hidden="true" />
                {t('Stop', '停止')}
              </Button>
              <Button disabled={!installed || act.isPending} onClick={() => setConfirm('restart')}>
                <RotateCw aria-hidden="true" />
                {t('Restart', '重启')}
              </Button>
              {act.isPending && !confirm && (
                <span className="inline-flex items-center gap-1.5 text-[12.5px] text-fg-2" role="status">
                  <Spinner className="size-3.5" />
                  {t('Working…', '执行中…')}
                </span>
              )}
            </div>
          </Card>
        )}
        <UpgradeCard onShowLogs={() => setUnit('upgrade')} />
      </div>

      <section aria-labelledby="h-logs" className="mt-1 flex flex-col gap-2.5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h2 id="h-logs" className="flex items-center gap-2 text-[15px] font-semibold">
            <ScrollText className="size-4 text-dim" aria-hidden="true" />
            {t('Live logs', '实时日志')}
          </h2>
          <Segmented aria-label={t('Log source', '日志来源')} value={unit} onValueChange={setUnit} options={logUnits()} />
        </div>
        <LogViewer key={unit} unit={unit} />
      </section>

      <ConfirmDialog
        open={confirm !== null}
        title={confirm === 'stop' ? t('Stop the daemon', '停止守护进程') : t('Restart the daemon', '重启守护进程')}
        danger={confirm === 'stop'}
        confirmText={confirm === 'stop' ? t('Stop', '停止') : t('Restart', '重启')}
        busy={act.isPending}
        onConfirm={() => confirm && act.mutate(confirm)}
        onCancel={() => setConfirm(null)}
      >
        <p>
          {confirm === 'stop'
            ? t('Once stopped, Services on this node are no longer monitored and no heartbeats are sent to monitoring platforms, which may trigger alerts. Stop it?', '停止后将不再监控节点上的服务，也不会再向监控平台上报心跳，平台可能因此触发告警。确定停止吗？')
            : t('Heartbeats are briefly interrupted during the restart. Restart it?', '重启期间心跳会短暂中断。确定重启吗？')}
        </p>
      </ConfirmDialog>
    </>
  );
}

/**
 * 版本升级。升级由服务端在面板之外执行：下载并校验最新发布的二进制，替换后重启守护进程和面板。
 * 面板重启后需要重新登录；这里在升级期间每 3 秒查一次，版本号变了就提示成功。
 */
function UpgradeCard({ onShowLogs }: { onShowLogs: () => void }) {
  const qc = useQueryClient();
  const [confirm, setConfirm] = useState(false);
  // 发起升级时的版本：之后看到不同的版本号就是升级完成了。
  const [from, setFrom] = useState<string | null>(null);
  const q = useQuery({
    queryKey: ['upgrade'],
    queryFn: api.upgradeInfo,
    refetchInterval: from !== null ? 3000 : false,
    staleTime: 60_000,
  });
  const start = useMutation({
    mutationFn: api.upgrade,
    onSuccess: () => {
      setFrom(q.data?.current ?? '');
      pushToast('success', t('Upgrade started. The panel restarts automatically when it finishes.', '已开始升级，完成后面板会自动重启'));
    },
    onSettled: () => {
      setConfirm(false);
      void qc.invalidateQueries({ queryKey: ['upgrade'] });
    },
  });

  const u = q.data;
  const done = from !== null && u !== undefined && u.current !== from;
  const failed = from !== null && u?.state === 'failed';
  useEffect(() => {
    if (done) {
      pushToast('success', t(`Upgraded to v${u.current}`, `已升级到 v${u.current}`));
      setFrom(null);
      void qc.invalidateQueries({ queryKey: ['overview'] });
    } else if (failed) {
      setFrom(null);
    }
  }, [done, failed, u, qc]);

  const running = from !== null || u?.state === 'running';
  const upToDate = u !== undefined && !u.error && !u.available && !running && u.latest !== null;
  return (
    <Card aria-labelledby="h-upgrade">
      <CardHeader id="h-upgrade" icon={<CircleArrowUp aria-hidden="true" />} title={t('Version', '版本')}>
        {running ? (
          <Badge tone="info"><Spinner className="size-3.5 text-info" />{t('Upgrading…', '升级中…')}</Badge>
        ) : u?.available ? (
          <Badge tone="info">{t('Update available', '有新版本')}</Badge>
        ) : upToDate ? (
          <Badge tone="ok">{t('Up to date', '已是最新')}</Badge>
        ) : null}
      </CardHeader>
      <KVList>
        <KV k={t('Current', '当前')}><Mono>{u ? `v${u.current}` : '…'}</Mono></KV>
        <KV k={t('Latest release', '最新发布')}>
          {u?.latest ? <Mono>{u.latest}</Mono> : q.isPending ? <span className="text-dim">{t('Checking…', '查询中…')}</span> : <Dash />}
        </KV>
      </KVList>
      {u?.error && <Notice tone="warn">{u.error}</Notice>}
      {u?.state === 'failed' && !running && (
        <Notice tone="bad" action={<Button size="sm" className="text-fg" onClick={onShowLogs}>{t('View upgrade log', '查看升级日志')}</Button>}>
          {t('The last upgrade failed; the version did not change.', '上一次升级失败，版本没有变化。')}
        </Notice>
      )}
      <div className="mt-1 flex flex-wrap items-center gap-2">
        <Button variant="primary" disabled={!u?.available || running || start.isPending} onClick={() => setConfirm(true)}>
          <CircleArrowUp aria-hidden="true" />
          {running ? t('Upgrading…', '升级中…') : t('Upgrade', '升级版本')}
        </Button>
        <Button disabled={q.isFetching || running} onClick={() => void q.refetch()}>
          <RefreshCw className={q.isFetching && !running ? 'animate-spin' : undefined} aria-hidden="true" />
          {t('Check for updates', '检查更新')}
        </Button>
      </div>
      <ConfirmDialog
        open={confirm}
        title={t('Upgrade', '升级版本')}
        confirmText={t('Upgrade', '升级')}
        busy={start.isPending}
        onConfirm={() => start.mutate()}
        onCancel={() => setConfirm(false)}
      >
        <p>
          {t(`This downloads ${u?.latest ? u.latest : 'the latest version'} and verifies its SHA-256, replaces the current v${u?.current}, then restarts the daemon and the panel. Heartbeats are briefly interrupted during the restart and you will need to sign in again. Upgrade now?`, `将下载${u?.latest ? ` ${u.latest} ` : '最新版本'}并校验 SHA-256，替换当前的 v${u?.current}，然后重启守护进程和面板。 重启期间心跳会短暂中断，面板需要重新登录。确定升级吗？`)}
        </p>
      </ConfirmDialog>
    </Card>
  );
}

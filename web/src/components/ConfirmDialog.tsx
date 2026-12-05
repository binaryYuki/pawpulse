import { AlertDialog } from 'radix-ui';
import { TriangleAlert } from 'lucide-react';
import { t } from '../i18n';
import { Button } from './ui/button';

interface Props {
  open: boolean;
  title: string;
  danger?: boolean;
  confirmText: string;
  busy?: boolean;
  onConfirm: () => void;
  onCancel: () => void;
  children: React.ReactNode;
}

/** 确认对话框：焦点陷阱、Esc 关闭、默认聚焦"取消"。请求在途时不能关闭。 */
export function ConfirmDialog({ open, title, danger, confirmText, busy, onConfirm, onCancel, children }: Props) {
  return (
    <AlertDialog.Root open={open} onOpenChange={(o) => { if (!o && !busy) onCancel(); }}>
      <AlertDialog.Portal>
        <AlertDialog.Overlay className="fixed inset-0 z-40 animate-fade-in bg-overlay backdrop-blur-[2px]" />
        <AlertDialog.Content className="fixed top-1/2 left-1/2 z-50 w-[min(440px,calc(100vw-32px))] -translate-x-1/2 -translate-y-1/2 animate-fade-in rounded-2xl border border-line-2 bg-surface p-5 shadow-pop sm:p-6">
          <div className="flex items-start gap-3">
            {danger && (
              <span className="mt-0.5 inline-flex size-8 shrink-0 items-center justify-center rounded-full bg-bad/15 text-bad" aria-hidden="true">
                <TriangleAlert className="size-4" />
              </span>
            )}
            <div className="min-w-0">
              <AlertDialog.Title className="text-base font-semibold">{title}</AlertDialog.Title>
              <AlertDialog.Description asChild>
                <div className="mt-2 leading-relaxed text-fg-2 [&_strong]:text-bad">{children}</div>
              </AlertDialog.Description>
            </div>
          </div>
          <div className="mt-5 flex justify-end gap-2">
            <AlertDialog.Cancel asChild>
              <Button disabled={busy}>{t('Cancel', '取消')}</Button>
            </AlertDialog.Cancel>
            {/* 不用 AlertDialog.Action：它点了就关，这里要等请求结束再关。 */}
            <Button variant={danger ? 'danger' : 'primary'} onClick={onConfirm} disabled={busy}>
              {busy ? t('Working…', '处理中…') : confirmText}
            </Button>
          </div>
        </AlertDialog.Content>
      </AlertDialog.Portal>
    </AlertDialog.Root>
  );
}

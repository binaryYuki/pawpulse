import { useEffect, useRef } from 'react';
import { t } from '../i18n';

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

/** 基于原生 <dialog>：自带焦点陷阱与 Esc 关闭。 */
export function ConfirmDialog({ open, title, danger, confirmText, busy, onConfirm, onCancel, children }: Props) {
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const d = ref.current;
    if (!d) return;
    if (open && !d.open) d.showModal();
    if (!open && d.open) d.close();
  }, [open]);
  return (
    <dialog ref={ref} className="dialog" onCancel={(e) => { e.preventDefault(); onCancel(); }} aria-labelledby="dlg-title">
      <h2 id="dlg-title">{title}</h2>
      <div className="dialog-body">{children}</div>
      <div className="dialog-actions">
        <button type="button" className="btn" onClick={onCancel} autoFocus>{t('Cancel', '取消')}</button>
        <button type="button" className={`btn ${danger ? 'btn-danger' : 'btn-primary'}`} onClick={onConfirm} disabled={busy}>
          {busy ? t('Working…', '处理中…') : confirmText}
        </button>
      </div>
    </dialog>
  );
}

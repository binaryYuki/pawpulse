import { useSyncExternalStore } from 'react';

// ---- Toast ----
export type ToastTone = 'error' | 'success' | 'info';
export interface ToastItem {
  id: number;
  tone: ToastTone;
  text: string;
}

let toasts: ToastItem[] = [];
let nextId = 1;
const toastListeners = new Set<() => void>();
const timers = new Map<number, number>();

function emitToasts(): void {
  toasts = [...toasts];
  toastListeners.forEach((l) => l());
}

export function dismissToast(id: number): void {
  const t = timers.get(id);
  if (t !== undefined) window.clearTimeout(t);
  timers.delete(id);
  toasts = toasts.filter((x) => x.id !== id);
  emitToasts();
}

export function pushToast(tone: ToastTone, text: string): void {
  // 相同文案去重（轮询失败不会刷屏），并重置计时。
  const existing = toasts.find((x) => x.text === text && x.tone === tone);
  const id = existing?.id ?? nextId++;
  if (!existing) toasts = [...toasts, { id, tone, text }].slice(-4);
  const old = timers.get(id);
  if (old !== undefined) window.clearTimeout(old);
  timers.set(id, window.setTimeout(() => dismissToast(id), tone === 'error' ? 8000 : 5000));
  emitToasts();
}

export function useToasts(): ToastItem[] {
  return useSyncExternalStore(
    (cb) => {
      toastListeners.add(cb);
      return () => toastListeners.delete(cb);
    },
    () => toasts,
  );
}

// ---- tunnel 已关闭 ----
let tunnelClosed = false;
const closedListeners = new Set<() => void>();

export function markTunnelClosed(): void {
  tunnelClosed = true;
  closedListeners.forEach((l) => l());
}

export function useTunnelClosed(): boolean {
  return useSyncExternalStore(
    (cb) => {
      closedListeners.add(cb);
      return () => closedListeners.delete(cb);
    },
    () => tunnelClosed,
  );
}

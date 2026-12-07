import type {
  CheckReport,
  ClusterOverview,
  DaemonAction,
  Dashboard,
  Heartbeats,
  LogUnit,
  LogsPage,
  Overview,
  SaveTargetsBody,
  Services,
  SetHeartbeatBody,
  SetScaledToZeroBody,
  UpgradeInfo,
} from './types';
import { t } from '../i18n';

export class ApiError extends Error {
  readonly status: number;
  constructor(status: number, message: string) {
    super(message);
    this.name = 'ApiError';
    this.status = status;
  }
}

type UnauthorizedHandler = () => void;
let onUnauthorized: UnauthorizedHandler = () => {};

/** 由应用入口注册：任何 401 都会触发（清缓存并跳转登录）。 */
export function setUnauthorizedHandler(fn: UnauthorizedHandler): void {
  onUnauthorized = fn;
}

interface RequestOptions {
  method?: 'GET' | 'POST' | 'PUT';
  body?: unknown;
  /** 401 不触发全局跳转（登录请求本身、会话探测）。 */
  skip401?: boolean;
}

async function request<T>(path: string, opts: RequestOptions = {}): Promise<T> {
  const method = opts.method ?? 'GET';
  const headers: Record<string, string> = {};
  let body: string | undefined;
  if (method !== 'GET') {
    headers['X-PawPulse-CSRF'] = '1';
    headers['Content-Type'] = 'application/json';
    body = opts.body === undefined ? '{}' : JSON.stringify(opts.body);
  }
  let res: Response;
  try {
    res = await fetch(path, { method, headers, body, credentials: 'same-origin', cache: 'no-store' });
  } catch {
    throw new ApiError(0, t('Cannot reach the PawPulse service. Check your network and that the service is running.', '无法连接到 PawPulse 服务，请检查网络或服务是否在运行'));
  }
  if (res.status === 401 && !opts.skip401) {
    onUnauthorized();
    throw new ApiError(401, t('Your session has expired. Please sign in again.', '登录已失效，请重新登录'));
  }
  if (!res.ok) {
    let msg = t(`Request failed (HTTP ${res.status})`, `请求失败（HTTP ${res.status}）`);
    try {
      const data = (await res.json()) as { error?: unknown };
      if (typeof data.error === 'string' && data.error) msg = data.error;
    } catch {
      /* 非 JSON 响应体，沿用默认文案 */
    }
    throw new ApiError(res.status, msg);
  }
  if (res.status === 204) return undefined as T;
  const text = await res.text();
  return (text ? JSON.parse(text) : undefined) as T;
}

export const api = {
  login: (token: string) =>
    request<void>('/api/login', { method: 'POST', body: { token }, skip401: true }),
  logout: () => request<void>('/api/logout', { method: 'POST', skip401: true }),
  session: () => request<void>('/api/session', { skip401: true }),
  overview: () => request<Overview>('/api/overview'),
  dashboard: () => request<Dashboard>('/api/dashboard'),
  cluster: () => request<ClusterOverview>('/api/cluster'),
  services: () => request<Services>('/api/services'),
  saveTargets: (body: SaveTargetsBody) =>
    request<{ count: number }>('/api/targets', { method: 'PUT', body }),
  setScaledToZero: (body: SetScaledToZeroBody) =>
    request<void>('/api/targets/scaled-to-zero', { method: 'PUT', body }),
  heartbeats: () => request<Heartbeats>('/api/heartbeats'),
  setHeartbeat: (body: SetHeartbeatBody) =>
    request<void>('/api/heartbeats', { method: 'PUT', body }),
  check: () => request<CheckReport>('/api/check', { method: 'POST' }),
  daemon: (action: DaemonAction) => request<void>(`/api/daemon/${action}`, { method: 'POST' }),
  /** cursor 为 null：取最近 lines 行；否则只取游标之后的新行。 */
  logs: (unit: LogUnit, cursor: string | null, lines = 200) =>
    request<LogsPage>(
      cursor === null
        ? `/api/logs?unit=${unit}&lines=${lines}`
        : `/api/logs?unit=${unit}&after=${encodeURIComponent(cursor)}`,
    ),
  tunnelOff: () => request<void>('/api/tunnel/off', { method: 'POST' }),
  upgradeInfo: () => request<UpgradeInfo>('/api/upgrade'),
  upgrade: () => request<void>('/api/upgrade', { method: 'POST' }),
};

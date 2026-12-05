// 仅用于 `npm run dev:mock`：通过 vite configureServer 中间件返回假数据。
// 只有 mode=mock 时才会被动态导入，不会进入生产构建。
import type { IncomingMessage, ServerResponse } from 'node:http';
import type { Plugin } from 'vite';
import type { CheckReport, Heartbeats, Overview, Services, Sink, UnitState } from '../src/api/types';

const COOKIE = 'pp_mock_session=1';

const cluster = { state: 'synced', error: null } as const;

const services: Services['items'] = [
  { service: 'default/web', ports: [{ port: 80, target_port: 8080 }], pods: 3, workload: 'Deployment/web', probe: 'http :8080/healthz', missing_readiness_probe: false, selected: true },
  { service: 'default/api', ports: [{ port: 8000, target_port: 8000 }], pods: 2, workload: 'Deployment/api', probe: 'http :8000/ready', missing_readiness_probe: false, selected: true },
  { service: 'default/redis', ports: [{ port: 6379, target_port: 6379 }], pods: 1, workload: 'StatefulSet/redis', probe: 'tcp :6379', missing_readiness_probe: false, selected: true },
  { service: 'default/worker-metrics', ports: [{ port: 9090, target_port: 9090 }], pods: 2, workload: 'Deployment/worker', probe: null, missing_readiness_probe: true, selected: false },
  { service: 'monitoring/grafana', ports: [{ port: 80, target_port: 3000 }], pods: 1, workload: 'Deployment/grafana', probe: 'http :3000/api/health', missing_readiness_probe: false, selected: false },
  { service: 'monitoring/prometheus', ports: [{ port: 9090, target_port: 9090 }], pods: 1, workload: 'StatefulSet/prometheus', probe: 'http :9090/-/ready', missing_readiness_probe: false, selected: false },
  { service: 'kube-system/kube-dns', ports: [{ port: 53, target_port: 53 }, { port: 9153, target_port: 9153 }], pods: 2, workload: 'Deployment/coredns', probe: null, missing_readiness_probe: true, selected: false },
  { service: 'kube-system/metrics-server', ports: [{ port: 443, target_port: 10250 }], pods: 1, workload: 'Deployment/metrics-server', probe: 'https :10250/readyz', missing_readiness_probe: false, selected: false },
  { service: 'default/kubernetes', ports: [{ port: 443, target_port: 6443 }], pods: 0, workload: '-', probe: null, missing_readiness_probe: true, selected: false },
];

const state = {
  targets: new Set(services.filter((s) => s.selected).map((s) => s.service)),
  sinks: ['betterstack'] as Sink[],
  zeroDown: new Set<string>(),
  heartbeats: new Map<string, string>([
    ['default/web|betterstack', 'https://uptime.betterstack.com/api/v1/heartbeat/aB3dE5fGhJkLmN9pQrStUv'],
    ['default/api|betterstack', 'https://uptime.betterstack.com/api/v1/heartbeat/zY8xW7vUtSrQpOnMlKjIhG'],
    ['old/legacy|pulsetic', 'https://api.pulsetic.com/hb/legacy-token-0001'],
  ]),
  daemon: 'active' as UnitState,
  tunnelOn: true,
  tunnelFailed: false,
};

function mask(url: string): string {
  try {
    const u = new URL(url);
    return `${u.origin}/…${url.slice(-4)}`;
  } catch {
    return '…' + url.slice(-4);
  }
}

const SINKS: Sink[] = ['betterstack', 'pulsetic'];

/** 假升级：点了"升级版本" 8 秒后版本号变成 0.4.1。 */
let upgradeStartedAt: number | null = null;
function mockVersion(): string {
  return upgradeStartedAt !== null && Date.now() - upgradeStartedAt > 8000 ? '0.4.1' : '0.4.0';
}

function overview(): Overview {
  const targets = [...state.targets].sort().map((svc) => {
    const s = services.find((x) => x.service === svc);
    return {
      service: svc,
      probe: s?.probe ?? null,
      down_after_secs: svc === 'default/redis' ? 30 : 60,
      scaled_to_zero: state.zeroDown.has(svc) ? ('down' as const) : ('up' as const),
      cluster_pods: s ? (svc === 'default/web' ? 0 : s.pods) : null,
      keda: svc === 'default/web' ? 'web' : null,
      zero_fault: null,
      sinks: state.sinks.map((sink) => ({ sink, configured: state.heartbeats.has(`${svc}|${sink}`) })),
      found: s ? true : false,
      ready: s ? (svc === 'default/api' ? 1 : s.pods) : null,
      pods: s ? s.pods : null,
    };
  });
  return {
    version: mockVersion(),
    cluster: 'k3s-demo',
    node_name: 'node-hz-01',
    kubeconfig: '/etc/rancher/k3s/k3s.yaml',
    targets_source: '/etc/pawpulse/targets.yaml',
    heartbeats_file: '/etc/pawpulse/heartbeats.yaml',
    daemon: { state: state.daemon, detail: state.daemon === 'active' ? 'Thu 2026-12-03 09:14:22 CST' : state.daemon === 'inactive' ? 'inactive' : null },
    cluster_state: cluster,
    targets_error: null,
    heartbeats_error: null,
    targets,
    tunnel: state.tunnelOn
      ? { mode: 'quick', state: 'active', url: 'https://sunny-dolphin-demo.trycloudflare.com' }
      : { mode: null, state: 'inactive', url: null },
  };
}

function heartbeats(): Heartbeats {
  const names = new Set<string>([...state.targets]);
  for (const k of state.heartbeats.keys()) names.add(k.split('|')[0]!);
  const items = [...names].sort().map((service) => {
    const inTargets = state.targets.has(service);
    const sinks = SINKS.filter((sink) => (inTargets ? state.sinks.includes(sink) : state.heartbeats.has(`${service}|${sink}`))).map((sink) => {
      const url = state.heartbeats.get(`${service}|${sink}`);
      return { sink, required: inTargets, configured: url !== undefined, masked: url ? mask(url) : null };
    });
    return { service, in_targets: inTargets, sinks };
  });
  return { error: null, items, metrics: { configured: true, host: 'metrics.example.com' } };
}

function listServices(): Services {
  return { cluster_state: cluster, items: services.map((s) => ({ ...s, selected: state.targets.has(s.service) })) };
}

const checkReport: CheckReport = {
  failed: 1,
  sections: [
    { title: '集群', items: [
      { level: 'ok', text: 'kubeconfig 可读：/etc/rancher/k3s/k3s.yaml' },
      { level: 'ok', text: 'API Server 可达（v1.31.4+k3s1）' },
      { level: 'info', text: '本节点：node-hz-01' },
    ] },
    { title: '配置', items: [
      { level: 'ok', text: 'targets.yaml 解析成功，3 个服务' },
      { level: 'warn', text: 'default/redis 的 down_after 小于 60s，可能造成误报' },
    ] },
    { title: '心跳', items: [
      { level: 'ok', text: 'default/web → betterstack 已配置' },
      { level: 'fail', text: 'default/redis → betterstack 未配置心跳 URL' },
    ] },
  ],
};

function readBody(req: IncomingMessage): Promise<unknown> {
  return new Promise((resolve) => {
    let s = '';
    req.on('data', (c: Buffer) => (s += c.toString()));
    req.on('end', () => {
      try { resolve(s ? JSON.parse(s) : {}); } catch { resolve({}); }
    });
  });
}

function json(res: ServerResponse, status: number, body: unknown): void {
  res.statusCode = status;
  res.setHeader('Content-Type', 'application/json; charset=utf-8');
  res.end(JSON.stringify(body));
}
const noContent = (res: ServerResponse) => { res.statusCode = 204; res.end(); };
const fail = (res: ServerResponse, status: number, error: string) => json(res, status, { error });

const START = Date.now();

// 每 1.2 秒产生一行；游标就是行序号。
function logLine(unit: string, n: number): string {
  const levels = ['INFO', 'INFO', 'INFO', 'WARN', 'ERROR'];
  const lv = levels[n % levels.length]!;
  const ts = new Date(START + n * 1200).toISOString();
  if (unit === 'tunnel') return `${ts} ${lv} Registered tunnel connection connIndex=${n % 4} location=hkg0${n % 3}`;
  if (unit === 'panel') return `${ts} ${lv} GET /api/overview 200 ${n % 7 + 1}ms`;
  if (lv === 'ERROR') return `${ts} ${lv} probe failed service=default/redis err="connection refused"`;
  if (lv === 'WARN') return `${ts} ${lv} slow heartbeat sink=betterstack took=1.8s`;
  return `${ts} ${lv} heartbeat sent service=default/web sink=betterstack status=200`;
}

function logsPage(unit: string, params: URLSearchParams): { lines: string[]; cursor: string | null } {
  const head = 60 + Math.floor((Date.now() - START) / 1200); // 当前最新序号
  const after = params.get('after');
  const from = after === null ? Math.max(1, head - Number(params.get('lines') ?? 200) + 1) : Number(after) + 1;
  const lines: string[] = [];
  for (let n = from; n <= head; n++) lines.push(logLine(unit, n));
  return { lines, cursor: String(head) };
}

export function mockApi(): Plugin {
  return {
    name: 'pawpulse-mock-api',
    apply: 'serve',
    configureServer(server) {
      server.middlewares.use(async (req, res, next) => {
        const url = new URL(req.url ?? '/', 'http://x');
        const path = url.pathname;
        if (!path.startsWith('/api/')) return next();
        const method = req.method ?? 'GET';
        const authed = process.env.MOCK_AUTO_AUTH === '1' || (req.headers.cookie ?? '').includes(COOKIE);

        // 语言探测：无需登录，与 /api/login 一样在鉴权之前处理。
        if (path === '/api/lang' && method === 'GET') return json(res, 200, { lang: 'en' });

        if (method !== 'GET' && (req.headers['x-pawpulse-csrf'] !== '1' || !String(req.headers['content-type'] ?? '').includes('application/json'))) {
          return fail(res, 403, '缺少 CSRF 请求头');
        }

        if (path === '/api/login' && method === 'POST') {
          const body = (await readBody(req)) as { token?: string };
          if (!body.token || body.token === 'bad') return fail(res, 401, 'token 无效或已过期');
          res.setHeader('Set-Cookie', `${COOKIE}; Path=/; HttpOnly; SameSite=Strict`);
          return noContent(res);
        }
        if (path === '/api/logout' && method === 'POST') {
          res.setHeader('Set-Cookie', `${COOKIE}; Path=/; Max-Age=0`);
          return noContent(res);
        }
        if (!authed) return fail(res, 401, '未登录');
        if (!state.tunnelOn && path !== '/api/session') { /* 模拟 tunnel 关闭后仍可本地访问 */ }

        await new Promise((r) => setTimeout(r, 120)); // 模拟延迟，便于看到加载态

        if (path === '/api/session') return noContent(res);
        if (path === '/api/overview') return json(res, 200, overview());
        if (path === '/api/services') return json(res, 200, listServices());
        if (path === '/api/heartbeats' && method === 'GET') return json(res, 200, heartbeats());
        if (path === '/api/targets' && method === 'PUT') {
          const b = (await readBody(req)) as { services?: string[]; sinks?: Sink[] };
          if (!Array.isArray(b.services) || !Array.isArray(b.sinks) || b.sinks.length === 0) return fail(res, 400, '请求格式不正确');
          const bad = b.services.find((s) => services.find((x) => x.service === s)?.missing_readiness_probe);
          if (bad) return fail(res, 400, `${bad} 未配置 readinessProbe，不能纳管`);
          state.targets = new Set(b.services);
          state.sinks = b.sinks;
          return json(res, 200, { count: b.services.length });
        }
        if (path === '/api/targets/scaled-to-zero' && method === 'PUT') {
          const b = (await readBody(req)) as { service?: string; scaled_to_zero?: string };
          if (!b.service || !state.targets.has(b.service)) return fail(res, 400, `\`${b.service}\` 不在已纳管的服务里，请先纳管它`);
          if (b.scaled_to_zero === 'down') state.zeroDown.add(b.service);
          else if (b.scaled_to_zero === 'up') state.zeroDown.delete(b.service);
          else return fail(res, 400, '请求格式不正确');
          return noContent(res);
        }
        if (path === '/api/heartbeats' && method === 'PUT') {
          const b = (await readBody(req)) as { service?: string; sink?: Sink; url?: string | null };
          if (!b.service || !b.sink) return fail(res, 400, '请求格式不正确');
          const key = `${b.service}|${b.sink}`;
          if (b.url === null) state.heartbeats.delete(key);
          else if (typeof b.url === 'string' && /^https?:\/\//.test(b.url)) state.heartbeats.set(key, b.url);
          else return fail(res, 400, '心跳 URL 必须以 http:// 或 https:// 开头');
          return noContent(res);
        }
        if (path === '/api/check' && method === 'POST') {
          await new Promise((r) => setTimeout(r, 600));
          const rep: CheckReport = JSON.parse(JSON.stringify(checkReport));
          return json(res, 200, rep);
        }
        const m = /^\/api\/daemon\/(start|stop|restart)$/.exec(path);
        if (m && method === 'POST') {
          if (m[1] === 'stop') state.daemon = 'inactive';
          else state.daemon = 'active';
          return noContent(res);
        }
        if (path === '/api/upgrade' && method === 'GET') {
          const current = mockVersion();
          const running = upgradeStartedAt !== null && current === '0.4.0';
          return json(res, 200, {
            current,
            latest: 'v0.4.1',
            available: current === '0.4.0' && !running,
            state: running ? 'running' : 'idle',
            error: null,
          });
        }
        if (path === '/api/upgrade' && method === 'POST') {
          upgradeStartedAt = Date.now();
          res.statusCode = 202;
          return res.end();
        }
        if (path === '/api/tunnel/off' && method === 'POST') {
          state.tunnelOn = false;
          return noContent(res);
        }
        if (path === '/api/logs') {
          const u = url.searchParams.get('unit');
          if (u !== 'daemon' && u !== 'tunnel' && u !== 'panel' && u !== 'upgrade') return fail(res, 400, 'unit 无效');
          return json(res, 200, logsPage(u, url.searchParams));
        }
        return fail(res, 404, '未知接口');
      });
    },
  };
}

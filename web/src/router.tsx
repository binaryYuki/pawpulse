import {
  createRootRoute,
  createRoute,
  createRouter,
  redirect,
} from '@tanstack/react-router';
import { api, ApiError, setUnauthorizedHandler } from './api/client';
import { queryClient } from './queryClient';
import { RootLayout } from './components/RootLayout';
import { Shell } from './components/Shell';
import { LoginPage } from './pages/LoginPage';
import { OverviewPage } from './pages/OverviewPage';
import { DashboardPage } from './pages/DashboardPage';
import { ClusterPage } from './pages/ClusterPage';
import { ServicesPage } from './pages/ServicesPage';
import { HeartbeatsPage } from './pages/HeartbeatsPage';
import { CheckPage } from './pages/CheckPage';
import { DaemonPage } from './pages/DaemonPage';
import { TunnelPage } from './pages/TunnelPage';

let sessionOk = false;

const rootRoute = createRootRoute({ component: RootLayout });

const loginRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: '/login',
  component: LoginPage,
});

const appRoute = createRoute({
  getParentRoute: () => rootRoute,
  id: 'app',
  component: Shell,
  beforeLoad: async () => {
    if (sessionOk) return;
    try {
      await api.session();
      sessionOk = true;
    } catch (e) {
      if (e instanceof ApiError && e.status === 401) throw redirect({ to: '/login' });
      // 网络错误等：放行，由各页面显示错误提示。
    }
  },
});

const page = <P extends string>(path: P, component: () => React.JSX.Element) =>
  createRoute({ getParentRoute: () => appRoute, path, component });

const routeTree = rootRoute.addChildren([
  loginRoute,
  appRoute.addChildren([
    page('/', OverviewPage),
    page('/dashboard', DashboardPage),
    page('/dashboard/cluster', ClusterPage),
    page('/services', ServicesPage),
    page('/heartbeats', HeartbeatsPage),
    page('/check', CheckPage),
    page('/daemon', DaemonPage),
    page('/tunnel', TunnelPage),
  ]),
]);

export const router = createRouter({ routeTree, defaultPreload: false });

declare module '@tanstack/react-router' {
  interface Register {
    router: typeof router;
  }
}

/** 登录成功后调用。 */
export function markSessionOk(): void {
  sessionOk = true;
}

/** 退出登录 / 401：清缓存并回到登录页。 */
export function resetToLogin(): void {
  sessionOk = false;
  queryClient.cancelQueries();
  queryClient.clear();
  if (router.state.location.pathname !== '/login') void router.navigate({ to: '/login', replace: true });
}

setUnauthorizedHandler(resetToLogin);

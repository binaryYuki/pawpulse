import { readFileSync } from 'node:fs';
import { defineConfig, type Plugin, type PluginOption } from 'vite';
import react from '@vitejs/plugin-react';
import tailwindcss from '@tailwindcss/vite';

const pkg = JSON.parse(readFileSync(new URL('./package.json', import.meta.url), 'utf8')) as {
  version: string;
};

// 给 index.html 里的本地资源加 ?v=<版本>，用于缓存失效（文件名保持稳定）。
function assetVersion(): Plugin {
  return {
    name: 'pawpulse-asset-version',
    apply: 'build',
    transformIndexHtml: {
      order: 'post',
      handler(html) {
        return html.replace(/(\/assets\/app\.(?:js|css))(["'])/g, `$1?v=${pkg.version}$2`);
      },
    },
  };
}

export default defineConfig(async ({ mode }) => {
  const plugins: PluginOption[] = [react(), tailwindcss(), assetVersion()];
  if (mode === 'mock') {
    // 动态导入：mock 代码只在 dev:mock 时加载，绝不进入生产构建。
    const { mockApi } = await import('./mock/plugin.ts');
    plugins.push(mockApi());
  }
  return {
    plugins,
    define: { __APP_VERSION__: JSON.stringify(pkg.version) },
    server: {
      proxy: { '/api': { target: 'http://127.0.0.1:7781', changeOrigin: false } },
    },
    build: {
      target: 'es2022',
      cssCodeSplit: false,
      sourcemap: false,
      modulePreload: false,
      chunkSizeWarningLimit: 800,
      rollupOptions: {
        output: {
          entryFileNames: 'assets/app.js',
          chunkFileNames: 'assets/app.js',
          assetFileNames: (info: { names?: string[]; name?: string }) =>
            (info.names?.[0] ?? info.name ?? '').endsWith('.css') ? 'assets/app.css' : 'assets/[name][extname]',
          codeSplitting: false,
        },
      },
    },
  };
});

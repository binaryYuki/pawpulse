// 面板双语：默认英文，可切换中文。
// 语言优先级：localStorage 覆盖 > 服务端 GET /api/lang > 'en'。
// 注意：t() 不得在模块顶层调用（模块先于 initLang() 完成求值）。
export type Lang = 'en' | 'cn';

const STORAGE_KEY = 'pawpulse.lang';
const INIT_TIMEOUT_MS = 1500;

let current: Lang = 'en';

export function lang(): Lang {
  return current;
}

export function t(en: string, cn: string): string {
  return current === 'cn' ? cn : en;
}

function readOverride(): Lang | null {
  try {
    const v = window.localStorage.getItem(STORAGE_KEY);
    return v === 'en' || v === 'cn' ? v : null;
  } catch {
    return null;
  }
}

async function fetchServerLang(): Promise<Lang> {
  const ctl = new AbortController();
  const timer = window.setTimeout(() => ctl.abort(), INIT_TIMEOUT_MS);
  try {
    const res = await fetch('/api/lang', { credentials: 'same-origin', cache: 'no-store', signal: ctl.signal });
    if (!res.ok) return 'en';
    const data = (await res.json()) as { lang?: unknown };
    return data.lang === 'cn' ? 'cn' : 'en';
  } catch {
    return 'en';
  } finally {
    window.clearTimeout(timer);
  }
}

export async function initLang(): Promise<void> {
  try {
    current = readOverride() ?? (await fetchServerLang());
    document.documentElement.lang = current === 'cn' ? 'zh-CN' : 'en';
    // 标题目前只有品牌名 PawPulse，无需翻译；将来有文字时在此按语言设置。
  } catch {
    current = 'en';
  }
}

export function setLang(l: Lang): void {
  try {
    window.localStorage.setItem(STORAGE_KEY, l);
  } catch {
    /* 存储不可用：仍然刷新，语言回落到服务端设置 */
  }
  window.location.reload();
}

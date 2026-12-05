import { lang, setLang, t } from '../i18n';
import type { Lang } from '../i18n';

// "中文" 用转义写出，让源码里的中文只出现在 t() 的第二个参数中。
const OPTIONS: ReadonlyArray<{ value: Lang; label: string; htmlLang: string }> = [
  { value: 'en', label: 'English', htmlLang: 'en' },
  { value: 'cn', label: '中文', htmlLang: 'zh-CN' },
];

export function LangSwitch() {
  const cur = lang();
  return (
    <div className="seg seg-lang" role="group" aria-label={t('Language', '语言')}>
      {OPTIONS.map((o) => (
        <button
          key={o.value}
          type="button"
          className="seg-btn"
          lang={o.htmlLang}
          aria-pressed={cur === o.value}
          onClick={() => { if (cur !== o.value) setLang(o.value); }}
        >
          {o.label}
        </button>
      ))}
    </div>
  );
}

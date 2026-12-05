import { lang, setLang, t } from '../i18n';
import type { Lang } from '../i18n';
import { Segmented } from './ui/form';

// "中文" 是语言自己的名字，两种界面语言下都这样显示。
const OPTIONS: ReadonlyArray<{ value: Lang; label: string; lang: string }> = [
  { value: 'en', label: 'English', lang: 'en' },
  { value: 'cn', label: '中文', lang: 'zh-CN' },
];

export function LangSwitch({ className }: { className?: string }) {
  const cur = lang();
  return (
    <Segmented
      size="sm"
      className={className}
      aria-label={t('Language', '语言')}
      value={cur}
      onValueChange={(v) => { if (v !== cur) setLang(v); }}
      options={OPTIONS}
    />
  );
}

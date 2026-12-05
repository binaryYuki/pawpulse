import { useId } from 'react';

export function Logo() {
  // 页面上可能同时有两个 Logo（侧栏和顶栏，其中一个被隐藏）。渐变的 id 必须各用各的：
  // 引用到被隐藏元素里的渐变时，线条不会画出来。
  const gid = useId();
  return (
    <span className="inline-flex items-center gap-2" aria-label="PawPulse">
      <svg viewBox="0 0 44 20" width="40" height="18" aria-hidden="true">
        <defs>
          <linearGradient id={gid} x1="0" x2="1" y1="0" y2="0">
            <stop offset="0" stopColor="var(--brand)" />
            <stop offset="0.5" stopColor="var(--pink)" />
            <stop offset="1" stopColor="var(--violet)" />
          </linearGradient>
        </defs>
        <path
          d="M1 11h9l3-8 5 15 4-10 3 3h18"
          fill="none"
          stroke={`url(#${gid})`}
          strokeWidth="2.2"
          strokeLinecap="round"
          strokeLinejoin="round"
        />
      </svg>
      <span className="brand-gradient bg-clip-text text-[17px] font-bold tracking-tight text-transparent">PawPulse</span>
    </span>
  );
}

export function Logo() {
  return (
    <span className="logo" aria-label="PawPulse">
      <svg className="logo-pulse" viewBox="0 0 44 20" width="44" height="20" aria-hidden="true">
        <defs>
          <linearGradient id="pp-grad" x1="0" x2="1" y1="0" y2="0">
            <stop offset="0" stopColor="rgb(255,138,101)" />
            <stop offset="0.5" stopColor="rgb(240,98,146)" />
            <stop offset="1" stopColor="rgb(149,117,205)" />
          </linearGradient>
        </defs>
        <path
          d="M1 11h9l3-8 5 15 4-10 3 3h18"
          fill="none"
          stroke="url(#pp-grad)"
          strokeWidth="2.2"
          strokeLinecap="round"
          strokeLinejoin="round"
        />
      </svg>
      <span className="logo-word">PawPulse</span>
    </span>
  );
}

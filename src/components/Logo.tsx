export function Logo() {
  return (
    <span className="brand">
      <svg className="brand-mark" viewBox="0 0 64 64" aria-hidden="true">
        <rect width="64" height="64" rx="16" fill="#141414" />
        <path
          d="M14.5 42.5 A19.5 19.5 0 1 1 49.5 42.5"
          fill="none"
          stroke="#8ec8ff"
          strokeWidth="4.2"
          strokeLinecap="round"
        />
        <g stroke="#b9dcff" strokeWidth="1.8" strokeLinecap="round">
          <path d="M18.2 37.8 l3.4 -1.5" />
          <path d="M24.2 27.2 l2.2 2.6" />
          <path d="M32 22.8 v3.6" />
          <path d="M39.8 27.2 l-2.2 2.6" />
          <path d="M45.8 37.8 l-3.4 -1.5" />
        </g>
        <path d="M32 41.2 L45.6 27.4" fill="none" stroke="#ececec" strokeWidth="2.6" strokeLinecap="round" />
        <circle cx="32" cy="41.2" r="3.3" fill="#8ec8ff" />
      </svg>
      <span>Velocity Beta</span>
    </span>
  )
}

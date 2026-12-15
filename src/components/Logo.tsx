export function Logo() {
  return (
    <span className="brand">
      <svg className="brand-mark" viewBox="0 0 64 64" aria-hidden="true">
        <rect width="64" height="64" rx="16" fill="#141414" />
        <path
          d="M16 18 L32 48 L48 18"
          fill="none"
          stroke="#8ec8ff"
          strokeWidth="5.5"
          strokeLinecap="round"
          strokeLinejoin="round"
        />
        <path
          d="M24 18 L32 34 L40 18"
          fill="none"
          stroke="#b9dcff"
          strokeWidth="2.4"
          strokeLinecap="round"
          strokeLinejoin="round"
        />
      </svg>
      <span>Velocity</span>
    </span>
  )
}

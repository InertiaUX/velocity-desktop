import ps5Image from '../assets/ps5.png'

type ConsoleArtProps = {
  kind: string
}

/**
 * Console artwork with a transparent background. A PlayStation shows a side view
 * of a real PS5 (Wikimedia Commons, CC BY-SA 4.0; see THIRD-PARTY-NOTICES.md).
 * Anything else gets an original Velocity manager server glyph drawn as SVG.
 */
export function ConsoleArt({ kind }: ConsoleArtProps) {
  if (kind === 'playstation') {
    return (
      <img
        className="console-art-img"
        src={ps5Image}
        alt="PlayStation 5"
        loading="lazy"
        draggable={false}
      />
    )
  }

  return (
    <svg
      className="console-art-svg"
      viewBox="0 0 120 120"
      role="img"
      aria-label="Velocity manager"
    >
      <rect x="26" y="30" width="68" height="20" rx="5" fill="#16202b" stroke="#2b3a4a" />
      <rect x="26" y="54" width="68" height="20" rx="5" fill="#16202b" stroke="#2b3a4a" />
      <rect x="26" y="78" width="68" height="20" rx="5" fill="#16202b" stroke="#2b3a4a" />
      <circle cx="36" cy="40" r="3" fill="#3dde9f" />
      <circle cx="36" cy="64" r="3" fill="#3dde9f" />
      <circle cx="36" cy="88" r="3" fill="#3dde9f" />
      <rect x="48" y="38" width="38" height="4" rx="2" fill="#2b3a4a" />
      <rect x="48" y="62" width="38" height="4" rx="2" fill="#2b3a4a" />
      <rect x="48" y="86" width="38" height="4" rx="2" fill="#2b3a4a" />
    </svg>
  )
}

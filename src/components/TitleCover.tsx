import { useEffect, useRef, useState } from 'react'
import { fetchTitleCover } from '../lib/core'
import { useDesktop } from '../state/context'

const coverCache = new Map<string, string | null>()
const inflight = new Map<string, Promise<string | null>>()

function normalizeKey(titleId: string | null | undefined): string | null {
  if (!titleId) {
    return null
  }
  const clean = titleId.trim().split('_')[0]?.trim().toUpperCase() ?? ''
  if (/^(PPSA|CUSA)\d{5}$/.test(clean)) {
    return clean
  }
  return null
}

function loadCover(titleId: string): Promise<string | null> {
  if (coverCache.has(titleId)) {
    return Promise.resolve(coverCache.get(titleId) ?? null)
  }
  const existing = inflight.get(titleId)
  if (existing) {
    return existing
  }
  const promise = fetchTitleCover(titleId)
    .then((url) => {
      coverCache.set(titleId, url ?? null)
      return url ?? null
    })
    .catch(() => null)
    .finally(() => {
      inflight.delete(titleId)
    })
  inflight.set(titleId, promise)
  return promise
}

type TitleCoverProps = {
  titleId: string | null | undefined
  coverDataUrl: string | null | undefined
  fallback: string
  className: string
  fallbackClassName: string
  eager?: boolean
}

export function TitleCover({
  titleId,
  coverDataUrl,
  fallback,
  className,
  fallbackClassName,
  eager = false,
}: TitleCoverProps) {
  const { runtime } = useDesktop()
  const key = normalizeKey(titleId)
  const containerRef = useRef<HTMLDivElement | null>(null)
  const [visible, setVisible] = useState(eager)
  const [remoteUrl, setRemoteUrl] = useState<string | null>(() =>
    key && coverCache.has(key) ? (coverCache.get(key) ?? null) : null,
  )

  useEffect(() => {
    setRemoteUrl(key && coverCache.has(key) ? (coverCache.get(key) ?? null) : null)
  }, [key])

  useEffect(() => {
    if (eager || visible || coverDataUrl || !key || !runtime) {
      return
    }
    const el = containerRef.current
    if (!el || typeof IntersectionObserver === 'undefined') {
      setVisible(true)
      return
    }
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) {
          setVisible(true)
          observer.disconnect()
        }
      },
      { rootMargin: '200px' },
    )
    observer.observe(el)
    return () => observer.disconnect()
  }, [eager, visible, coverDataUrl, key, runtime])

  useEffect(() => {
    if (!visible || coverDataUrl || !key || !runtime) {
      return
    }
    if (coverCache.has(key)) {
      setRemoteUrl(coverCache.get(key) ?? null)
      return
    }
    let cancelled = false
    void loadCover(key).then((url) => {
      if (!cancelled) {
        setRemoteUrl(url)
      }
    })
    return () => {
      cancelled = true
    }
  }, [visible, coverDataUrl, key, runtime])

  const src = coverDataUrl || remoteUrl
  return (
    <div ref={containerRef} className={className}>
      {src ? (
        <img src={src} alt="" loading="lazy" />
      ) : (
        <span className={fallbackClassName}>{fallback}</span>
      )}
    </div>
  )
}

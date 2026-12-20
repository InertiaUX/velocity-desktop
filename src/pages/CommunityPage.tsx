import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { Navigate } from 'react-router'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import { openUrl } from '@tauri-apps/plugin-opener'
import { CommunityGameModal } from '../components/CommunityGameModal'
import { CommunityShareModal } from '../components/CommunityShareModal'
import { EmptyState } from '../components/EmptyState'
import { Loading } from '../components/Loading'
import { TitleCover } from '../components/TitleCover'
import {
  getGithubAccount,
  githubConnectStatus,
  listCommunitySaves,
  startGithubConnect,
  verifyCommunityRelease,
} from '../lib/core'
import {
  communityGameKey,
  groupCommunityByGame,
  matchesCommunityQuery,
} from '../lib/community'
import type { CommunityListing, GithubAccount } from '../lib/types'
import { useDesktop } from '../state/context'

function GithubMark() {
  return (
    <svg
      className="github-mark"
      viewBox="0 0 16 16"
      width="16"
      height="16"
      aria-hidden="true"
      focusable="false"
    >
      <path
        fill="currentColor"
        d="M8 0C3.58 0 0 3.58 0 8c0 3.54 2.29 6.53 5.47 7.59.4.07.55-.17.55-.38 0-.19-.01-.82-.01-1.49-2.01.37-2.53-.49-2.69-.94-.09-.23-.48-.94-.82-1.13-.28-.15-.68-.52-.01-.53.63-.01 1.08.58 1.23.82.72 1.21 1.87.87 2.33.66.07-.52.28-.87.51-1.07-1.78-.2-3.64-.89-3.64-3.95 0-.87.31-1.59.82-2.15-.08-.2-.36-1.02.08-2.12 0 0 .67-.21 2.2.82.64-.18 1.32-.27 2-.27s1.36.09 2 .27c1.53-1.04 2.2-.82 2.2-.82.44 1.1.16 1.92.08 2.12.51.56.82 1.27.82 2.15 0 3.07-1.87 3.75-3.65 3.95.29.25.54.73.54 1.48 0 1.07-.01 1.93-.01 2.2 0 .21.15.46.55.38A8.01 8.01 0 0 0 16 8c0-4.42-3.58-8-8-8z"
      />
    </svg>
  )
}

const PAGE_SIZE = 24

function GameCover({
  titleId,
  titleName,
  platform,
  coverDataUrl,
}: {
  titleId: string | null
  titleName: string
  platform: string | null
  coverDataUrl: string | null
}) {
  const fallback = titleId ?? platform?.toUpperCase() ?? titleName
  return (
    <TitleCover
      titleId={titleId}
      coverDataUrl={coverDataUrl}
      fallback={fallback}
      className="community-tile-cover"
      fallbackClassName="community-tile-fallback"
    />
  )
}

export function CommunityPage() {
  const { runtime, status, communityEnabled } = useDesktop()
  const libraryPath = status?.settings.libraryPath
  const [saves, setSaves] = useState<CommunityListing[]>([])
  const [query, setQuery] = useState('')
  const [link, setLink] = useState('')
  const [loading, setLoading] = useState(runtime)
  const [busy, setBusy] = useState(false)
  const [connecting, setConnecting] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [shareOpen, setShareOpen] = useState(false)
  const [dropPath, setDropPath] = useState<string | null>(null)
  const [dropping, setDropping] = useState(false)
  const [selectedGame, setSelectedGame] = useState<string | null>(null)
  const [added, setAdded] = useState(0)
  const [github, setGithub] = useState<GithubAccount | null>(null)
  const [githubCode, setGithubCode] = useState<string | null>(null)
  const [shownCount, setShownCount] = useState(PAGE_SIZE)
  const loadMoreRef = useRef<HTMLDivElement | null>(null)

  const games = useMemo(() => groupCommunityByGame(saves), [saves])
  const visible = useMemo(
    () => games.filter((game) => matchesCommunityQuery(game, query)),
    [games, query],
  )
  const shown = useMemo(() => visible.slice(0, shownCount), [visible, shownCount])
  const hasMore = shown.length < visible.length
  const openGame = games.find((game) => game.key === selectedGame) ?? null
  const connected = Boolean(github?.connected)

  useEffect(() => {
    setShownCount(PAGE_SIZE)
  }, [query])

  useEffect(() => {
    if (!hasMore) {
      return
    }
    const el = loadMoreRef.current
    if (!el || typeof IntersectionObserver === 'undefined') {
      return
    }
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) {
          setShownCount((count) => Math.min(visible.length, count + PAGE_SIZE))
        }
      },
      { rootMargin: '300px' },
    )
    observer.observe(el)
    return () => observer.disconnect()
  }, [hasMore, visible.length])

  const refresh = useCallback(() => {
    if (!runtime) {
      return
    }
    void listCommunitySaves()
      .then((next) => {
        setSaves(next)
        setError(null)
      })
      .catch((err: unknown) => {
        setError(err instanceof Error ? err.message : String(err))
      })
      .finally(() => setLoading(false))
  }, [runtime])

  useEffect(() => {
    refresh()
  }, [refresh, added])

  useEffect(() => {
    if (!runtime) {
      return
    }
    void getGithubAccount()
      .then((account) => setGithub(account))
      .catch(() => undefined)
  }, [runtime])

  useEffect(() => {
    if (!githubCode || !runtime) {
      return
    }
    let cancelled = false
    const timer = window.setInterval(() => {
      void githubConnectStatus()
        .then(async (status) => {
          if (cancelled) {
            return
          }
          if (status.state === 'complete') {
            setGithubCode(null)
            setConnecting(false)
            const account = await getGithubAccount()
            setGithub(account)
            return
          }
          if (status.state === 'error' || status.error) {
            setGithubCode(null)
            setConnecting(false)
            setError(status.error || 'GitHub Connect failed.')
          }
        })
        .catch(() => undefined)
    }, 1400)
    return () => {
      cancelled = true
      window.clearInterval(timer)
    }
  }, [githubCode, runtime])

  useEffect(() => {
    if (!runtime || shareOpen) {
      return
    }
    let unlisten: (() => void) | null = null
    let cancelled = false
    void getCurrentWebview()
      .onDragDropEvent((event) => {
        if (event.payload.type === 'enter' || event.payload.type === 'over') {
          setDropping(true)
          return
        }
        if (event.payload.type === 'leave') {
          setDropping(false)
          return
        }
        setDropping(false)
        const path = event.payload.paths[0]
        if (path) {
          setDropPath(path)
          setShareOpen(true)
        }
      })
      .then((stop) => {
        if (cancelled) {
          stop()
          return
        }
        unlisten = stop
      })
      .catch(() => undefined)
    return () => {
      cancelled = true
      unlisten?.()
    }
  }, [runtime, shareOpen])

  async function connectGithub() {
    if (!runtime || connecting || connected) {
      return
    }
    setConnecting(true)
    setError(null)
    try {
      const started = await startGithubConnect()
      setGithubCode(started.userCode)
      await openUrl(started.verificationUri).catch(() => undefined)
    } catch (err) {
      setConnecting(false)
      setError(err instanceof Error ? err.message : String(err))
    }
  }

  async function openPastedLink() {
    if (!link.trim()) {
      return
    }
    setBusy(true)
    setError(null)
    try {
      const listing = await verifyCommunityRelease(link)
      setSaves((current) => {
        const rest = current.filter((save) => save.releaseUrl !== listing.releaseUrl)
        return [listing, ...rest]
      })
      setSelectedGame(communityGameKey(listing))
      setLink('')
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setBusy(false)
    }
  }

  if (!communityEnabled) {
    return <Navigate to="/settings" replace />
  }

  return (
    <div className="stack community-page">
      <header className="community-header">
        <div className="community-header-copy">
          <h1>Community</h1>
          <p className="muted">Shared PlayStation saves, grouped by game.</p>
        </div>
        <button
          className="github-connect-btn"
          type="button"
          disabled={!runtime || connecting || github?.configured === false || connected}
          onClick={() => void connectGithub()}
          title={
            connected
              ? github?.username
                ? `Connected as ${github.username}`
                : 'Connected'
              : 'Connect GitHub'
          }
        >
          <GithubMark />
          <span>
            {connected
              ? 'Connected'
              : connecting || githubCode
                ? 'Waiting…'
                : 'Connect'}
          </span>
        </button>
      </header>

      {githubCode ? (
        <p className="community-connect-note">
          Enter <strong>{githubCode}</strong> at github.com/login/device, then wait here.
        </p>
      ) : null}
      {github?.connected && github.installed === false ? (
        <p className="community-connect-note">
          GitHub is signed in. Install the Velocity app, then share again.
          {github.installUrl ? (
            <>
              {' '}
              <button
                className="linkish"
                type="button"
                onClick={() => void openUrl(github.installUrl!).catch(() => undefined)}
              >
                Open install page
              </button>
            </>
          ) : null}
        </p>
      ) : null}
      {error ? <p className="error">{error}</p> : null}

      <label className="community-search">
        <span className="sr-only">Search saves</span>
        <svg
          className="community-search-icon"
          viewBox="0 0 24 24"
          width="18"
          height="18"
          aria-hidden="true"
          focusable="false"
        >
          <path
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap="round"
            strokeLinejoin="round"
            d="m21 21-4.3-4.3M11 18a7 7 0 1 1 0-14 7 7 0 0 1 0 14z"
          />
        </svg>
        <input
          type="search"
          value={query}
          onChange={(event) => setQuery(event.target.value)}
          placeholder="Search games, PPSA, or save names"
        />
      </label>

      <div className="community-toolbar">
        <button
          className="btn"
          type="button"
          disabled={!runtime}
          onClick={() => {
            setDropPath(null)
            setShareOpen(true)
          }}
        >
          Share a save
        </button>
        <div className="community-open-link">
          <input
            type="url"
            value={link}
            disabled={!runtime || busy}
            placeholder="Paste a GitHub release link"
            onChange={(event) => setLink(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === 'Enter' && link.trim()) {
                void openPastedLink()
              }
            }}
          />
          <button
            className="btn"
            type="button"
            disabled={!runtime || busy || !link.trim()}
            onClick={() => void openPastedLink()}
          >
            {busy ? 'Opening…' : 'Open'}
          </button>
        </div>
      </div>

      {loading ? <Loading label="Looking through community saves." /> : null}

      {!loading && visible.length === 0 ? (
        <EmptyState
          title={query.trim() ? 'No matching saves' : 'No community saves yet'}
          body={
            query.trim()
              ? 'Try another game title, PPSA, or clear the search.'
              : 'Share a decrypted save, or paste a public GitHub release that includes velocity-community.json.'
          }
        />
      ) : null}

      {!loading && visible.length > 0 ? (
        <>
          <section
            className={dropping ? 'community-gallery is-dropping' : 'community-gallery'}
            aria-label="Community saves"
          >
            {shown.map((game) => {
              const count = game.saves.length
              return (
                <button
                  className="community-tile"
                  key={game.key}
                  type="button"
                  onClick={() => setSelectedGame(game.key)}
                >
                  <GameCover
                    titleId={game.titleId}
                    titleName={game.titleName}
                    platform={game.platform}
                    coverDataUrl={game.coverDataUrl}
                  />
                  <div className="community-tile-body">
                    <h2>{game.titleName}</h2>
                    <p className="community-tile-meta">
                      {[
                        game.titleId,
                        game.platform?.toUpperCase(),
                        count === 1 ? '1 save' : `${count} saves`,
                        game.downloads === 1 ? '1 download' : `${game.downloads} downloads`,
                      ]
                        .filter(Boolean)
                        .join(' · ')}
                    </p>
                  </div>
                </button>
              )
            })}
          </section>
          {hasMore ? (
            <div ref={loadMoreRef} style={{ display: 'flex', justifyContent: 'center', padding: '12px 0' }}>
              <button
                className="btn"
                type="button"
                onClick={() =>
                  setShownCount((count) => Math.min(visible.length, count + PAGE_SIZE))
                }
              >
                Show more ({visible.length - shown.length} remaining)
              </button>
            </div>
          ) : null}
        </>
      ) : null}

      {shareOpen ? (
        <CommunityShareModal
          runtime={Boolean(runtime)}
          libraryPath={libraryPath}
          initialPath={dropPath}
          onClose={() => {
            setShareOpen(false)
            setDropPath(null)
            void getGithubAccount()
              .then((account) => setGithub(account))
              .catch(() => undefined)
          }}
        />
      ) : null}
      {openGame ? (
        <CommunityGameModal
          game={openGame}
          runtime={Boolean(runtime)}
          libraryReady={Boolean(libraryPath)}
          onClose={() => setSelectedGame(null)}
          onDownloaded={() => setAdded((count) => count + 1)}
        />
      ) : null}
    </div>
  )
}

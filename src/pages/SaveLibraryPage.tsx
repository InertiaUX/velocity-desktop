import { useEffect, useMemo, useState } from 'react'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import { useLocation } from 'react-router'
import { EmptyState } from '../components/EmptyState'
import { TitleCover } from '../components/TitleCover'
import { GameSavesModal } from '../components/GameSavesModal'
import { Loading } from '../components/Loading'
import { PathLink } from '../components/PathLink'
import { importLibrarySave, listBackupRuns, listLibrary, pickFile, pickFolder } from '../lib/core'
import { groupByGame, isUnknownGame, UNKNOWN_GAME_KEY } from '../lib/library'
import type { BackupRun, LibrarySave } from '../lib/types'
import { useDesktop } from '../state/context'

function sameSavePath(left: string, right: string) {
  const clean = (value: string) => value.replace(/\/+$/, '').replace(/^\/private/, '')
  return clean(left) === clean(right)
}

function formatSize(size: number): string {
  if (size < 1024) return `${size} B`
  if (size < 1024 * 1024) return `${(size / 1024).toFixed(1)} KB`
  if (size < 1024 * 1024 * 1024) return `${(size / (1024 * 1024)).toFixed(1)} MB`
  return `${(size / (1024 * 1024 * 1024)).toFixed(1)} GB`
}

export function SaveLibraryPage() {
  const { runtime, status, saveSettings } = useDesktop()
  const libraryPath = status?.settings.libraryPath
  const backupPath = status?.settings.backupPath
  const [saves, setSaves] = useState<LibrarySave[]>([])
  const [backupRuns, setBackupRuns] = useState<BackupRun[]>([])
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [selectedGame, setSelectedGame] = useState<string | null>(null)
  const [loading, setLoading] = useState(runtime)
  const [added, setAdded] = useState(0)
  const [dropping, setDropping] = useState(false)
  const location = useLocation()
  const queryKey = `${runtime}:${libraryPath ?? ''}`
  const [seenQuery, setSeenQuery] = useState(queryKey)
  if (seenQuery !== queryKey) {
    setSeenQuery(queryKey)
    setLoading(runtime)
  }

  const games = useMemo(() => groupByGame(saves), [saves])
  const openGame = games.find((game) => game.key === selectedGame) ?? null

  useEffect(() => {
    const state = location.state as { openedSavePath?: string; openedSaveError?: string } | null
    if (state?.openedSaveError) setError(state.openedSaveError)
    const path = state?.openedSavePath
    if (!path) return
    const save = saves.find((item) => sameSavePath(item.path, path))
    if (save) setSelectedGame(save.titleId?.trim().toLowerCase() || UNKNOWN_GAME_KEY)
  }, [location.state, saves])

  useEffect(() => {
    if (!runtime) {
      return
    }
    let cancelled = false
    void listBackupRuns().then((items) => {
      if (!cancelled) setBackupRuns(items)
    }).catch(() => undefined)
    void listLibrary()
      .then((next) => {
        if (!cancelled) {
          setSaves(next)
          if (!(location.state as { openedSaveError?: string } | null)?.openedSaveError) {
            setError(null)
          }
        }
      })
      .catch((err: unknown) => {
        if (!cancelled) {
          setError(err instanceof Error ? err.message : String(err))
        }
      })
      .finally(() => {
        if (!cancelled) {
          setLoading(false)
        }
      })
    return () => {
      cancelled = true
    }
  }, [runtime, libraryPath, status?.consoleCount, status?.backupCount, added, location.state])

  useEffect(() => {
    if (!runtime) {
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
        void addSaves(event.payload.paths)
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
  }, [runtime])

  async function chooseFolder() {
    if (!runtime || !status) {
      return
    }
    setBusy(true)
    setError(null)
    try {
      const selected = await pickFolder('Choose save library folder')
      if (!selected) {
        return
      }
      await saveSettings({
        libraryPath: selected,
        backupPath: status.settings.backupPath,
      })
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setBusy(false)
    }
  }

  async function useBackupFolder() {
    if (!runtime || !status || !backupPath) {
      return
    }
    setBusy(true)
    setError(null)
    try {
      await saveSettings({
        libraryPath: backupPath,
        backupPath,
      })
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setBusy(false)
    }
  }

  async function addSaves(paths: string[]) {
    if (!runtime || paths.length === 0) {
      return
    }
    setBusy(true)
    setError(null)
    try {
      let opened: string | null = null
      for (const path of paths) {
        opened = await importLibrarySave(path)
      }
      const next = await listLibrary()
      setSaves(next)
      setAdded((count) => count + 1)
      if (opened) {
        const match = next.find((save) => sameSavePath(save.path, opened))
        if (match) {
          const titleId = match.titleId?.trim()
          setSelectedGame(titleId ? titleId.toLowerCase() : UNKNOWN_GAME_KEY)
        }
      }
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setBusy(false)
    }
  }

  return (
    <div className="stack">
      <header className="page-header">
        <h1>Save Library</h1>
        <p className="muted">
          Games found in the folder you choose, plus games listed by a Velocity
          manager that answered on the local network. Select a game to see its
          saves.
        </p>
      </header>
      {error ? <p className="error">{error}</p> : null}
      <section className="panel">
        <h2>Backups and downloads</h2>
        {backupRuns.length === 0 ? <p className="muted">Velocity backups and downloads will appear here.</p> : (
          <ul className="pair-wait-list">
            {backupRuns.map((run) => (
              <li key={run.path} className={run.hasManifest ? 'is-done' : 'is-waiting'}>
                <span>{run.hasManifest ? 'Ready' : 'Partial'}</span>
                <details>
                  <summary><strong>{run.stamp}</strong> · {run.saves.length} saves</summary>
                  <ul className="pair-wait-list">
                    {run.saves.map((save) => (
                      <li key={save.id}>
                        <span>{save.titleName || 'Game name not found'}</span>
                        <span>{save.titleId || save.title} · {save.owner} · {formatSize(save.size)}</span>
                      </li>
                    ))}
                  </ul>
                </details>
              </li>
            ))}
          </ul>
        )}
      </section>
      <section className="panel">
        <h2>Library folder</h2>
        <p className="path">
          {libraryPath ? (
            <PathLink path={libraryPath} />
          ) : (
            'No library folder chosen yet. Pick a folder that already holds your saves.'
          )}
        </p>
        <div className="btn-row">
          <button
            className="btn"
            type="button"
            disabled={!runtime || busy}
            onClick={() => void chooseFolder()}
          >
            {busy ? 'Choosing…' : libraryPath ? 'Change library folder' : 'Choose library folder'}
          </button>
          {backupPath && backupPath !== libraryPath ? (
            <button
              className="btn"
              type="button"
              disabled={!runtime || busy}
              onClick={() => void useBackupFolder()}
            >
              Use backup folder
            </button>
          ) : null}
        </div>
      </section>
      {libraryPath ? (
        <section className={dropping ? 'panel drop-tile is-dropping' : 'panel drop-tile'}>
          <h2>Add a save</h2>
          <p className="muted">
            Drop a save here, or choose a file or folder. Velocity copies it into
            the library folder.
          </p>
          <div className="btn-row">
            <button
              className="btn"
              type="button"
              disabled={!runtime || busy}
              onClick={() => {
                void pickFile('Choose a save').then((path) => {
                  if (path) {
                    void addSaves([path])
                  }
                })
              }}
            >
              Choose a file
            </button>
            <button
              className="btn"
              type="button"
              disabled={!runtime || busy}
              onClick={() => {
                void pickFolder('Choose a save folder').then((path) => {
                  if (path) {
                    void addSaves([path])
                  }
                })
              }}
            >
              Choose a folder
            </button>
          </div>
        </section>
      ) : null}
      {loading ? <Loading label="Looking through the library." /> : null}
      {!loading && games.length === 0 ? (
        <EmptyState
          title="Library is empty"
          body={
            libraryPath
              ? 'No saves were found in that folder. Encrypted images still show their PPSA when the folder name has it. Cover images appear after a save tree includes sce_sys/icon0.png.'
              : 'Choose a library folder to list the games that are already there.'
          }
        />
      ) : (
        <div className="save-grid">
          {games.map((game) => {
            const count = game.saves.length
            const furthest = game.saves
              .filter((save) => save.progressPercent != null)
              .sort((left, right) => (right.progressPercent ?? -1) - (left.progressPercent ?? -1))[0]
            return (
              <button
                className="save-card save-card-button"
                key={game.key}
                type="button"
                onClick={() => setSelectedGame(game.key)}
              >
                {isUnknownGame(game) ? (
                  <div className="save-cover">
                    <span className="save-folder" aria-hidden="true">
                      <span className="save-folder-tab" />
                      <span className="save-folder-body" />
                    </span>
                  </div>
                ) : (
                  <TitleCover
                    titleId={game.titleId}
                    coverDataUrl={game.coverDataUrl}
                    fallback={game.titleId ?? game.platform?.toUpperCase() ?? 'Game'}
                    className="save-cover"
                    fallbackClassName="save-cover-fallback"
                  />
                )}
                <div className="save-card-body">
                  <h2>{game.titleName}</h2>
                  <p className="save-ppsa">{game.titleId ?? 'PPSA not found'}</p>
                  <p className="muted">
                    {[game.platform?.toUpperCase(), count === 1 ? '1 save' : `${count} saves`]
                      .filter(Boolean)
                      .join(' · ')}
                  </p>
                  {furthest ? (
                    <p className="muted">furthest {furthest.progressPercent}%{furthest.progressChapter ? ` · Chapter ${furthest.progressChapter}` : ''}</p>
                  ) : null}
                </div>
              </button>
            )
          })}
        </div>
      )}
      {openGame ? (
        <GameSavesModal
          game={openGame}
          runtime={Boolean(runtime)}
          onClose={() => setSelectedGame(null)}
        />
      ) : null}
    </div>
  )
}

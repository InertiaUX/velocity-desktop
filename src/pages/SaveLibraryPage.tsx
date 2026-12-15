import { useEffect, useMemo, useState } from 'react'
import { EmptyState } from '../components/EmptyState'
import { GameSavesModal } from '../components/GameSavesModal'
import { Loading } from '../components/Loading'
import { listLibrary, pickFolder } from '../lib/core'
import { groupByGame, isUnknownGame } from '../lib/library'
import type { LibrarySave } from '../lib/types'
import { useDesktop } from '../state/context'

export function SaveLibraryPage() {
  const { runtime, status, saveSettings } = useDesktop()
  const libraryPath = status?.settings.libraryPath
  const [saves, setSaves] = useState<LibrarySave[]>([])
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [selectedGame, setSelectedGame] = useState<string | null>(null)
  const [loading, setLoading] = useState(runtime)
  const queryKey = `${runtime}:${libraryPath ?? ''}`
  const [seenQuery, setSeenQuery] = useState(queryKey)
  if (seenQuery !== queryKey) {
    setSeenQuery(queryKey)
    setLoading(runtime)
  }

  const games = useMemo(() => groupByGame(saves), [saves])
  const openGame = games.find((game) => game.key === selectedGame) ?? null

  useEffect(() => {
    if (!runtime) {
      return
    }
    let cancelled = false
    void listLibrary()
      .then((next) => {
        if (!cancelled) {
          setSaves(next)
          setError(null)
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
  }, [runtime, libraryPath, status?.consoleCount])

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
        <h2>Library folder</h2>
        <p className="path">
          {libraryPath
            ? libraryPath
            : 'No library folder chosen yet. Pick a folder that already holds your saves.'}
        </p>
        <button
          className="btn"
          type="button"
          disabled={!runtime || busy}
          onClick={() => void chooseFolder()}
        >
          {busy ? 'Choosing…' : libraryPath ? 'Change library folder' : 'Choose library folder'}
        </button>
      </section>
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
            return (
              <button
                className="save-card save-card-button"
                key={game.key}
                type="button"
                onClick={() => setSelectedGame(game.key)}
              >
                <div className="save-cover">
                  {isUnknownGame(game) ? (
                    <span className="save-folder" aria-hidden="true">
                      <span className="save-folder-tab" />
                      <span className="save-folder-body" />
                    </span>
                  ) : game.coverDataUrl ? (
                    <img src={game.coverDataUrl} alt="" />
                  ) : (
                    <span className="save-cover-fallback">
                      {game.titleId ?? game.platform?.toUpperCase() ?? 'Game'}
                    </span>
                  )}
                </div>
                <div className="save-card-body">
                  <h2>{game.titleName}</h2>
                  <p className="save-ppsa">{game.titleId ?? 'PPSA not found'}</p>
                  <p className="muted">
                    {[game.platform?.toUpperCase(), count === 1 ? '1 save' : `${count} saves`]
                      .filter(Boolean)
                      .join(' · ')}
                  </p>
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

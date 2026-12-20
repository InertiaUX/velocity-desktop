import { useCallback, useEffect, useMemo, useState } from 'react'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import { Link } from 'react-router'
import { GameSavesModal } from './GameSavesModal'
import { Loading } from './Loading'
import { TitleCover } from './TitleCover'
import {
  importLibrarySave,
  openConsoleDashboard,
  stopConsolePayload,
} from '../lib/core'
import { groupByGame, isUnknownGame } from '../lib/library'
import type { WorkspaceConsole } from '../lib/types'
import { useDesktop } from '../state/context'

function statusLine(console: WorkspaceConsole): string {
  return [
    console.answering ? 'Answering' : 'Not answering',
    console.engineRunning ? 'Velocity Engine running' : 'Velocity Engine not running',
    console.dashboardAvailable ? 'Dashboard available' : 'Dashboard unavailable',
  ].join(' · ')
}

export function ConsoleWork({
  selected,
  onRefresh,
}: {
  selected: WorkspaceConsole
  onRefresh: () => Promise<void>
}) {
  const { runtime, status } = useDesktop()
  const libraryPath = status?.settings.libraryPath
  const [selectedGame, setSelectedGame] = useState<string | null>(null)
  const [busy, setBusy] = useState<string | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [confirmStop, setConfirmStop] = useState(false)
  const [dropping, setDropping] = useState(false)
  const games = useMemo(() => groupByGame(selected.saves), [selected.saves])
  const openGame = games.find((game) => game.key === selectedGame) ?? null

  const addSaves = useCallback(
    async (paths: string[]) => {
      if (!runtime) {
        return
      }
      if (!libraryPath) {
        setError('Choose a library folder in Settings before dropping a save here.')
        return
      }
      setBusy('import')
      setError(null)
      try {
        for (const path of paths) {
          await importLibrarySave(path)
        }
        await onRefresh()
      } catch (err) {
        setError(err instanceof Error ? err.message : String(err))
      } finally {
        setBusy(null)
      }
    },
    [runtime, libraryPath, onRefresh],
  )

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
        if (event.payload.type === 'drop') {
          setDropping(false)
          void addSaves(event.payload.paths)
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
  }, [runtime, libraryPath, selected.id, onRefresh, addSaves])

  async function stopEngine() {
    setBusy('stop')
    setError(null)
    try {
      await stopConsolePayload(selected.id)
      setConfirmStop(false)
      await onRefresh()
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setBusy(null)
    }
  }

  return (
    <div className="stack console-work">
      {error ? <p className="error">{error}</p> : null}
      <section className="panel">
        <p className="muted">{statusLine(selected)}</p>
        <p className="path">
          {[
            `${selected.address}:${selected.port}`,
            selected.managerVersion ? `Manager ${selected.managerVersion}` : null,
            selected.firmwareLabel,
          ]
            .filter(Boolean)
            .join(' · ')}
        </p>
        {selected.hostPreview ? (
          <p className="muted">
            Host preview is a development process on this computer.
          </p>
        ) : null}
        {selected.lastError ? <p className="error">{selected.lastError}</p> : null}
        <div className="btn-row">
          <button
            className="btn btn-small"
            type="button"
            disabled={!runtime || !selected.dashboardAvailable}
            onClick={() =>
              void openConsoleDashboard(selected.address, selected.port)
            }
          >
            Open web dashboard
          </button>
          <button
            className="btn btn-small"
            type="button"
            disabled={!runtime || busy !== null || !selected.engineRunning}
            onClick={() => setConfirmStop(true)}
          >
            Stop
          </button>
        </div>
      </section>
      <section className="panel">
        <h2>Running now</h2>
        <ul className="payload-running">
          {selected.running.map((item) => (
            <li className="payload-running-row" key={item.id}>
              <div>
                <strong>{item.name}</strong>
                <p className="muted">
                  {item.running
                    ? 'Running'
                    : item.id === 'other-payloads'
                      ? 'Not reported yet'
                      : 'Not running'}
                  {item.version ? ` · ${item.version}` : ''}
                  {item.supportsVelocity ? ' · Supports Velocity' : ''}
                </p>
                {item.note ? <p className="muted">{item.note}</p> : null}
                {!item.canStop &&
                item.id !== 'velocity-engine' &&
                item.id !== 'other-payloads' ? (
                  <p className="muted">This payload does not support Velocity control.</p>
                ) : null}
              </div>
              <span className="muted">{item.running ? 'Running' : 'Idle'}</span>
            </li>
          ))}
        </ul>
      </section>
      <section className="panel">
        <h2>USB</h2>
        {selected.usb.length === 0 ? (
          <p className="muted">The manager did not list a USB device.</p>
        ) : (
          <ul className="payload-running">
            {selected.usb.map((device) => (
              <li className="payload-running-row" key={device.id}>
                <strong>{device.label}</strong>
                <span className="muted">
                  {device.present ? 'Present' : 'Not present'}
                </span>
              </li>
            ))}
          </ul>
        )}
      </section>
      <section className={dropping ? 'panel drop-tile is-dropping' : 'panel drop-tile'}>
        <h2>Drop a save</h2>
        <p className="muted">
          Drop a save here to copy it into the library folder, then run
          inspect, validate, decrypt, encrypt, re-sign, or change region.
        </p>
        {busy === 'import' ? <Loading label="Copying the save." /> : null}
      </section>
      <section className="panel">
        <h2>Console saves</h2>
        {games.length === 0 ? (
          <p className="muted">
            When Velocity Engine answers, Desktop lists the saves that manager
            can see.
          </p>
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
                      {[
                        game.platform?.toUpperCase(),
                        count === 1 ? '1 save' : `${count} saves`,
                      ]
                        .filter(Boolean)
                        .join(' · ')}
                    </p>
                  </div>
                </button>
              )
            })}
          </div>
        )}
      </section>
      <p className="muted">
        Payload files live on the <Link to="/payloads">Payloads</Link> page.
      </p>
      {openGame ? (
        <GameSavesModal
          game={openGame}
          runtime={Boolean(runtime)}
          onClose={() => setSelectedGame(null)}
        />
      ) : null}
      {confirmStop ? (
        <div
          className="modal-backdrop"
          role="presentation"
          onClick={() => {
            if (busy === null) {
              setConfirmStop(false)
            }
          }}
        >
          <section
            className="modal"
            role="dialog"
            aria-modal="true"
            aria-labelledby="stop-payload-title"
            onClick={(event) => event.stopPropagation()}
          >
            <p className="modal-step">Stop payload</p>
            <h2 id="stop-payload-title">Stop Velocity Engine</h2>
            <p>
              Stop this payload on the console. Available when the payload
              supports Velocity.
            </p>
            {selected.hostPreview ? (
              <p className="muted">
                This asks the host preview manager to stop. That is not a
                console result.
              </p>
            ) : null}
            <div className="btn-row modal-actions">
              <button
                className="btn btn-small"
                type="button"
                disabled={busy !== null}
                onClick={() => setConfirmStop(false)}
              >
                Cancel
              </button>
              <button
                className="btn btn-small"
                type="button"
                disabled={busy !== null}
                onClick={() => void stopEngine()}
              >
                {busy === 'stop' ? 'Stopping…' : 'Stop'}
              </button>
            </div>
          </section>
        </div>
      ) : null}
    </div>
  )
}

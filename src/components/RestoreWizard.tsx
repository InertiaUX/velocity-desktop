import { useEffect, useMemo, useRef, useState } from 'react'
import {
  cancelRestore,
  listBackupRuns,
  restoreStatus,
  startConsoleRestore,
} from '../lib/core'
import { PathLink } from './PathLink'
import type { BackupRun, ConsoleRecord, RestoreStatus } from '../lib/types'

type RestoreWizardProps = {
  console: ConsoleRecord
  computerName: string
  runtime: boolean
  initialPath?: string | null
  selectionMode?: 'backup' | 'single-save'
  onClose: () => void
}

function commandFailure(err: unknown): string {
  const message = err instanceof Error ? err.message : String(err)
  if (/not found|unknown command/i.test(message)) {
    return `${message} Restart Velocity Desktop so restore is available.`
  }
  return message
}

function formatSize(size: number): string {
  if (size < 1024) return `${size} B`
  if (size < 1024 * 1024) return `${(size / 1024).toFixed(1)} KB`
  if (size < 1024 * 1024 * 1024) return `${(size / (1024 * 1024)).toFixed(1)} MB`
  return `${(size / (1024 * 1024 * 1024)).toFixed(1)} GB`
}

export function RestoreWizard({
  console,
  computerName,
  runtime,
  initialPath,
  selectionMode = 'backup',
  onClose,
}: RestoreWizardProps) {
  const [runs, setRuns] = useState<BackupRun[]>([])
  const [picked, setPicked] = useState<string | null>(initialPath ?? null)
  const [runsLoading, setRunsLoading] = useState(true)
  const [status, setStatus] = useState<RestoreStatus | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [started, setStarted] = useState(false)
  const [confirmed, setConfirmed] = useState(false)
  const [entryIds, setEntryIds] = useState<number[]>([])
  const timerRef = useRef<number | null>(null)
  const generationRef = useRef<number | null>(null)

  const choices = useMemo(
    () => runs.filter((run) => run.hasManifest),
    [runs],
  )

  useEffect(() => {
    if (!runtime) {
      return
    }
    let cancelled = false
    void listBackupRuns()
      .then((items) => {
        if (!cancelled) {
          setRuns(items)
          const initial = items.find((item) => item.path === initialPath)
          if (initial) setEntryIds(initial.saves.map((save) => save.id))
        }
      })
      .catch((err: unknown) => {
        if (!cancelled) {
          setError(commandFailure(err))
        }
      })
      .finally(() => {
        if (!cancelled) {
          setRunsLoading(false)
        }
      })
    return () => {
      cancelled = true
    }
  }, [runtime, initialPath])

  useEffect(() => {
    if (!runtime || !started || !picked) {
      return
    }
    let cancelled = false
    function stopPolling() {
      if (timerRef.current !== null) {
        window.clearInterval(timerRef.current)
        timerRef.current = null
      }
    }
    void startConsoleRestore(console.id, picked, entryIds)
      .then((next) => {
        generationRef.current = next.generation
        if (cancelled) {
          void cancelRestore(next.generation).catch(() => undefined)
          return
        }
        setStatus(next)
        if (next.error) {
          setError(next.error)
          return
        }
        timerRef.current = window.setInterval(() => {
          void restoreStatus()
            .then((polled) => {
              if (cancelled) {
                return
              }
              setStatus(polled)
              if (polled.error) {
                setError(polled.error)
              }
              if (polled.done || polled.error) {
                stopPolling()
              }
            })
            .catch((err: unknown) => {
              stopPolling()
              if (!cancelled) {
                setError(commandFailure(err))
              }
            })
        }, 400)
      })
      .catch((err: unknown) => {
        if (!cancelled) {
          setError(commandFailure(err))
        }
      })
    return () => {
      cancelled = true
      stopPolling()
      const generation = generationRef.current
      generationRef.current = null
      if (generation !== null) {
        void cancelRestore(generation).catch(() => undefined)
      }
    }
  }, [console.id, picked, runtime, started, entryIds])

  useEffect(() => {
    function onKey(event: KeyboardEvent) {
      if (event.key === 'Escape') {
        onClose()
      }
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [onClose])

  const done = Boolean(status?.done)
  const active = Boolean(status?.active)
  const pickedRun = runs.find((run) => run.path === picked)
  const selectedGames = Array.from(new Set(
    pickedRun?.saves
      .filter((save) => entryIds.includes(save.id))
      .map((save) => save.titleName?.trim() || save.titleId || save.title) ?? [],
  ))
  const gameNotice = selectedGames.length === 0
    ? 'the selected game'
    : selectedGames.map((name) => `“${name}”`).join(', ')

  return (
    <div className="modal-backdrop" role="presentation" onClick={onClose}>
      <section
        className="modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby="restore-wizard-title"
        onClick={(event) => event.stopPropagation()}
      >
        <p className="modal-step">Upload</p>
        <h2 id="restore-wizard-title">
          {selectionMode === 'single-save' ? 'Upload one save' : 'Upload saves'}
        </h2>
        <p className="muted">
          {selectionMode === 'single-save'
            ? `Upload will not work unless you delete the save for ${gameNotice} on the PlayStation first. If that save is still on the console, the upload will not work.`
            : `Upload will not work unless you delete the saves for ${gameNotice} on the PlayStation first. If those saves are still on the console, the upload will not work.`}
        </p>
        <p className="muted">
          A PlayStation Plus cloud save backup and a save backup on this device are highly recommended before you continue.
        </p>
        {!started ? (
          <label className="check-row">
            <input type="checkbox" checked={confirmed} onChange={(event) => setConfirmed(event.target.checked)} />
            I have read this and want to continue.
          </label>
        ) : null}
        <p className="muted">
          On {console.name}, open Settings, System, System Software, Data Transfer, and select {computerName}. Keep this window open while the computer sends the backup.
        </p>
        {!started ? (
          <div className="pair-panel">
            {selectionMode === 'single-save' ? (
              runsLoading ? (
                <p className="muted">Loading saves…</p>
              ) : choices.every((run) => run.saves.length === 0) ? (
                <p className="muted">No saves from finished backups are available yet. Download saves from a PlayStation first.</p>
              ) : (
                <fieldset className="stack">
                  <legend>Choose one save</legend>
                  {choices.flatMap((run) => run.saves.map((save) => (
                    <label className="check-row" key={`${run.path}:${save.id}`}>
                      <input
                        type="radio"
                        name="restore-single-save"
                        checked={picked === run.path && entryIds.includes(save.id)}
                        onChange={() => {
                          setPicked(run.path)
                          setEntryIds([save.id])
                          setConfirmed(false)
                          setError(null)
                        }}
                      />
                      {save.titleName || 'Game name not found'} · {save.titleId || save.title} · {save.owner} · {formatSize(save.size)} · {run.consoleId} · {run.stamp}
                    </label>
                  )))}
                </fieldset>
              )
            ) : (
              <>
                {initialPath ? (
                  <p className="path">{initialPath}</p>
                ) : runsLoading ? (
                  <p className="muted">Loading finished backups…</p>
                ) : choices.length === 0 ? (
                  <p className="muted">No finished backups for this PlayStation yet.</p>
                ) : (
                  <select
                    className="field"
                    value={picked ?? ''}
                    onChange={(event) => {
                      const path = event.target.value || null
                      setPicked(path)
                      setEntryIds(runs.find((run) => run.path === path)?.saves.map((save) => save.id) ?? [])
                      setConfirmed(false)
                    }}
                    aria-label="Backup to restore"
                  >
                    <option value="">Choose a backup</option>
                    {choices.map((run) => (
                      <option key={run.path} value={run.path}>
                        {run.stamp}
                        {run.consoleId === console.id ? '' : ` · ${run.consoleId}`}
                      </option>
                    ))}
                  </select>
                )}
                {pickedRun ? (
                  <fieldset className="stack">
                    <legend>Saves to upload</legend>
                    <button className="btn btn-small" type="button" onClick={() => { setEntryIds(pickedRun.saves.map((save) => save.id)); setConfirmed(false) }}>Select all</button>
                    {pickedRun.saves.map((save) => (
                      <label className="check-row" key={save.id}>
                        <input type="checkbox" checked={entryIds.includes(save.id)} onChange={(event) => { setEntryIds((current) => event.target.checked ? [...current, save.id] : current.filter((id) => id !== save.id)); setConfirmed(false) }} />
                        {save.titleName || 'Game name not found'} · {save.titleId || save.title} · {save.owner} · {formatSize(save.size)}
                      </label>
                    ))}
                  </fieldset>
                ) : null}
              </>
            )}
          </div>
        ) : (
          <div className="pair-wait" aria-live="polite">
            <p className="pair-wait-status">{status?.phase ?? 'Starting restore…'}</p>
            <ul className="pair-wait-list">
              <li className={active || done ? 'is-done' : 'is-waiting'}>
                <span>{active || done ? 'Started' : 'Waiting'}</span>
                Restore job
              </li>
              <li
                className={
                  (status?.completedEntries ?? 0) > 0 ? 'is-done' : 'is-waiting'
                }
              >
                <span>
                  {(status?.totalEntries ?? 0) > 0
                    ? `${status?.completedEntries ?? 0}/${status?.totalEntries ?? 0}`
                    : 'Waiting'}
                </span>
                Saves sent
              </li>
              <li className={done && !status?.error ? 'is-done' : 'is-waiting'}>
                <span>{status?.error ? 'Stopped' : done ? 'Check PS5' : 'Open'}</span>
                Result
              </li>
            </ul>
            {status?.backupPath ? (
              <p className="path">
                <PathLink path={status.backupPath} />
              </p>
            ) : null}
          </div>
        )}
        {error ? <p className="error">{error}</p> : null}
        <div className="btn-row modal-actions">
          {!started ? (
            <button
              className="btn"
              type="button"
              disabled={!runtime || !picked || entryIds.length === 0 || !confirmed}
              onClick={() => setStarted(true)}
            >
              Start upload
            </button>
          ) : null}
          <button className="btn" type="button" onClick={onClose}>
            {done ? 'Close' : 'Cancel'}
          </button>
        </div>
      </section>
    </div>
  )
}

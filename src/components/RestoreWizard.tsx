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
  onClose: () => void
}

function commandFailure(err: unknown): string {
  const message = err instanceof Error ? err.message : String(err)
  if (/not found|unknown command/i.test(message)) {
    return `${message} Restart Velocity Desktop so restore is available.`
  }
  return message
}

export function RestoreWizard({
  console,
  computerName,
  runtime,
  initialPath,
  onClose,
}: RestoreWizardProps) {
  const [runs, setRuns] = useState<BackupRun[]>([])
  const [picked, setPicked] = useState<string | null>(initialPath ?? null)
  const [status, setStatus] = useState<RestoreStatus | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [started, setStarted] = useState(false)
  const timerRef = useRef<number | null>(null)
  const generationRef = useRef<number | null>(null)

  const choices = useMemo(
    () => runs.filter((run) => run.hasManifest),
    [runs],
  )

  useEffect(() => {
    if (!runtime || initialPath) {
      return
    }
    let cancelled = false
    void listBackupRuns()
      .then((items) => {
        if (!cancelled) {
          setRuns(items)
        }
      })
      .catch((err: unknown) => {
        if (!cancelled) {
          setError(commandFailure(err))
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
    void startConsoleRestore(console.id, picked)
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
  }, [console.id, picked, runtime, started])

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
        <h2 id="restore-wizard-title">Upload saves</h2>
        <p className="muted">
          Keep another copy of these saves before uploading (USB or PS+ backup).
          If {console.name} already has the same saves, you may need to remove
          them on the console first. Then open Settings, System, System
          Software, Data Transfer, and select {computerName}. Keep this window
          open. This computer sends the backup.
        </p>
        {!started ? (
          <div className="pair-panel">
            {initialPath ? (
              <p className="path">{initialPath}</p>
            ) : choices.length === 0 ? (
              <p className="muted">No finished backups for this PlayStation yet.</p>
            ) : (
              <select
                className="field"
                value={picked ?? ''}
                onChange={(event) => setPicked(event.target.value || null)}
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
              disabled={!runtime || !picked}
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

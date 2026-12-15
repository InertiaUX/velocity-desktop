import { useEffect, useState } from 'react'
import {
  backupStatus,
  cancelBackup,
  startConsoleBackup,
} from '../lib/core'
import type { BackupStatus, ConsoleRecord } from '../lib/types'

type BackupWizardProps = {
  console: ConsoleRecord
  runtime: boolean
  onClose: () => void
}

export function BackupWizard({ console, runtime, onClose }: BackupWizardProps) {
  const [status, setStatus] = useState<BackupStatus | null>(null)
  const [error, setError] = useState<string | null>(null)

  useEffect(() => {
    if (!runtime) {
      return
    }
    let cancelled = false
    let generation: number | null = null
    void startConsoleBackup(console.id)
      .then((started) => {
        generation = started.generation
        if (cancelled) {
          void cancelBackup(started.generation).catch(() => undefined)
          return
        }
        setStatus(started)
        setError(started.error)
      })
      .catch((err: unknown) => {
        if (!cancelled) {
          setError(err instanceof Error ? err.message : String(err))
        }
      })
    const timer = window.setInterval(() => {
      void backupStatus()
        .then((next) => {
          if (!cancelled) {
            setStatus(next)
            if (next.error) {
              setError(next.error)
            }
          }
        })
        .catch((err: unknown) => {
          if (!cancelled) {
            setError(err instanceof Error ? err.message : String(err))
          }
        })
    }, 400)
    return () => {
      cancelled = true
      window.clearInterval(timer)
      if (generation !== null) {
        void cancelBackup(generation).catch(() => undefined)
      }
    }
  }, [console.id, runtime])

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
        aria-labelledby="backup-wizard-title"
        onClick={(event) => event.stopPropagation()}
      >
        <p className="modal-step">Data Transfer backup</p>
        <h2 id="backup-wizard-title">Backup all saves</h2>
        <p className="muted">
          Leave {console.name} on the home screen. Do not open Data Transfer for this
          backup. Desktop connects to the console itself. If the PS5 asks, press its
          power button once.
        </p>
        <div className="pair-wait" aria-live="polite">
          <p className="pair-wait-status">{status?.phase ?? 'Starting backup…'}</p>
          <ul className="pair-wait-list">
            <li className={active || done ? 'is-done' : 'is-waiting'}>
              <span>{active || done ? 'Started' : 'Waiting'}</span>
              Backup job
            </li>
            <li
              className={
                (status?.totalEntries ?? 0) > 0 || done ? 'is-done' : 'is-waiting'
              }
            >
              <span>
                {(status?.totalEntries ?? 0) > 0
                  ? `${status?.completedEntries ?? 0}/${status?.totalEntries ?? 0}`
                  : 'Waiting'}
              </span>
              Saves
            </li>
            <li className={done && !status?.error ? 'is-done' : 'is-waiting'}>
              <span>{done && !status?.error ? 'Done' : 'Open'}</span>
              Result
            </li>
          </ul>
          {status?.outputDir ? <p className="path">{status.outputDir}</p> : null}
        </div>
        {error ? <p className="error">{error}</p> : null}
        <div className="modal-actions">
          <button className="btn" type="button" onClick={onClose}>
            {done ? 'Close' : 'Cancel'}
          </button>
        </div>
      </section>
    </div>
  )
}

import { useEffect, useRef, useState } from 'react'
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
  const [error, setError] = useState<string | null>(
    runtime ? null : 'Open this window through Velocity Desktop, not a browser tab.',
  )

  const timerRef = useRef<number | null>(null)
  const generationRef = useRef<number | null>(null)

  useEffect(() => {
    if (!runtime) {
      return
    }
    let cancelled = false
    function showFailure(err: unknown) {
      if (cancelled) {
        return
      }
      const message = err instanceof Error ? err.message : String(err)
      setError(
        /not found|unknown command/i.test(message)
          ? `${message} Restart Velocity Desktop so backup is available.`
          : message,
      )
    }
    function stopPolling() {
      if (timerRef.current !== null) {
        window.clearInterval(timerRef.current)
        timerRef.current = null
      }
    }
    void startConsoleBackup(console.id)
      .then((started) => {
        generationRef.current = started.generation
        if (cancelled) {
          void cancelBackup(started.generation).catch(() => undefined)
          return
        }
        setStatus(started)
        if (started.error) {
          setError(started.error)
          return
        }
        timerRef.current = window.setInterval(() => {
          void backupStatus()
            .then((next) => {
              if (cancelled) {
                return
              }
              setStatus(next)
              if (next.error) {
                setError(next.error)
              }
              if (next.done || next.error) {
                stopPolling()
              }
            })
            .catch((err: unknown) => {
              stopPolling()
              showFailure(err)
            })
        }, 400)
      })
      .catch((err: unknown) => {
        showFailure(err)
      })
    return () => {
      cancelled = true
      stopPolling()
      const generation = generationRef.current
      generationRef.current = null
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

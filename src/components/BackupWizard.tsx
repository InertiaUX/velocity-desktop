import { useEffect, useRef, useState } from 'react'
import {
  backupStatus,
  cancelBackup,
  chooseBackupSaves,
  confirmBackupReady,
  finishBackup,
  startConsoleBackup,
} from '../lib/core'
import { PathLink } from './PathLink'
import type { BackupStatus, ConsoleRecord } from '../lib/types'

function PowerCountdown({
  deadlineMs,
  windowMs,
}: {
  deadlineMs: number
  windowMs: number
}) {
  const [now, setNow] = useState(Date.now())
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 200)
    return () => window.clearInterval(timer)
  }, [deadlineMs])
  const left = Math.max(0, deadlineMs - now)
  const seconds = Math.ceil(left / 1000)
  const total = windowMs > 0 ? windowMs : 1
  const fraction = Math.min(1, left / total)
  const radius = 36
  const length = 2 * Math.PI * radius
  return (
    <div className="power-wait">
      <div className="power-ring-wrap" role="timer" aria-label={`${seconds} seconds left`}>
        <svg className="power-ring" viewBox="0 0 88 88" aria-hidden="true">
          <circle className="power-ring-track" cx="44" cy="44" r={radius} />
          <circle
            className="power-ring-value"
            cx="44"
            cy="44"
            r={radius}
            strokeDasharray={length}
            strokeDashoffset={length * (1 - fraction)}
            transform="rotate(-90 44 44)"
          />
        </svg>
        <p className="power-seconds">{seconds}</p>
      </div>
      <p>Press the power button until the PS5 beeps, then let go.</p>
    </div>
  )
}

function formatSize(size: number): string {
  if (size < 1024) {
    return `${size} B`
  }
  if (size < 1024 * 1024) {
    return `${(size / 1024).toFixed(1)} KB`
  }
  return `${(size / (1024 * 1024)).toFixed(1)} MB`
}

type BackupWizardProps = {
  console: ConsoleRecord
  runtime: boolean
  onClose: () => void
}

export function BackupWizard({ console, runtime, onClose }: BackupWizardProps) {
  const [status, setStatus] = useState<BackupStatus | null>(null)
  const [picked, setPicked] = useState<number[]>([])
  const [sending, setSending] = useState(false)
  const [error, setError] = useState<string | null>(
    runtime ? null : 'Open this window through Velocity Desktop, not a browser tab.',
  )

  const timerRef = useRef<number | null>(null)
  const generationRef = useRef<number | null>(null)
  const keepSession = useRef(false)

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
      if (generation !== null && !keepSession.current) {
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
  const choosing = Boolean(status?.awaitingSelection)
  const readyPrompt = Boolean(status?.awaitingReady)
  const powerDeadline = status?.powerDeadlineUnixMs ?? null
  const preparing = Boolean(status?.preparing) && !choosing
  const choices = status?.choices ?? []
  const available = choices.filter((choice) => !choice.downloaded)

  function toggle(id: number) {
    setPicked((current) =>
      current.includes(id) ? current.filter((item) => item !== id) : [...current, id],
    )
  }

  async function ready() {
    const generation = status?.generation
    if (generation === undefined) {
      return
    }
    setSending(true)
    setError(null)
    try {
      const next = await confirmBackupReady(generation)
      setStatus(next)
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setSending(false)
    }
  }

  async function copyIds(ids: number[]) {
    const generation = status?.generation
    if (generation === undefined || ids.length === 0) {
      return
    }
    setSending(true)
    setError(null)
    try {
      const next = await chooseBackupSaves(generation, ids)
      setStatus(next)
      setPicked([])
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setSending(false)
    }
  }

  function copySelected() {
    return copyIds(picked)
  }

  function copyAll() {
    return copyIds(available.map((choice) => choice.id))
  }

  async function finish() {
    const generation = status?.generation
    if (generation === undefined) {
      onClose()
      return
    }
    setSending(true)
    setError(null)
    try {
      const next = await finishBackup(generation)
      setStatus(next)
      keepSession.current = true
      onClose()
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err))
      setSending(false)
    }
  }

  return (
    <div className="modal-backdrop" role="presentation" onClick={onClose}>
      <section
        className="modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby="backup-wizard-title"
        onClick={(event) => event.stopPropagation()}
      >
        <p className="modal-step">Download</p>
        <h2 id="backup-wizard-title">Download saves</h2>
        {readyPrompt || powerDeadline || preparing ? null : (
          <p className="muted">
            Leave {console.name} on the home screen. Do not open Data Transfer on the
            PS5. Desktop lists the saves, then copies the ones you choose.
          </p>
        )}
        {readyPrompt ? (
          <div className="power-wait" aria-live="polite">
            <p>Stand at the PS5 and leave it on the home screen.</p>
            <p>When you are there, choose I'm ready. You will press the power button until it beeps, then let go.</p>
          </div>
        ) : preparing ? (
          <p className="prepare-line" aria-live="polite">
            Preparing to transfer
            <span className="prepare-dots" aria-hidden="true">
              <span>.</span>
              <span>.</span>
              <span>.</span>
            </span>
          </p>
        ) : powerDeadline ? (
          <PowerCountdown deadlineMs={powerDeadline} windowMs={status?.powerWindowMs ?? 0} />
        ) : (
        <div className="pair-wait" aria-live="polite">
          <p className="pair-wait-status">{status?.phase ?? 'Starting download…'}</p>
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
          {status?.outputDir ? (
            <p className="path">
              <PathLink path={status.outputDir} />
            </p>
          ) : null}
        </div>
        )}
        {choosing && choices.length > 0 ? (
          <div className="save-picker">
            <ul className="save-list">
              {choices.map((choice) => (
                <li key={choice.id} className="save-list-item">
                  <label>
                    <input
                      type="checkbox"
                      checked={picked.includes(choice.id)}
                      disabled={choice.downloaded || sending}
                      onChange={() => toggle(choice.id)}
                    />
                    <span className="save-list-name">{choice.title}</span>
                  </label>
                  <span className="save-list-meta">
                    {choice.downloaded ? 'Copied' : choice.owner} · {formatSize(choice.size)}
                  </span>
                </li>
              ))}
            </ul>
          </div>
        ) : null}
        {error ? <p className="error">{error}</p> : null}
        <div className="modal-actions">
          {readyPrompt ? (
            <>
              <button className="btn" type="button" onClick={onClose} disabled={sending}>
                Cancel
              </button>
              <button className="btn" type="button" disabled={sending} onClick={() => void ready()}>
                I'm ready
              </button>
            </>
          ) : choosing ? (
            <>
              {available.length > 0 ? (
                <button
                  className="btn"
                  type="button"
                  disabled={sending}
                  onClick={() =>
                    setPicked((current) =>
                      current.length === available.length
                        ? []
                        : available.map((choice) => choice.id),
                    )
                  }
                >
                  {picked.length === available.length ? 'Clear' : 'Select all'}
                </button>
              ) : null}
              <button
                className="btn"
                type="button"
                disabled={sending || available.length === 0}
                onClick={() => void copyAll()}
              >
                Download all
              </button>
              <button
                className="btn"
                type="button"
                disabled={sending || picked.length === 0}
                onClick={() => void copySelected()}
              >
                Download selected
              </button>
              <button className="btn" type="button" disabled={sending} onClick={() => void finish()}>
                Finish
              </button>
            </>
          ) : (
            <button className="btn" type="button" onClick={onClose}>
              {done ? 'Close' : 'Cancel'}
            </button>
          )}
        </div>
      </section>
    </div>
  )
}

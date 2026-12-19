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
import type { BackupChoice, BackupStatus, ConsoleRecord } from '../lib/types'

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
  if (size < 1024 * 1024 * 1024) {
    return `${(size / (1024 * 1024)).toFixed(1)} MB`
  }
  return `${(size / (1024 * 1024 * 1024)).toFixed(1)} GB`
}

function formatRate(bytesPerSecond: number): string {
  return `${formatSize(bytesPerSecond)}/s`
}

function formatEta(seconds: number): string {
  if (seconds < 60) {
    return `about ${Math.max(1, Math.round(seconds))} seconds left`
  }
  const minutes = Math.round(seconds / 60)
  return minutes === 1 ? 'about 1 minute left' : `about ${minutes} minutes left`
}

function choiceLabel(choice: BackupChoice): string {
  const name = choice.titleName?.trim()
  const id = choice.titleId?.trim()
  return name && id ? `${name} · ${id}` : name || choice.title
}

function choiceMeta(choice: BackupChoice): string {
  const parts = [
    choice.titleName?.trim() ? null : 'Game name not found',
    choice.downloaded ? 'Copied' : choice.owner,
    formatSize(choice.size),
  ].filter((part): part is string => Boolean(part))
  return parts.join(' · ')
}

function nextTransferRate(
  samples: { at: number; bytes: number }[],
  bytes: number,
): { samples: { at: number; bytes: number }[]; rate: number | null } {
  const now = Date.now()
  const next = [...samples, { at: now, bytes }].filter((sample) => now - sample.at <= 4000)
  const first = next[0]
  const last = next[next.length - 1]
  if (first && last && last.at - first.at >= 800 && last.bytes > first.bytes) {
    return { samples: next, rate: ((last.bytes - first.bytes) * 1000) / (last.at - first.at) }
  }
  return { samples: next, rate: null }
}

const DOWNLOAD_HEADROOM = 8 * 1024 * 1024

function selectedSize(choices: BackupChoice[], ids: number[]): number {
  return choices
    .filter((choice) => ids.includes(choice.id) && !choice.downloaded)
    .reduce((total, choice) => total + choice.size, 0)
}

function spaceWarning(path: string | null, needed: number, free: number | null): string | null {
  if (free === null || needed <= 0) {
    return null
  }
  const required = needed + DOWNLOAD_HEADROOM
  if (free >= required) {
    return null
  }
  const folder = path ?? 'this backup folder'
  return `The backup folder ${folder} has ${formatSize(free)} free. These saves need ${formatSize(required)}. Free up space on that drive, or choose a different backup folder that has enough room.`
}

type BackupWizardProps = {
  console: ConsoleRecord
  runtime: boolean
  backupPath: string | null
  onClose: () => void
  onChangeFolder: () => Promise<boolean>
}

export function BackupWizard({
  console,
  runtime,
  backupPath,
  onClose,
  onChangeFolder,
}: BackupWizardProps) {
  const [status, setStatus] = useState<BackupStatus | null>(null)
  const [picked, setPicked] = useState<number[]>([])
  const [sending, setSending] = useState(false)
  const [rate, setRate] = useState<number | null>(null)
  const [error, setError] = useState<string | null>(
    runtime ? null : 'Open this window through Velocity Desktop, not a browser tab.',
  )

  const timerRef = useRef<number | null>(null)
  const generationRef = useRef<number | null>(null)
  const keepSession = useRef(false)
  const samplesRef = useRef<{ at: number; bytes: number }[]>([])

  function applyStatus(next: BackupStatus) {
    setStatus(next)
    const transferring = Boolean(next.transferring) && !next.awaitingSelection && !next.done
    if (!transferring) {
      samplesRef.current = []
      setRate(null)
      return
    }
    const measured = nextTransferRate(samplesRef.current, next.bytesReceived ?? next.bytesWritten ?? 0)
    samplesRef.current = measured.samples
    setRate(measured.rate)
  }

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
        applyStatus(started)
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
              applyStatus(next)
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
  const transferring = Boolean(status?.transferring) && !choosing && !done
  const choices = status?.choices ?? []
  const available = choices.filter((choice) => !choice.downloaded)
  const freeBytes = status?.freeBytes ?? null
  const selectedBytes = selectedSize(choices, picked)
  const allBytes = available.reduce((total, choice) => total + choice.size, 0)
  const selectedWarning = choosing ? spaceWarning(backupPath, selectedBytes, freeBytes) : null
  const allWarning = choosing ? spaceWarning(backupPath, allBytes, freeBytes) : null
  const received = status?.bytesReceived ?? status?.bytesWritten ?? 0
  const total = status?.bytesTotal ?? null
  const percent =
    total && total > 0 ? Math.min(100, Math.round((received / total) * 100)) : null
  const etaSeconds =
    rate && total && total > received ? (total - received) / rate : null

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
      applyStatus(next)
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
      applyStatus(next)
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

  async function changeFolder() {
    const generation = status?.generation
    setSending(true)
    setError(null)
    try {
      const changed = await onChangeFolder()
      if (!changed) {
        return
      }
      if (generation !== undefined) {
        await cancelBackup(generation).catch(() => undefined)
      }
      keepSession.current = true
      onClose()
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setSending(false)
    }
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
      applyStatus(next)
      keepSession.current = true
      onClose()
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err))
      setSending(false)
    }
  }

  const transferBits = [
    total && total > 0 ? `${formatSize(received)} of ${formatSize(total)}` : `${formatSize(received)} received`,
    percent !== null ? `${percent}%` : null,
    rate ? formatRate(rate) : null,
    etaSeconds !== null ? formatEta(etaSeconds) : null,
  ].filter((item): item is string => Boolean(item))

  return (
    <div className="modal-backdrop" role="presentation" onClick={onClose}>
      <section
        className="modal modal-download"
        role="dialog"
        aria-modal="true"
        aria-labelledby="backup-wizard-title"
        onClick={(event) => event.stopPropagation()}
      >
        <div className="modal-download-head">
          <p className="modal-step">Download</p>
          <h2 id="backup-wizard-title">Download saves</h2>
          {readyPrompt || powerDeadline || preparing ? null : (
            <p className="muted">
              Leave {console.name} on the home screen. Do not open Data Transfer on the
              PS5. Desktop lists the saves, then copies the ones you choose.
            </p>
          )}
        </div>
        <div className="modal-scroll">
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
          {transferring ? (
            <div className="transfer-wait" aria-live="polite">
              <div className="transfer-wait-head">
                <span className="loading-mark" aria-hidden="true" />
                <p>
                  {status?.currentFile
                    ? `Still downloading ${status.currentFile}`
                    : 'Still downloading'}
                </p>
              </div>
              <div
                className={total && total > 0 ? 'transfer-bar' : 'transfer-bar is-indeterminate'}
                role="progressbar"
                aria-valuemin={0}
                aria-valuemax={100}
                aria-valuenow={percent ?? undefined}
                aria-label="Download progress"
              >
                <div
                  className="transfer-bar-value"
                  style={percent !== null ? { width: `${percent}%` } : undefined}
                />
              </div>
              <p className="transfer-meta">{transferBits.join(' · ')}</p>
            </div>
          ) : null}
          {choosing ? (
            <div className="download-space">
              <p className="path">
                {backupPath ? <PathLink path={backupPath} /> : 'No backup folder chosen yet.'}
              </p>
              <p className="muted">
                {freeBytes !== null ? `${formatSize(freeBytes)} free on this drive.` : 'Checking free space…'}
                {allBytes > 0 ? ` Remaining saves need ${formatSize(allBytes + DOWNLOAD_HEADROOM)}.` : ''}
                {picked.length > 0 ? ` Selected saves need ${formatSize(selectedBytes + DOWNLOAD_HEADROOM)}.` : ''}
              </p>
              {selectedWarning || allWarning ? (
                <p className="error">
                  {selectedWarning ?? allWarning}
                </p>
              ) : null}
            </div>
          ) : null}
          {choosing && choices.length > 0 ? (
            <div className="save-picker">
              {available.length > 0 ? (
                <label className="check-row">
                  <input
                    type="checkbox"
                    checked={picked.length === available.length}
                    disabled={sending}
                    onChange={(event) => setPicked(event.target.checked ? available.map((choice) => choice.id) : [])}
                  />
                  Select all
                </label>
              ) : null}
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
                      <span className="save-list-name">{choiceLabel(choice)}</span>
                    </label>
                    <span className="save-list-meta">{choiceMeta(choice)}</span>
                  </li>
                ))}
              </ul>
            </div>
          ) : null}
          {error ? <p className="error">{error}</p> : null}
        </div>
        <div className="btn-row modal-actions">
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
                disabled={sending}
                onClick={() => void changeFolder()}
              >
                Change folder
              </button>
              <button
                className="btn"
                type="button"
                disabled={sending || available.length === 0 || Boolean(allWarning)}
                onClick={() => void copyAll()}
              >
                Download all
              </button>
              <button
                className="btn"
                type="button"
                disabled={sending || picked.length === 0 || Boolean(selectedWarning)}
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

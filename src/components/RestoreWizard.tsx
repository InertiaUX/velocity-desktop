import { useEffect, useMemo, useRef, useState } from 'react'
import {
  cancelRestore,
  listBackupRuns,
  listUploadFolderFiles,
  pickFile,
  pickFolder,
  restoreStatus,
  startConsoleRestore,
  startSingleSaveRestore,
} from '../lib/core'
import { PathLink } from './PathLink'
import type { BackupRun, ConsoleRecord, Ps5Title, Ps5User, RestoreStatus } from '../lib/types'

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
  const [localFiles, setLocalFiles] = useState<string[]>([])
  const [folderChoices, setFolderChoices] = useState<string[]>([])
  const [titleId, setTitleId] = useState('')
  const [userId, setUserId] = useState('')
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

  const knownUsers = useMemo(() => {
    const seen = new Map<string, Ps5User>()
    for (const run of runs) {
      for (const user of run.users) {
        if (!seen.has(user.userId)) seen.set(user.userId, user)
      }
    }
    return Array.from(seen.values())
  }, [runs])

  const knownTitles = useMemo(() => {
    const seen = new Map<string, Ps5Title>()
    for (const run of runs) {
      for (const title of run.titles ?? []) {
        const existing = seen.get(title.titleId)
        if (!existing || (!existing.titleName && title.titleName)) {
          seen.set(title.titleId, title)
        }
      }
    }
    return Array.from(seen.values()).sort((a, b) =>
      (a.titleName || a.titleId).localeCompare(b.titleName || b.titleId),
    )
  }, [runs])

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
    if (!runtime || !started || (!picked && localFiles.length === 0)) {
      return
    }
    let cancelled = false
    function stopPolling() {
      if (timerRef.current !== null) {
        window.clearInterval(timerRef.current)
        timerRef.current = null
      }
    }
    const startPromise = localFiles.length > 0
      ? startSingleSaveRestore(console.id, localFiles, titleId.trim(), userId.trim())
      : startConsoleRestore(console.id, picked as string, entryIds)
    void startPromise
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
  }, [console.id, picked, localFiles, titleId, userId, runtime, started, entryIds])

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
  const selectedGames = localFiles.length > 0
    ? (titleId.trim() ? [titleId.trim().toUpperCase()] : [])
    : Array.from(new Set(
        pickedRun?.saves
          .filter((save) => entryIds.includes(save.id))
          .map((save) => save.titleName?.trim() || save.titleId || save.title) ?? [],
      ))
  const gameNotice = selectedGames.length === 0
    ? 'the selected game'
    : selectedGames.map((name) => `“${name}”`).join(', ')
  const localTitleValid = /^(PPSA|CUSA)\d{5}$/i.test(titleId.trim())
  const localUserValid = /^[0-9a-f]{8}$/i.test(userId.trim())
  const canStart = localFiles.length > 0
    ? Boolean(runtime && localTitleValid && localUserValid && confirmed)
    : Boolean(runtime && picked && entryIds.length > 0 && confirmed)

  async function handlePickLocalFile(kind: 'file' | 'folder') {
    try {
      const selected = kind === 'folder'
        ? await pickFolder('Choose a save folder to upload')
        : await pickFile('Choose a save file to upload')
      if (!selected) return
      if (kind === 'folder') {
        const files = await listUploadFolderFiles(selected)
        if (files.length === 1) {
          setLocalFiles((current) => (current.includes(files[0]) ? current : [...current, files[0]]))
          setFolderChoices([])
        } else {
          setFolderChoices(files)
        }
      } else {
        setLocalFiles((current) => (current.includes(selected) ? current : [...current, selected]))
      }
      setPicked(null)
      setEntryIds([])
      setError(null)
      if (!titleId.trim()) {
        const titleMatch = selected.match(/(PPSA|CUSA)\d{5}/i)
        if (titleMatch) {
          setTitleId(titleMatch[0].toUpperCase())
        }
      }
      if (!userId.trim()) {
        const userMatch = selected.match(/user[\\/]home[\\/]([0-9a-f]{8})[\\/]/i)
        if (userMatch) {
          setUserId(userMatch[1].toLowerCase())
        }
      }
    } catch (err: unknown) {
      setError(commandFailure(err))
    }
  }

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
          {selectionMode === 'single-save' ? 'Upload save files' : 'Upload saves'}
        </h2>
        <p className="muted">
          {selectionMode === 'single-save'
            ? `Upload will not work unless you delete the saves for ${gameNotice} on the PlayStation first. If those saves are still on the console, the upload will not work.`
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
              <div className="stack">
                <fieldset className="stack">
                  <legend>1. Choose save files or folders</legend>
                  <div className="btn-row">
                    <button
                      className="btn"
                      type="button"
                      disabled={!runtime}
                      onClick={() => void handlePickLocalFile('file')}
                    >
                      Add save file
                    </button>
                    <button
                      className="btn"
                      type="button"
                      disabled={!runtime}
                      onClick={() => void handlePickLocalFile('folder')}
                    >
                      Add save folder
                    </button>
                    {localFiles.length > 0 || folderChoices.length > 0 ? (
                      <button
                        className="btn btn-small"
                        type="button"
                        onClick={() => {
                          setLocalFiles([])
                          setFolderChoices([])
                          setError(null)
                        }}
                      >
                        Clear all
                      </button>
                    ) : null}
                  </div>
                  {folderChoices.length > 0 ? (
                    <div className="stack">
                      <span className="muted">Select the saves to upload from this folder:</span>
                      <label className="check-row">
                        <input
                          type="checkbox"
                          checked={folderChoices.every((file) => localFiles.includes(file))}
                          onChange={(event) => {
                            if (event.target.checked) {
                              setLocalFiles((current) => {
                                const next = new Set(current)
                                for (const file of folderChoices) next.add(file)
                                return Array.from(next)
                              })
                            } else {
                              setLocalFiles((current) =>
                                current.filter((item) => !folderChoices.includes(item)),
                              )
                            }
                            setError(null)
                          }}
                        />
                        Select all
                      </label>
                      {folderChoices.map((filePath) => {
                        const shortName = filePath.split(/[\\/]/).pop() || filePath
                        const checked = localFiles.includes(filePath)
                        return (
                          <label className="check-row" key={filePath} title={filePath}>
                            <input
                              type="checkbox"
                              checked={checked}
                              onChange={(event) => {
                                setLocalFiles((current) =>
                                  event.target.checked
                                    ? (current.includes(filePath) ? current : [...current, filePath])
                                    : current.filter((item) => item !== filePath),
                                )
                                setError(null)
                              }}
                            />
                            <span className="path">{shortName}</span>
                          </label>
                        )
                      })}
                    </div>
                  ) : localFiles.length > 0 ? (
                    <div className="stack">
                      {localFiles.map((filePath) => {
                        const shortName = filePath.split(/[\\/]/).pop() || filePath
                        return (
                          <div className="btn-row" key={filePath} style={{ justifyContent: 'space-between' }}>
                            <span className="path" title={filePath}>{shortName}</span>
                            <button
                              className="btn btn-small"
                              type="button"
                              onClick={() => {
                                setLocalFiles((current) => current.filter((item) => item !== filePath))
                                setError(null)
                              }}
                            >
                              Remove
                            </button>
                          </div>
                        )
                      })}
                    </div>
                  ) : (
                    <p className="muted">Add one or more save files (or pick a folder to choose saves from) for the same game and user.</p>
                  )}
                </fieldset>
                {localFiles.length > 0 ? (
                  <fieldset className="stack">
                    <legend>2. Target game and PS5 user</legend>
                    {knownTitles.length > 0 ? (
                      <label className="stack">
                        <span>Game (from your downloads)</span>
                        <select
                          className="field"
                          value={knownTitles.some((item) => item.titleId === titleId.trim().toUpperCase()) ? titleId.trim().toUpperCase() : ''}
                          onChange={(event) => {
                            if (event.target.value) setTitleId(event.target.value)
                            setError(null)
                          }}
                        >
                          <option value="">Choose a game</option>
                          {knownTitles.map((item) => (
                            <option key={item.titleId} value={item.titleId}>
                              {item.titleName ? `${item.titleName} · ${item.titleId}` : item.titleId}
                            </option>
                          ))}
                        </select>
                      </label>
                    ) : null}
                    <label className="stack">
                      <span>Title ID (required, e.g. PPSA01234 or CUSA00000)</span>
                      <input
                        className="field"
                        type="text"
                        value={titleId}
                        onChange={(event) => {
                          setTitleId(event.target.value.toUpperCase())
                          setError(null)
                        }}
                        placeholder="PPSA01234"
                        maxLength={9}
                      />
                    </label>
                    {knownUsers.length > 0 ? (
                      <label className="stack">
                        <span>PS5 user (from your downloads)</span>
                        <select
                          className="field"
                          value={knownUsers.some((user) => user.userId === userId) ? userId : ''}
                          onChange={(event) => {
                            if (event.target.value) setUserId(event.target.value)
                            setError(null)
                          }}
                        >
                          <option value="">Choose a user</option>
                          {knownUsers.map((user) => (
                            <option key={user.userId} value={user.userId}>
                              {user.name} · {user.userId}
                            </option>
                          ))}
                        </select>
                      </label>
                    ) : null}
                    <label className="stack">
                      <span>PS5 user ID (required, 8 hex characters)</span>
                      <input
                        className="field"
                        type="text"
                        value={userId}
                        onChange={(event) => {
                          setUserId(event.target.value)
                          setError(null)
                        }}
                        placeholder="Pick a user above"
                        maxLength={8}
                      />
                    </label>
                  </fieldset>
                ) : null}
                {localFiles.length === 0 && runsLoading ? (
                  <p className="muted">Loading saves from backups…</p>
                ) : localFiles.length === 0 && choices.some((run) => run.saves.length > 0) ? (
                  <fieldset className="stack">
                    <legend>Or choose saves from a finished backup</legend>
                    {choices.flatMap((run) => run.saves.map((save) => {
                      const checked = picked === run.path && entryIds.includes(save.id)
                      return (
                        <label className="check-row" key={`${run.path}:${save.id}`}>
                          <input
                            type="checkbox"
                            checked={checked}
                            onChange={(event) => {
                              setLocalFiles([])
                              if (picked !== run.path) {
                                setPicked(run.path)
                                setEntryIds(event.target.checked ? [save.id] : [])
                              } else {
                                setEntryIds((current) =>
                                  event.target.checked
                                    ? [...current, save.id]
                                    : current.filter((id) => id !== save.id),
                                )
                              }
                              setError(null)
                            }}
                          />
                          {save.titleName || 'Game name not found'} · {save.titleId || save.title} · {save.owner} · {formatSize(save.size)} · {run.consoleId} · {run.stamp}
                        </label>
                      )
                    }))}
                  </fieldset>
                ) : null}
              </div>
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
                    <label className="check-row">
                      <input
                        type="checkbox"
                        checked={pickedRun.saves.length > 0 && pickedRun.saves.every((save) => entryIds.includes(save.id))}
                        onChange={(event) => {
                          setEntryIds(event.target.checked ? pickedRun.saves.map((save) => save.id) : [])
                        }}
                      />
                      Select all
                    </label>
                    {pickedRun.saves.map((save) => (
                      <label className="check-row" key={save.id}>
                        <input type="checkbox" checked={entryIds.includes(save.id)} onChange={(event) => { setEntryIds((current) => event.target.checked ? [...current, save.id] : current.filter((id) => id !== save.id)) }} />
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
              disabled={!canStart}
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

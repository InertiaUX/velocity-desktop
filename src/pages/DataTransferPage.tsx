import { useEffect, useMemo, useState } from 'react'
import { BackupWizard } from '../components/BackupWizard'
import { EmptyState } from '../components/EmptyState'
import { Loading } from '../components/Loading'
import { PathLink } from '../components/PathLink'
import { RestoreWizard } from '../components/RestoreWizard'
import { backupFolderSpace, listBackupRuns, pickFolder } from '../lib/core'
import type { BackupRun } from '../lib/types'
import { useDesktop } from '../state/context'

const DEFAULT_COMPUTER_NAME = 'Velocity Pairing'

function formatFree(size: number): string {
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

export function DataTransferPage() {
  const { status, runtime, consoles, saveSettings } = useDesktop()
  const backupPath = status?.settings.backupPath
  const computerName = status?.settings.pairingHostName?.trim() || DEFAULT_COMPUTER_NAME
  const [nameDraft, setNameDraft] = useState(computerName)
  const [runs, setRuns] = useState<BackupRun[]>([])
  const [error, setError] = useState<string | null>(null)
  const [busyName, setBusyName] = useState(false)
  const [loading, setLoading] = useState(runtime)
  const [flow, setFlow] = useState<'download' | 'upload' | null>(null)
  const [consoleId, setConsoleId] = useState<string | null>(null)
  const [downloadOpen, setDownloadOpen] = useState(false)
  const [uploadPath, setUploadPath] = useState<string | null>(null)
  const [uploadOpen, setUploadOpen] = useState(false)
  const [uploadMode, setUploadMode] = useState<'backup' | 'single-save'>('backup')
  const [freeBytes, setFreeBytes] = useState<number | null>(null)
  const queryKey = `${runtime}:${status?.backupCount ?? 0}`
  const [seenQuery, setSeenQuery] = useState(queryKey)
  if (seenQuery !== queryKey) {
    setSeenQuery(queryKey)
    setLoading(runtime)
  }

  const paired = useMemo(
    () =>
      consoles.filter(
        (console) => console.kind === 'playstation' && console.linkState === 'linked',
      ),
    [consoles],
  )
  const chosen = paired.find((console) => console.id === consoleId) ?? paired[0] ?? null

  useEffect(() => {
    setNameDraft(computerName)
  }, [computerName])

  useEffect(() => {
    if (!runtime || !backupPath) {
      setFreeBytes(null)
      return
    }
    let cancelled = false
    void backupFolderSpace()
      .then((bytes) => {
        if (!cancelled) {
          setFreeBytes(bytes)
        }
      })
      .catch(() => {
        if (!cancelled) {
          setFreeBytes(null)
        }
      })
    return () => {
      cancelled = true
    }
  }, [runtime, backupPath, downloadOpen])

  useEffect(() => {
    if (!runtime) {
      return
    }
    let cancelled = false
    void listBackupRuns()
      .then((items) => {
        if (!cancelled) {
          setRuns(items)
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
  }, [runtime, status?.backupCount])

  async function renameComputer() {
    if (!runtime || !status) {
      return
    }
    setBusyName(true)
    setError(null)
    try {
      await saveSettings({
        libraryPath: status.settings.libraryPath,
        backupPath: status.settings.backupPath,
        pairingApiUrl: status.settings.pairingApiUrl,
        autoUpdate: status.settings.autoUpdate,
        pairingHostName: nameDraft.trim(),
      })
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setBusyName(false)
    }
  }

  return (
    <div className="stack">
      <header className="page-header">
        <h1>Data Transfer</h1>
        <p className="muted">
          Download saves from a paired PlayStation, or upload a finished backup
          back to one. The PlayStation lists this computer by the name below.
        </p>
      </header>
      {error ? <p className="error">{error}</p> : null}

      <section className="panel">
        <h2>This computer</h2>
        <form
          className="field-row"
          onSubmit={(event) => {
            event.preventDefault()
            void renameComputer()
          }}
        >
          <input
            className="field"
            value={nameDraft}
            onChange={(event) => setNameDraft(event.target.value)}
            disabled={!runtime || busyName}
            aria-label="This computer"
            maxLength={32}
          />
          <button className="btn" type="submit" disabled={!runtime || busyName || nameDraft.trim() === ''}>
            {busyName ? 'Saving…' : 'Rename'}
          </button>
        </form>
      </section>

      <section className="panel">
        <h2>Move saves</h2>
        {paired.length === 0 ? (
          <p className="muted">Pair a PlayStation on Consoles before moving saves.</p>
        ) : (
          <div className="btn-row">
            <button className="btn" type="button" onClick={() => setFlow('download')}>
              Download
            </button>
            <button className="btn" type="button" onClick={() => setFlow('upload')}>
              Upload
            </button>
          </div>
        )}
      </section>

      {flow && chosen ? (
        <div className="modal-backdrop" role="presentation" onClick={() => setFlow(null)}>
        <section className="modal" role="dialog" aria-modal="true" aria-labelledby="transfer-flow-title" onClick={(event) => event.stopPropagation()}>
          <h2 id="transfer-flow-title">{flow === 'download' ? 'Download' : 'Upload'}</h2>
          <label className="field">
            PlayStation
            <select
              value={chosen.id}
              onChange={(event) => setConsoleId(event.target.value)}
              aria-label="PlayStation"
            >
              {paired.map((console) => (
                <option key={console.id} value={console.id}>
                  {console.name}
                </option>
              ))}
            </select>
          </label>
          {flow === 'download' ? (
            <>
              <p className="muted">
                Leave {chosen.name} on the home screen. Desktop connects, lists the
                saves, and copies the ones you choose.
              </p>
              <p className="path">
                {backupPath ? (
                  <PathLink path={backupPath} />
                ) : (
                  'Choose a backup folder in Settings first.'
                )}
              </p>
              {backupPath && freeBytes !== null ? (
                <p className="muted">{formatFree(freeBytes)} free on this drive.</p>
              ) : null}
              {backupPath && freeBytes === 0 ? (
                <p className="error">
                  The backup folder has no free space. Free up space on that drive, or choose a
                  different backup folder that has enough room.
                </p>
              ) : null}
              <button
                className="btn"
                type="button"
                disabled={!runtime || !backupPath || freeBytes === 0}
                onClick={() => { setFlow(null); setDownloadOpen(true) }}
              >
                Start download
              </button>
            </>
          ) : (
            <>
              <p className="muted">
                On {chosen.name}, open Settings, System, System Software, Data Transfer, and select {computerName}. You can upload a finished backup or choose one save file from this device. Velocity shows the save replacement warning before anything is sent.
              </p>
              <div className="btn-row">
                <button
                  className="btn"
                  type="button"
                  disabled={!runtime}
                  onClick={() => {
                    setFlow(null)
                    setUploadPath(null)
                    setUploadMode('backup')
                    setUploadOpen(true)
                  }}
                >
                  Choose a backup
                </button>
                <button
                  className="btn"
                  type="button"
                  disabled={!runtime}
                  onClick={() => {
                    setFlow(null)
                    setUploadPath(null)
                    setUploadMode('single-save')
                    setUploadOpen(true)
                  }}
                >
                  Choose save files
                </button>
              </div>
            </>
          )}
          <div className="btn-row modal-actions">
            <button className="btn" type="button" onClick={() => setFlow(null)}>Close</button>
          </div>
        </section>
        </div>
      ) : null}

      <section className="panel">
        <h2>Backup folder</h2>
        <p className="path">
          {backupPath ? (
            <PathLink path={backupPath} />
          ) : (
            'No backup folder chosen yet.'
          )}
        </p>
        <button
          className="btn"
          type="button"
          disabled={!runtime || busyName}
          onClick={() => {
            void pickFolder('Choose backup folder').then((selected) => {
              if (!selected || !status) {
                return
              }
              void saveSettings({
                libraryPath: status.settings.libraryPath,
                backupPath: selected,
              }).catch((err: unknown) => {
                setError(err instanceof Error ? err.message : String(err))
              })
            })
          }}
        >
          Change backup folder
        </button>
      </section>

      {loading ? <Loading label="Looking for backups." /> : null}
      {!loading && runs.length === 0 ? (
        <EmptyState
          title="No backups yet"
          body="Pair a PlayStation, then download its saves. Finished backups show up here and can be uploaded."
        />
      ) : runs.length > 0 ? (
        <section className="panel">
          <h2>Recent backups</h2>
          <ul className="pair-wait-list">
            {runs.map((run) => (
              <li key={`${run.consoleId}-${run.stamp}`} className={run.hasManifest ? 'is-done' : 'is-waiting'}>
                <span>{run.hasManifest ? 'Ready' : 'Partial'}</span>
                <span className="path">
                  {run.consoleId} · {run.stamp}
                </span>
                <span className="muted">
                  <PathLink path={run.path} />
                </span>
                <span className="muted">
                  Local users: {run.users.length > 0
                    ? run.users.map((user) => `${user.name} (${user.userId})`).join(', ')
                    : 'none listed'}
                </span>
                {run.hasManifest ? (
                  <button
                    className="btn btn-small"
                    type="button"
                    disabled={!runtime || paired.length === 0}
                    onClick={() => {
                      setFlow(null)
                      setConsoleId(
                        paired.find((console) => console.id === run.consoleId)?.id ??
                          paired[0]?.id ??
                          null,
                      )
                      setUploadPath(run.path)
                      setUploadMode('backup')
                      setUploadOpen(true)
                    }}
                  >
                    Upload
                  </button>
                ) : null}
              </li>
            ))}
          </ul>
        </section>
      ) : null}

      {downloadOpen && chosen ? (
        <BackupWizard
          key={chosen.id}
          console={chosen}
          runtime={Boolean(runtime)}
          backupPath={backupPath ?? null}
          onClose={() => setDownloadOpen(false)}
          onChangeFolder={async () => {
            const selected = await pickFolder('Choose backup folder')
            if (!selected || !status) {
              return false
            }
            await saveSettings({
              libraryPath: status.settings.libraryPath,
              backupPath: selected,
            })
            return true
          }}
        />
      ) : null}
      {uploadOpen && chosen ? (
        <RestoreWizard
          key={`${chosen.id}-${uploadPath ?? 'pick'}-${uploadMode}`}
          console={chosen}
          computerName={computerName}
          runtime={Boolean(runtime)}
          initialPath={uploadPath}
          selectionMode={uploadMode}
          onClose={() => {
            setUploadOpen(false)
            setUploadPath(null)
          }}
        />
      ) : null}
    </div>
  )
}

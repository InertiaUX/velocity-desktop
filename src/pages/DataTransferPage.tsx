import { useEffect, useMemo, useState } from 'react'
import { BackupWizard } from '../components/BackupWizard'
import { EmptyState } from '../components/EmptyState'
import { Loading } from '../components/Loading'
import { PathLink } from '../components/PathLink'
import { RestoreWizard } from '../components/RestoreWizard'
import { listBackupRuns, pickFolder } from '../lib/core'
import type { BackupRun } from '../lib/types'
import { useDesktop } from '../state/context'

const DEFAULT_COMPUTER_NAME = 'Velocity Pairing'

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
        <section className="panel">
          <h2>{flow === 'download' ? 'Download' : 'Upload'}</h2>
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
              <button
                className="btn"
                type="button"
                disabled={!runtime || !backupPath}
                onClick={() => setDownloadOpen(true)}
              >
                Start download
              </button>
            </>
          ) : (
            <>
              <p className="muted">
                On {chosen.name}, open Settings, System, System Software, Data
                Transfer, and select {computerName}.
              </p>
              <button className="btn" type="button" disabled={!runtime} onClick={() => setUploadOpen(true)}>
                Choose a backup
              </button>
            </>
          )}
        </section>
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
                {run.hasManifest ? (
                  <button
                    className="btn btn-small"
                    type="button"
                    disabled={!runtime || paired.length === 0}
                    onClick={() => {
                      setFlow('upload')
                      setConsoleId(
                        paired.find((console) => console.id === run.consoleId)?.id ??
                          paired[0]?.id ??
                          null,
                      )
                      setUploadPath(run.path)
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
          onClose={() => setDownloadOpen(false)}
        />
      ) : null}
      {uploadOpen && chosen ? (
        <RestoreWizard
          key={`${chosen.id}-${uploadPath ?? 'pick'}`}
          console={chosen}
          computerName={computerName}
          runtime={Boolean(runtime)}
          initialPath={uploadPath}
          onClose={() => {
            setUploadOpen(false)
            setUploadPath(null)
          }}
        />
      ) : null}
    </div>
  )
}

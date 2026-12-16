import { FormEvent, useState } from 'react'
import { Loading } from '../components/Loading'
import { PathLink } from '../components/PathLink'
import { pickFolder } from '../lib/core'
import { reportIssue } from '../lib/support'
import { checkForUpdate } from '../lib/updates'
import { useDesktop } from '../state/context'

export function SettingsPage() {
  const { runtime, status, saveSettings } = useDesktop()
  const [busy, setBusy] = useState<'library' | 'backup' | 'api' | 'update' | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [updateNote, setUpdateNote] = useState<string | null>(null)
  const [apiUrl, setApiUrl] = useState<string | null>(null)

  const apiUrlValue = apiUrl ?? status?.settings.pairingApiUrl ?? 'https://api.vty.dev'

  async function choose(kind: 'library' | 'backup') {
    if (!runtime || !status) {
      return
    }
    setBusy(kind)
    setError(null)
    try {
      const selected = await pickFolder(
        kind === 'library' ? 'Choose save library folder' : 'Choose backup folder',
      )
      if (!selected) {
        return
      }
      await saveSettings({
        libraryPath: kind === 'library' ? selected : status.settings.libraryPath,
        backupPath: kind === 'backup' ? selected : status.settings.backupPath,
      })
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setBusy(null)
    }
  }

  async function saveApi(event: FormEvent) {
    event.preventDefault()
    if (!runtime) {
      return
    }
    setBusy('api')
    setError(null)
    try {
      await saveSettings({
        libraryPath: status?.settings.libraryPath ?? null,
        backupPath: status?.settings.backupPath ?? null,
        pairingApiUrl: apiUrlValue.trim(),
      })
      setApiUrl(null)
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setBusy(null)
    }
  }

  return (
    <div className="stack">
      <header className="page-header">
        <h1>Settings</h1>
        <p className="muted">
          Local folders, pairing, and desktop core paths. Save files stay in
          folders you choose.
        </p>
      </header>
      {error ? <p className="error">{error}</p> : null}
      <section className="panel">
        <h2>Library folder</h2>
        <p className="path">
          {status?.settings.libraryPath ? (
            <PathLink path={status.settings.libraryPath} />
          ) : (
            'Not chosen yet'
          )}
        </p>
        <button
          className="btn"
          type="button"
          disabled={!runtime || busy !== null}
          onClick={() => void choose('library')}
        >
          {busy === 'library' ? 'Choosing…' : 'Choose library folder'}
        </button>
      </section>
      <section className="panel">
        <h2>Backup folder</h2>
        <p className="path">
          {status?.settings.backupPath ? (
            <PathLink path={status.settings.backupPath} />
          ) : (
            'Not chosen yet'
          )}
        </p>
        <button
          className="btn"
          type="button"
          disabled={!runtime || busy !== null}
          onClick={() => void choose('backup')}
        >
          {busy === 'backup' ? 'Choosing…' : 'Choose backup folder'}
        </button>
      </section>
      <section className="panel">
        <h2>Pairing API</h2>
        <p className="muted">
          Pairing sends the handshake to the Velocity API and waits for session
          keys. No token is saved on this computer.
        </p>
        <form className="field" onSubmit={(event) => void saveApi(event)}>
          <label htmlFor="pairing-api-url">API URL</label>
          <input
            id="pairing-api-url"
            type="url"
            value={apiUrlValue}
            disabled={!runtime || busy !== null}
            onChange={(event) => setApiUrl(event.target.value)}
          />
          <div className="row-actions">
            <button className="btn" type="submit" disabled={!runtime || busy !== null}>
              {busy === 'api' ? 'Saving…' : 'Save API settings'}
            </button>
          </div>
        </form>
      </section>
      <section className="panel">
        <h2>Updates</h2>
        <p className="muted">
          Version {status?.appVersion ?? 'unavailable'}. Automatic updates are
          on unless you turn them off.
        </p>
        <label className="check-row">
          <input
            type="checkbox"
            checked={status?.settings.autoUpdate !== false}
            disabled={!runtime || busy !== null}
            onChange={(event) => {
              if (!status) {
                return
              }
              void saveSettings({
                libraryPath: status.settings.libraryPath,
                backupPath: status.settings.backupPath,
                pairingApiUrl: status.settings.pairingApiUrl,
                autoUpdate: event.target.checked,
              }).catch((err: unknown) => {
                setError(err instanceof Error ? err.message : String(err))
              })
            }}
          />
          Install updates automatically
        </label>
        <button
          className="btn"
          type="button"
          disabled={!runtime || busy !== null}
          onClick={() => {
            setBusy('update')
            setUpdateNote(null)
            void checkForUpdate(true)
              .then((message) => setUpdateNote(message))
              .catch((err: unknown) => {
                setError(err instanceof Error ? err.message : String(err))
              })
              .finally(() => setBusy(null))
          }}
        >
          Check for updates
        </button>
        {busy === 'update' ? <Loading label="Checking for an update." /> : null}
        {updateNote ? <p className="muted">{updateNote}</p> : null}
      </section>
      <section className="panel">
        <h2>Issues</h2>
        <p className="muted">
          Send a problem to the Velocity Desktop GitHub repository. The version
          is included so it is easier to tell what you were running.
        </p>
        <button
          className="btn"
          type="button"
          onClick={() => void reportIssue(status?.appVersion ?? '')}
        >
          Report an issue
        </button>
      </section>
      <section className="panel">
        <h2>Desktop core</h2>
        <dl className="meta-list">
          <div>
            <dt>App data</dt>
            <dd>
              {status?.dataDir ? <PathLink path={status.dataDir} /> : 'Unavailable'}
            </dd>
          </div>
          <div>
            <dt>Database</dt>
            <dd>
              {status?.dbPath ? <PathLink path={status.dbPath} /> : 'Unavailable'}
            </dd>
          </div>
          <div>
            <dt>Version</dt>
            <dd>{status?.appVersion ?? 'Unavailable'}</dd>
          </div>
        </dl>
      </section>
    </div>
  )
}

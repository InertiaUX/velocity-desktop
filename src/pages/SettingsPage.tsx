import { FormEvent, useState } from 'react'
import { pickFolder } from '../lib/core'
import { useDesktop } from '../state/context'

export function SettingsPage() {
  const { runtime, status, saveSettings } = useDesktop()
  const [busy, setBusy] = useState<'library' | 'backup' | 'api' | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [apiUrl, setApiUrl] = useState<string | null>(null)
  const [apiToken, setApiToken] = useState('')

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
        pairingApiToken: apiToken.trim() ? apiToken.trim() : undefined,
      })
      setApiUrl(null)
      setApiToken('')
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setBusy(null)
    }
  }

  async function clearApiToken() {
    if (!runtime) {
      return
    }
    setBusy('api')
    setError(null)
    try {
      await saveSettings({
        libraryPath: status?.settings.libraryPath ?? null,
        backupPath: status?.settings.backupPath ?? null,
        pairingApiToken: '',
      })
      setApiToken('')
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
        <p className="path">{status?.settings.libraryPath ?? 'Not chosen yet'}</p>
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
        <p className="path">{status?.settings.backupPath ?? 'Not chosen yet'}</p>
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
          Pairing sends the handshake to the Velocity API. A velocity-engine
          worker for that PlayStation claims the job and returns the session
          keys. Save the API submit token here. The token stays on this
          computer and is not shown again.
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
          <label htmlFor="pairing-api-token">Submit token</label>
          <input
            id="pairing-api-token"
            type="password"
            autoComplete="off"
            placeholder={
              status?.settings.pairingApiTokenSet
                ? 'Token saved'
                : 'Paste the submit token'
            }
            value={apiToken}
            disabled={!runtime || busy !== null}
            onChange={(event) => setApiToken(event.target.value)}
          />
          <div className="row-actions">
            <button className="btn" type="submit" disabled={!runtime || busy !== null}>
              {busy === 'api' ? 'Saving…' : 'Save API settings'}
            </button>
            <button
              className="btn"
              type="button"
              disabled={!runtime || busy !== null || !status?.settings.pairingApiTokenSet}
              onClick={() => void clearApiToken()}
            >
              Clear token
            </button>
          </div>
        </form>
      </section>
      <section className="panel">
        <h2>Desktop core</h2>
        <dl className="meta-list">
          <div>
            <dt>App data</dt>
            <dd>{status?.dataDir ?? 'Unavailable'}</dd>
          </div>
          <div>
            <dt>Database</dt>
            <dd>{status?.dbPath ?? 'Unavailable'}</dd>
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

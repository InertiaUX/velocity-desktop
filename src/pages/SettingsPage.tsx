import { FormEvent, useEffect, useState } from 'react'
import { openPath, openUrl } from '@tauri-apps/plugin-opener'
import { Loading } from '../components/Loading'
import { PathLink } from '../components/PathLink'
import {
  disconnectGithub,
  exportDebugLog,
  getCommunityModuleSource,
  getGithubAccount,
  githubConnectStatus,
  inspectModuleFolder,
  installModuleFolder,
  pickFolder,
  startGithubConnect,
  uninstallModule,
} from '../lib/core'
import type { GithubAccount, ModuleInspect } from '../lib/types'
import { reportIssue } from '../lib/support'
import { checkForUpdate } from '../lib/updates'
import { useDesktop } from '../state/context'

export function SettingsPage() {
  const { runtime, status, saveSettings, modules, refreshModules } = useDesktop()
  const [busy, setBusy] = useState<
    'library' | 'backup' | 'api' | 'update' | 'module' | 'github' | null
  >(null)
  const [error, setError] = useState<string | null>(null)
  const [updateNote, setUpdateNote] = useState<string | null>(null)
  const [apiUrl, setApiUrl] = useState<string | null>(null)
  const [pending, setPending] = useState<ModuleInspect | null>(null)
  const [acceptedWarning, setAcceptedWarning] = useState(false)
  const [github, setGithub] = useState<GithubAccount | null>(null)
  const [githubCode, setGithubCode] = useState<string | null>(null)
  const [githubNote, setGithubNote] = useState<string | null>(null)
  const [logNote, setLogNote] = useState<string | null>(null)
  const communityInstalled = Boolean(
    modules?.modules.some((item) => item.id === 'community'),
  )

  const apiUrlValue = apiUrl ?? status?.settings.pairingApiUrl ?? 'https://api.vty.dev'

  useEffect(() => {
    if (!runtime) {
      return
    }
    void refreshModules().catch((err: unknown) => {
      setError(err instanceof Error ? err.message : String(err))
    })
    void getGithubAccount()
      .then((account) => setGithub(account))
      .catch(() => undefined)
  }, [runtime, refreshModules])

  useEffect(() => {
    if (!githubCode || !runtime) {
      return
    }
    let cancelled = false
    const timer = window.setInterval(() => {
      void githubConnectStatus()
        .then(async (status) => {
          if (cancelled) {
            return
          }
          if (status.state === 'connected' || status.state === 'needs_install') {
            setGithubCode(null)
            setBusy(null)
            const account = await getGithubAccount()
            setGithub(account)
            if (status.state === 'needs_install' && status.installUrl) {
              setGithubNote('Install the Velocity GitHub App, then share again.')
              await openUrl(status.installUrl).catch(() => undefined)
            } else {
              setGithubNote(
                account.username
                  ? `Connected as ${account.username}.`
                  : 'GitHub is connected.',
              )
            }
          } else if (status.state === 'failed') {
            setGithubCode(null)
            setBusy(null)
            setError(status.error || 'GitHub Connect failed.')
          }
        })
        .catch(() => undefined)
    }, 2000)
    return () => {
      cancelled = true
      window.clearInterval(timer)
    }
  }, [githubCode, runtime])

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

  async function chooseModule() {
    if (!runtime) {
      return
    }
    setBusy('module')
    setError(null)
    try {
      const selected = await pickFolder('Choose a module folder')
      if (!selected) {
        return
      }
      const inspect = await inspectModuleFolder(selected)
      setAcceptedWarning(false)
      setPending(inspect)
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setBusy(null)
    }
  }

  async function installCommunityModule() {
    if (!runtime) {
      return
    }
    setBusy('module')
    setError(null)
    try {
      const source = await getCommunityModuleSource()
      if (!source) {
        setError('The Community module folder is missing from this Desktop build.')
        return
      }
      const inspect = await inspectModuleFolder(source)
      setAcceptedWarning(false)
      setPending(inspect)
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setBusy(null)
    }
  }

  async function confirmInstall() {
    if (!pending) {
      return
    }
    if (pending.thirdParty && !acceptedWarning) {
      setError('Confirm that this module comes from a third party before installing it.')
      return
    }
    setBusy('module')
    setError(null)
    try {
      await installModuleFolder(pending.path, pending.thirdParty ? acceptedWarning : true)
      setPending(null)
      setAcceptedWarning(false)
      await refreshModules()
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setBusy(null)
    }
  }

  async function removeModule(id: string) {
    setBusy('module')
    setError(null)
    try {
      await uninstallModule(id)
      await refreshModules()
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
          Local folders, modules, pairing, and desktop core paths. Save files
          stay in folders you choose.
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
        <h2>GitHub Connect</h2>
        <p className="muted">
          Connect once so Velocity can create your save releases for you.
          Tokens stay in the OS keychain on this computer.
        </p>
        {github?.connected ? (
          <p className="path">
            Connected as {github.username || 'GitHub user'}
            {github.installed === false ? ' · App install still needed' : ''}
          </p>
        ) : (
          <p className="path">
            {github?.configured === false
              ? 'GitHub App Client ID is not set in this build yet.'
              : 'Not connected'}
          </p>
        )}
        {githubCode ? (
          <p className="muted">
            Enter {githubCode} at github.com/login/device, then wait here.
          </p>
        ) : null}
        {githubNote ? <p className="muted">{githubNote}</p> : null}
        <div className="btn-row">
          {github?.connected ? (
            <button
              className="btn"
              type="button"
              disabled={!runtime || busy !== null}
              onClick={() => {
                setBusy('github')
                setError(null)
                setGithubNote(null)
                void disconnectGithub()
                  .then((account) => {
                    setGithub(account)
                    setGithubNote('GitHub login removed from this computer.')
                  })
                  .catch((err: unknown) => {
                    setError(err instanceof Error ? err.message : String(err))
                  })
                  .finally(() => setBusy(null))
              }}
            >
              {busy === 'github' ? 'Disconnecting…' : 'Disconnect GitHub'}
            </button>
          ) : (
            <button
              className="btn"
              type="button"
              disabled={!runtime || busy !== null || github?.configured === false}
              onClick={() => {
                setBusy('github')
                setError(null)
                setGithubNote(null)
                void startGithubConnect()
                  .then(async (started) => {
                    setGithubCode(started.userCode)
                    await openUrl(started.verificationUri).catch(() => undefined)
                  })
                  .catch((err: unknown) => {
                    setBusy(null)
                    setError(err instanceof Error ? err.message : String(err))
                  })
              }}
            >
              {busy === 'github' ? 'Waiting for GitHub…' : 'Connect GitHub'}
            </button>
          )}
          {github?.connected && github.installed === false && github.installUrl ? (
            <button
              className="btn"
              type="button"
              disabled={!runtime || busy !== null}
              onClick={() => {
                void openUrl(github.installUrl!).catch(() => undefined)
              }}
            >
              Install Velocity on GitHub
            </button>
          ) : null}
        </div>
      </section>
      <section className="panel">
        <h2>Velocity API</h2>
        <p className="muted">
          Pairing and save jobs use this URL. https://api.vty.dev is the one to
          use. You can point it at your own HTTPS API if that API speaks the
          same contract. No token is saved on this computer.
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
          When a save job fails or the app hits an uncaught error, Velocity can
          receive the app version, operating system, operation, and a broad
          error category. Save contents, names, local paths, account IDs,
          messages, and stack traces are not sent.
        </p>
        <label className="check-row">
          <input
            type="checkbox"
            checked={status?.settings.reportErrors !== false}
            disabled={!runtime || busy !== null || !status}
            onChange={(event) => {
              if (!status) {
                return
              }
              void saveSettings({
                ...status.settings,
                reportErrors: event.target.checked,
              }).catch((err: unknown) => {
                setError(err instanceof Error ? err.message : String(err))
              })
            }}
          />
          Automatically send diagnostic reports to Velocity
        </label>
        <p className="muted">
          Send a problem to the Velocity Desktop GitHub repository. Copy the
          debug log or attach the saved report from the logs folder so we can
          see what happened. No keys, tokens, or save contents are included.
        </p>
        <div className="action-row">
          <button
            className="btn"
            type="button"
            onClick={() => void reportIssue(status?.appVersion ?? '')}
          >
            Report an issue
          </button>
          <button
            className="btn"
            type="button"
            disabled={!runtime}
            onClick={() => {
              setError(null)
              void exportDebugLog()
                .then(async (report) => {
                  try {
                    await navigator.clipboard.writeText(report.text)
                    setLogNote(
                      'Debug log copied to clipboard and saved in the logs folder.',
                    )
                  } catch {
                    setLogNote(`Debug log saved to ${report.reportPath}`)
                  }
                })
                .catch((err: unknown) => {
                  setError(err instanceof Error ? err.message : String(err))
                })
            }}
          >
            Copy debug log
          </button>
          <button
            className="btn"
            type="button"
            disabled={!runtime}
            onClick={() => {
              setError(null)
              void exportDebugLog()
                .then((report) => openPath(report.logsDir))
                .catch((err: unknown) => {
                  setError(err instanceof Error ? err.message : String(err))
                })
            }}
          >
            Open logs folder
          </button>
        </div>
        {logNote && <p className="muted">{logNote}</p>}
      </section>
      <section className="panel">
        <h2>Credits</h2>
        <p className="muted">
          PlayStation title names come from{' '}
          <button
            className="linkish"
            type="button"
            onClick={() =>
              void openUrl('https://github.com/andshrew/PlayStation-Titles').catch(
                () => undefined,
              )
            }
          >
            andshrew/PlayStation-Titles
          </button>
          , MIT licensed. Velocity uses a compact offline copy for PPSA and
          CUSA lookup. Game artwork is not included.
        </p>
      </section>
      <section className="panel">
        <h2>Payload folder</h2>
        <p className="path">
          {status?.settings.payloadPath ? (
            <PathLink path={status.settings.payloadPath} />
          ) : (
            'Not chosen yet'
          )}
        </p>
        <button
          className="btn"
          type="button"
          disabled={!runtime || busy !== null}
          onClick={() => {
            if (!runtime || !status) {
              return
            }
            setBusy('library')
            setError(null)
            void pickFolder('Choose a payload folder')
              .then(async (selected) => {
                if (!selected) {
                  return
                }
                await saveSettings({
                  libraryPath: status.settings.libraryPath,
                  backupPath: status.settings.backupPath,
                  payloadPath: selected,
                })
              })
              .catch((err: unknown) => {
                setError(err instanceof Error ? err.message : String(err))
              })
              .finally(() => setBusy(null))
          }}
        >
          Choose payload folder
        </button>
      </section>
      <section className="panel">
        <h2>Modules</h2>
        <p className="muted">
          Velocity keeps installed modules in a folder it creates on this
          computer. Community is an experimental module. Install it to show
          Community in the sidebar. Add another module folder here if you have
          one. A developer module is third-party code. Desktop asks you to
          confirm that before it copies the files. Running a module in an
          isolated pane comes later.
        </p>
        <p className="path">
          {modules?.path ? <PathLink path={modules.path} /> : 'Modules folder unavailable'}
        </p>
        <div className="btn-row">
          <button
            className="btn"
            type="button"
            disabled={!runtime || busy !== null || communityInstalled}
            onClick={() => void installCommunityModule()}
          >
            {communityInstalled
              ? 'Community module installed'
              : busy === 'module' && !pending
                ? 'Checking…'
                : 'Install Community module'}
          </button>
          <button
            className="btn"
            type="button"
            disabled={!runtime || busy !== null}
            onClick={() => void chooseModule()}
          >
            {busy === 'module' && !pending ? 'Checking…' : 'Add module folder'}
          </button>
        </div>
        {modules && modules.modules.length === 0 ? (
          <p className="muted module-empty">No modules are installed.</p>
        ) : null}
        {modules && modules.modules.length > 0 ? (
          <ul className="module-list">
            {modules.modules.map((item) => (
              <li className="module-item" key={item.id}>
                <div className="module-item-copy">
                  <strong>{item.name}</strong>
                  <p className="muted">
                    {item.author} · {item.moduleVersion}
                    {item.thirdParty ? ' · Third party' : ' · Velocity'}
                  </p>
                  <p className="muted">{item.summary}</p>
                </div>
                <button
                  className="btn btn-small"
                  type="button"
                  disabled={!runtime || busy !== null}
                  onClick={() => void removeModule(item.id)}
                >
                  Remove
                </button>
              </li>
            ))}
          </ul>
        ) : null}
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
      {pending ? (
        <div
          className="modal-backdrop"
          role="presentation"
          onClick={() => {
            if (busy === null) {
              setPending(null)
              setAcceptedWarning(false)
            }
          }}
        >
          <section
            className="modal"
            role="dialog"
            aria-modal="true"
            aria-labelledby="install-module-title"
            onClick={(event) => event.stopPropagation()}
          >
            <p className="modal-step">Install module</p>
            <h2 id="install-module-title">{pending.name}</h2>
            <p className="muted">
              {pending.author} · {pending.moduleVersion}
            </p>
            <p>{pending.summary}</p>
            <p className="muted">Permissions: {pending.permissions.join(', ')}</p>
            {pending.alreadyInstalled ? (
              <p className="muted">
                This replaces the copy already in the modules folder.
              </p>
            ) : null}
            {pending.thirdParty ? (
              <>
                <p className="warning">
                  This module comes from a third party. Velocity did not write
                  it. Review the author, permissions, and files before you
                  install. A hash check shows the files match the manifest. It
                  does not mean the module is safe.
                </p>
                <label className="check-row">
                  <input
                    type="checkbox"
                    checked={acceptedWarning}
                    onChange={(event) => setAcceptedWarning(event.target.checked)}
                  />
                  I understand this module comes from a third party, not from
                  Velocity.
                </label>
              </>
            ) : (
              <p className="muted">
                {pending.id === 'community'
                  ? 'Community is an experimental Velocity module. Installing it shows Community in the sidebar. Review the permissions before you install it.'
                  : 'This module is listed as a Velocity module. Review the permissions before you install it.'}
              </p>
            )}
            <div className="btn-row modal-actions">
              <button
                className="btn btn-small"
                type="button"
                disabled={busy !== null}
                onClick={() => {
                  setPending(null)
                  setAcceptedWarning(false)
                }}
              >
                Cancel
              </button>
              <button
                className="btn btn-small"
                type="button"
                disabled={
                  busy !== null || (pending.thirdParty && !acceptedWarning)
                }
                onClick={() => void confirmInstall()}
              >
                {busy === 'module' ? 'Installing…' : 'Install'}
              </button>
            </div>
          </section>
        </div>
      ) : null}
    </div>
  )
}

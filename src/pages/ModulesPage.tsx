import { useEffect, useState } from 'react'
import { EmptyState } from '../components/EmptyState'
import { Loading } from '../components/Loading'
import { PathLink } from '../components/PathLink'
import {
  getCommunityModuleSource,
  inspectModuleFolder,
  installModuleFolder,
  pickFolder,
  uninstallModule,
} from '../lib/core'
import type { ModuleInspect } from '../lib/types'
import { useDesktop } from '../state/context'

export function ModulesPage() {
  const { runtime, modules, refreshModules } = useDesktop()
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [pending, setPending] = useState<ModuleInspect | null>(null)
  const [acceptedWarning, setAcceptedWarning] = useState(false)
  const communityInstalled = Boolean(
    modules?.modules.some((item) => item.id === 'community'),
  )

  useEffect(() => {
    if (!runtime) {
      return
    }
    void refreshModules().catch((err: unknown) => {
      setError(err instanceof Error ? err.message : String(err))
    })
  }, [runtime, refreshModules])

  async function chooseModule() {
    if (!runtime) {
      return
    }
    setBusy(true)
    setError(null)
    try {
      const selected = await pickFolder('Choose a module folder')
      if (!selected) {
        return
      }
      setAcceptedWarning(false)
      setPending(await inspectModuleFolder(selected))
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setBusy(false)
    }
  }

  async function installCommunity() {
    if (!runtime) {
      return
    }
    setBusy(true)
    setError(null)
    try {
      const source = await getCommunityModuleSource()
      if (!source) {
        setError('The Community module folder is missing from this Desktop build.')
        return
      }
      setAcceptedWarning(false)
      setPending(await inspectModuleFolder(source))
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setBusy(false)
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
    setBusy(true)
    setError(null)
    try {
      await installModuleFolder(pending.path, pending.thirdParty ? acceptedWarning : true)
      setPending(null)
      setAcceptedWarning(false)
      await refreshModules()
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setBusy(false)
    }
  }

  async function removeModule(id: string) {
    setBusy(true)
    setError(null)
    try {
      await uninstallModule(id)
      await refreshModules()
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setBusy(false)
    }
  }

  return (
    <div className="stack">
      <header className="page-header">
        <h1>Modules</h1>
        <p className="muted">
          Add tools from other payload developers. Confirm before a module sends
          anything to the console.
        </p>
      </header>
      {error ? <p className="error">{error}</p> : null}
      <section className="panel">
        <h2>Installed modules</h2>
        <p className="muted">
          Desktop lists modules copied into the Velocity modules folder.
          Running a module in an isolated pane comes later. A module that will
          send a file still needs a confirm before anything leaves this
          computer.
        </p>
        <p className="path">
          {modules?.path ? <PathLink path={modules.path} /> : 'Modules folder unavailable'}
        </p>
        <div className="btn-row">
          <button
            className="btn"
            type="button"
            disabled={!runtime || busy || communityInstalled}
            onClick={() => void installCommunity()}
          >
            {communityInstalled ? 'Community module installed' : 'Install Community module'}
          </button>
          <button
            className="btn"
            type="button"
            disabled={!runtime || busy}
            onClick={() => void chooseModule()}
          >
            Add module folder
          </button>
        </div>
        {!modules || modules.modules.length === 0 ? (
          <EmptyState
            title="No modules installed"
            body="Install the experimental Community module, or add a module folder."
          />
        ) : (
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
                  disabled={!runtime || busy}
                  onClick={() => void removeModule(item.id)}
                >
                  Remove
                </button>
              </li>
            ))}
          </ul>
        )}
      </section>
      {busy && !pending ? <Loading label="Checking the module." /> : null}
      {pending ? (
        <div
          className="modal-backdrop"
          role="presentation"
          onClick={() => {
            if (!busy) {
              setPending(null)
              setAcceptedWarning(false)
            }
          }}
        >
          <section
            className="modal"
            role="dialog"
            aria-modal="true"
            aria-labelledby="modules-install-title"
            onClick={(event) => event.stopPropagation()}
          >
            <p className="modal-step">Install module</p>
            <h2 id="modules-install-title">{pending.name}</h2>
            <p className="muted">
              {pending.author} · {pending.moduleVersion}
            </p>
            <p>{pending.summary}</p>
            <p className="muted">Permissions: {pending.permissions.join(', ')}</p>
            {pending.thirdParty ? (
              <>
                <p className="warning">
                  This module comes from a third party. Velocity did not write
                  it. Review the author, permissions, and files before you
                  install.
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
                This module is listed as a Velocity module. Review the
                permissions before you install it.
              </p>
            )}
            <div className="btn-row modal-actions">
              <button
                className="btn btn-small"
                type="button"
                disabled={busy}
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
                disabled={busy || (pending.thirdParty && !acceptedWarning)}
                onClick={() => void confirmInstall()}
              >
                {busy ? 'Installing…' : 'Install'}
              </button>
            </div>
          </section>
        </div>
      ) : null}
    </div>
  )
}

import { useEffect, useMemo, useState } from 'react'
import { Loading } from '../components/Loading'
import { PathLink } from '../components/PathLink'
import {
  fetchLatestEnginePayload,
  getConsoleWorkspace,
  getEnginePayloadStatus,
  pickFolder,
  sendEnginePayload,
} from '../lib/core'
import type {
  ConsoleWorkspace,
  EnginePayloadStatus,
  EngineSendResult,
  PayloadFile,
} from '../lib/types'
import { useDesktop } from '../state/context'

type FileFilter = 'all' | 'velocity' | 'other'

function formatSize(size: number): string {
  if (size < 1024) {
    return `${size} B`
  }
  if (size < 1024 * 1024) {
    return `${(size / 1024).toFixed(1)} KB`
  }
  return `${(size / (1024 * 1024)).toFixed(1)} MB`
}

function matchesQuery(file: PayloadFile, query: string): boolean {
  if (!query) {
    return true
  }
  const haystack = `${file.name} ${file.version ?? ''}`.toLowerCase()
  return haystack.includes(query)
}

export function PayloadsPage() {
  const { runtime, status, saveSettings } = useDesktop()
  const [workspace, setWorkspace] = useState<ConsoleWorkspace | null>(null)
  const [engine, setEngine] = useState<EnginePayloadStatus | null>(null)
  const [busy, setBusy] = useState<string | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [loading, setLoading] = useState(runtime)
  const [targetId, setTargetId] = useState<string | null>(null)
  const [source, setSource] = useState<'latest' | 'folder'>('latest')
  const [confirmSend, setConfirmSend] = useState(false)
  const [sent, setSent] = useState<EngineSendResult | null>(null)
  const [query, setQuery] = useState('')
  const [fileFilter, setFileFilter] = useState<FileFilter>('all')
  const [selectedPath, setSelectedPath] = useState<string | null>(null)

  const selectedTarget = useMemo(
    () =>
      engine?.targets.find((item) => item.id === targetId) ??
      engine?.targets[0] ??
      null,
    [engine, targetId],
  )
  const payload = source === 'folder' ? engine?.folder ?? null : engine?.latest ?? null
  const files = workspace?.payloadFiles
  const visibleFiles = useMemo(() => {
    const needle = query.trim().toLowerCase()
    return (files ?? []).filter((file) => {
      if (fileFilter === 'velocity' && !file.supportsVelocity) {
        return false
      }
      if (fileFilter === 'other' && file.supportsVelocity) {
        return false
      }
      return matchesQuery(file, needle)
    })
  }, [files, fileFilter, query])
  const selectedFile =
    visibleFiles.find((file) => file.path === selectedPath) ?? null

  async function refresh() {
    if (!runtime) {
      return
    }
    const [nextWorkspace, nextEngine] = await Promise.all([
      getConsoleWorkspace(),
      getEnginePayloadStatus(),
    ])
    setWorkspace(nextWorkspace)
    setEngine(nextEngine)
    if (!nextEngine.folder && source === 'folder') {
      setSource('latest')
    }
  }

  useEffect(() => {
    if (!runtime) {
      return
    }
    let cancelled = false
    void Promise.all([getConsoleWorkspace(), getEnginePayloadStatus()])
      .then(([nextWorkspace, nextEngine]) => {
        if (!cancelled) {
          setWorkspace(nextWorkspace)
          setEngine(nextEngine)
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
  }, [runtime, status?.settings.payloadPath])

  async function chooseFolder() {
    if (!runtime || !status) {
      return
    }
    setBusy('folder')
    setError(null)
    try {
      const selected = await pickFolder('Choose a payload folder')
      if (!selected) {
        return
      }
      await saveSettings({
        libraryPath: status.settings.libraryPath,
        backupPath: status.settings.backupPath,
        payloadPath: selected,
      })
      setQuery('')
      setFileFilter('all')
      setSelectedPath(null)
      await refresh()
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setBusy(null)
    }
  }

  async function getLatest() {
    if (!runtime) {
      return
    }
    setBusy('latest')
    setError(null)
    try {
      await fetchLatestEnginePayload()
      await refresh()
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setBusy(null)
    }
  }

  async function sendPayload() {
    if (!runtime || !selectedTarget || !payload) {
      return
    }
    setBusy('send')
    setError(null)
    setSent(null)
    try {
      const result = await sendEnginePayload(selectedTarget.id, source)
      setConfirmSend(false)
      setSent(result)
      await refresh()
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setBusy(null)
    }
  }

  const canSend =
    runtime &&
    busy === null &&
    Boolean(payload) &&
    Boolean(selectedTarget) &&
    Boolean(selectedTarget?.loaderOpen)

  return (
    <div className="stack">
      <header className="page-header">
        <h1>Payloads</h1>
        <p className="muted">Send Velocity Engine and browse your payload files.</p>
      </header>
      {error ? <p className="error">{error}</p> : null}
      {sent ? (
        <p className="muted">
          A new Velocity Engine start answered on {sent.address}:
          {sent.managerPort}
          {sent.version ? ` · Manager ${sent.version}` : ''}.
        </p>
      ) : null}
      {loading ? <Loading label="Looking through payload files." /> : null}

      <section className="panel payload-send">
        <div className="payload-send-copy">
          <h2>Velocity Engine</h2>
          <p className="muted">
            {engine?.latest
              ? `${engine.latest.version ?? 'Latest'} · ${formatSize(engine.latest.size)}`
              : engine?.latestError ?? 'Latest payload is not cached yet.'}
          </p>
        </div>
        <div className="payload-send-actions">
          {engine && engine.targets.length > 0 ? (
            <select
              className="field"
              aria-label="PlayStation"
              value={selectedTarget?.id ?? ''}
              disabled={!runtime || busy !== null}
              onChange={(event) => setTargetId(event.target.value)}
            >
              {engine.targets.map((target) => (
                <option key={target.id} value={target.id}>
                  {target.name}
                  {target.loaderOpen ? '' : ' · Loader off'}
                </option>
              ))}
            </select>
          ) : null}
          {engine?.folder ? (
            <select
              className="field"
              aria-label="File to send"
              value={source}
              disabled={!runtime || busy !== null}
              onChange={(event) =>
                setSource(event.target.value as 'latest' | 'folder')
              }
            >
              <option value="latest">Latest release</option>
              <option value="folder">Folder copy</option>
            </select>
          ) : null}
          <button
            className="btn btn-small"
            type="button"
            disabled={!canSend}
            onClick={() => setConfirmSend(true)}
          >
            Send
          </button>
          <button
            className="btn btn-small"
            type="button"
            disabled={!runtime || busy !== null}
            onClick={() => void getLatest()}
          >
            {busy === 'latest' ? 'Checking…' : 'Check latest'}
          </button>
        </div>
        {engine && engine.targets.length === 0 ? (
          <p className="muted payload-send-note">
            Find a PlayStation on Consoles before sending.
          </p>
        ) : null}
        {selectedTarget && !selectedTarget.loaderOpen ? (
          <p className="muted payload-send-note">
            The loader is not answering on {selectedTarget.name}. Start it on
            that PlayStation, then send.
          </p>
        ) : null}
      </section>

      <section className="panel">
        <div className="payload-files-head">
          <div>
            <h2>Payload files</h2>
            <p className="muted">
              {workspace?.payloadPath
                ? visibleFiles.length === (files?.length ?? 0)
                  ? `${files?.length ?? 0} file${(files?.length ?? 0) === 1 ? '' : 's'}`
                  : `${visibleFiles.length} of ${files?.length ?? 0} files`
                : 'Choose a folder to list payload files.'}
            </p>
          </div>
          <button
            className="btn btn-small"
            type="button"
            disabled={!runtime || busy !== null}
            onClick={() => void chooseFolder()}
          >
            {busy === 'folder'
              ? 'Choosing…'
              : workspace?.payloadPath
                ? 'Change folder'
                : 'Choose folder'}
          </button>
        </div>
        {workspace?.payloadPath ? (
          <p className="path payload-folder-path">
            <PathLink path={workspace.payloadPath} />
          </p>
        ) : null}
        {workspace?.payloadPath && (files?.length ?? 0) > 0 ? (
          <>
            <div className="payload-toolbar">
              <input
                className="field"
                type="search"
                value={query}
                onChange={(event) => setQuery(event.target.value)}
                placeholder="Search payload files"
                aria-label="Search payload files"
              />
              <div className="payload-filters" role="group" aria-label="Payload file filter">
                {(
                  [
                    ['all', 'All'],
                    ['velocity', 'Velocity'],
                    ['other', 'Other'],
                  ] as const
                ).map(([id, label]) => (
                  <button
                    key={id}
                    className={
                      fileFilter === id
                        ? 'btn btn-small payload-filter selected'
                        : 'btn btn-small payload-filter'
                    }
                    type="button"
                    onClick={() => setFileFilter(id)}
                  >
                    {label}
                  </button>
                ))}
              </div>
            </div>
            {visibleFiles.length === 0 ? (
              <p className="muted">No payload files match that search.</p>
            ) : (
              <ul className="payload-list">
                {visibleFiles.map((file) => (
                  <li key={file.path}>
                    <button
                      className={
                        file.path === selectedPath
                          ? 'payload-row selected'
                          : 'payload-row'
                      }
                      type="button"
                      onClick={() => setSelectedPath(file.path)}
                    >
                      <span className="payload-row-name">{file.name}</span>
                      <span className="muted">{file.version ?? ''}</span>
                      <span className="muted">{formatSize(file.size)}</span>
                      <span className="muted">
                        {file.supportsVelocity ? 'Velocity' : 'Other'}
                      </span>
                    </button>
                  </li>
                ))}
              </ul>
            )}
            {selectedFile ? (
              <p className="path payload-selected-path">
                <PathLink path={selectedFile.path} />
              </p>
            ) : (
              <p className="muted payload-selected-path">
                Select a file to see its path.
              </p>
            )}
          </>
        ) : workspace?.payloadPath ? (
          <p className="muted">This folder has no .elf or .bin payload files.</p>
        ) : null}
      </section>

      <section className="panel">
        <h2>Running now</h2>
        {!workspace || workspace.consoles.length === 0 ? (
          <p className="muted">No Velocity manager is answering yet.</p>
        ) : (
          <ul className="payload-running">
            {workspace.consoles.map((console) => {
              const engineItem = console.running.find(
                (item) => item.id === 'velocity-engine',
              )
              return (
                <li className="payload-running-row" key={console.id}>
                  <div>
                    <strong>{console.name}</strong>
                    <p className="muted">
                      {engineItem?.running ? 'Velocity Engine running' : 'Velocity Engine not running'}
                      {engineItem?.version ? ` · ${engineItem.version}` : ''}
                      {console.hostPreview ? ' · Development process' : ''}
                    </p>
                  </div>
                  <span className="muted">
                    {engineItem?.running ? 'Running' : 'Idle'}
                  </span>
                </li>
              )
            })}
          </ul>
        )}
      </section>

      {confirmSend && selectedTarget && payload ? (
        <div
          className="modal-backdrop"
          role="presentation"
          onClick={() => {
            if (busy === null) {
              setConfirmSend(false)
            }
          }}
        >
          <section
            className="modal"
            role="dialog"
            aria-modal="true"
            aria-labelledby="send-payload-title"
            onClick={(event) => event.stopPropagation()}
          >
            <p className="modal-step">Send payload</p>
            <h2 id="send-payload-title">Send Velocity Engine</h2>
            <p>
              Send {payload.name}
              {payload.version ? ` ${payload.version}` : ''} to {selectedTarget.name}.
              The payload loader must already be running.
            </p>
            <div className="btn-row modal-actions">
              <button
                className="btn btn-small"
                type="button"
                disabled={busy !== null}
                onClick={() => setConfirmSend(false)}
              >
                Cancel
              </button>
              <button
                className="btn btn-small"
                type="button"
                disabled={busy !== null}
                onClick={() => void sendPayload()}
              >
                {busy === 'send' ? 'Sending…' : 'Send'}
              </button>
            </div>
          </section>
        </div>
      ) : null}
    </div>
  )
}

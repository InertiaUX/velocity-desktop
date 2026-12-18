import { useEffect, useState } from 'react'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import { openPath, openUrl } from '@tauri-apps/plugin-opener'
import { Loading } from './Loading'
import { PathLink } from './PathLink'
import {
  cancelGithubShare,
  getGithubAccount,
  githubShareStatus,
  inspectCommunitySave,
  listLibrary,
  pickFile,
  pickFolder,
  prepareCommunityShare,
  startGithubShare,
  verifyCommunityRelease,
} from '../lib/core'
import { formatCommunitySize, githubUploadFiles } from '../lib/community'
import type {
  CommunityInspect,
  CommunitySharePackage,
  GithubAccount,
  GithubShareStatus,
  LibrarySave,
} from '../lib/types'

type CommunityShareModalProps = {
  runtime: boolean
  libraryPath: string | null | undefined
  initialPath?: string | null
  onClose: () => void
}

export function CommunityShareModal({
  runtime,
  libraryPath,
  initialPath,
  onClose,
}: CommunityShareModalProps) {
  const [inspect, setInspect] = useState<CommunityInspect | null>(null)
  const [packed, setPacked] = useState<CommunitySharePackage | null>(null)
  const [library, setLibrary] = useState<LibrarySave[]>([])
  const [busy, setBusy] = useState(false)
  const [preparing, setPreparing] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [copied, setCopied] = useState<string | null>(null)
  const [dropping, setDropping] = useState(false)
  const [titleName, setTitleName] = useState('')
  const [description, setDescription] = useState('')
  const [github, setGithub] = useState<GithubAccount | null>(null)
  const [upload, setUpload] = useState<GithubShareStatus | null>(null)

  useEffect(() => {
    if (!runtime || !libraryPath) {
      return
    }
    void listLibrary()
      .then((saves) => setLibrary(saves.filter((save) => save.source === 'folder')))
      .catch(() => undefined)
  }, [runtime, libraryPath])

  useEffect(() => {
    if (!runtime) {
      return
    }
    void getGithubAccount()
      .then((account) => setGithub(account))
      .catch(() => undefined)
  }, [runtime])

  useEffect(() => {
    if (!upload?.active) {
      return
    }
    let cancelled = false
    const timer = window.setInterval(() => {
      void githubShareStatus()
        .then(async (status) => {
          if (cancelled) {
            return
          }
          setUpload(status)
          if (status.done) {
            setBusy(false)
            setPreparing(false)
            if (status.releaseUrl && !status.error) {
              await verifyCommunityRelease(status.releaseUrl).catch(() => undefined)
            }
          }
        })
        .catch(() => undefined)
    }, 700)
    return () => {
      cancelled = true
      window.clearInterval(timer)
    }
  }, [upload?.active])

  useEffect(() => {
    if (!runtime) {
      return
    }
    let unlisten: (() => void) | null = null
    let cancelled = false
    void getCurrentWebview()
      .onDragDropEvent((event) => {
        if (event.payload.type === 'enter' || event.payload.type === 'over') {
          setDropping(true)
          return
        }
        if (event.payload.type === 'leave') {
          setDropping(false)
          return
        }
        setDropping(false)
        const path = event.payload.paths[0]
        if (path) {
          void readSave(path)
        }
      })
      .then((stop) => {
        if (cancelled) {
          stop()
          return
        }
        unlisten = stop
      })
      .catch(() => undefined)
    return () => {
      cancelled = true
      unlisten?.()
    }
  }, [runtime])

  useEffect(() => {
    if (initialPath) {
      void readSave(initialPath)
    }
  }, [initialPath])

  async function readSave(path: string) {
    setBusy(true)
    setError(null)
    setPacked(null)
    setCopied(null)
    try {
      const next = await inspectCommunitySave(path)
      setInspect(next)
      setTitleName(defaultGameTitle(next))
      setDescription('')
    } catch (err) {
      setInspect(null)
      setTitleName('')
      setDescription('')
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setBusy(false)
    }
  }

  async function copyText(label: string, value: string) {
    try {
      await navigator.clipboard.writeText(value)
      setCopied(label)
    } catch {
      setCopied(null)
    }
  }

  async function openGithubWorkflow(next: CommunitySharePackage) {
    await openPath(next.shareDir).catch(() => undefined)
    await copyText('release notes', next.releaseNotes)
    await openUrl(next.githubNewUrl)
  }

  const needsTitle = Boolean(inspect && !inspect.titleId)
  const canPrepare =
    Boolean(inspect?.shareReady) &&
    Boolean(description.trim()) &&
    (!needsTitle || Boolean(titleName.trim()))

  const connected =
    Boolean(github?.connected) && github?.installed !== false && Boolean(github?.configured)

  async function prepare(manual = false) {
    if (!inspect || !canPrepare || preparing) {
      return
    }
    setBusy(true)
    setPreparing(true)
    setError(null)
    setUpload(null)
    try {
      if (connected && !manual) {
        const status = await startGithubShare(
          inspect.path,
          titleName.trim(),
          description.trim(),
        )
        setUpload(status)
        return
      }
      const started = Date.now()
      const next = await prepareCommunityShare(
        inspect.path,
        titleName.trim(),
        description.trim(),
      )
      const remaining = 1200 - (Date.now() - started)
      if (remaining > 0) {
        await new Promise((resolve) => window.setTimeout(resolve, remaining))
      }
      setPacked(next)
      await openGithubWorkflow(next)
      setPreparing(false)
      setBusy(false)
    } catch (err) {
      setPreparing(false)
      setBusy(false)
      setError(err instanceof Error ? err.message : String(err))
    }
  }

  return (
    <div
      className="modal-backdrop"
      role="presentation"
      onClick={() => {
        if (!preparing) {
          onClose()
        }
      }}
    >
      <section
        className="modal modal-download"
        role="dialog"
        aria-modal="true"
        aria-labelledby="share-save-title"
        onClick={(event) => event.stopPropagation()}
      >
        <div className="modal-download-head">
          <h2 id="share-save-title">Share a save</h2>
          <p className="muted">
            Drop a decrypted game progression save here. Velocity removes
            account info from a copy, then uploads it to GitHub when Connect
            is on. If Velocity does not find a PPSA, type the game title so
            Community search can find it.
          </p>
        </div>
        <div className="modal-scroll">
          {error ? <p className="error">{error}</p> : null}
          <section className={dropping ? 'panel drop-tile is-dropping' : 'panel drop-tile'}>
            <p className="muted">Drop a save file or folder, or choose one already in Save Library.</p>
            <div className="btn-row">
              <button
                className="btn"
                type="button"
                disabled={!runtime || busy}
                onClick={() => {
                  void pickFile('Choose a save').then((path) => {
                    if (path) {
                      void readSave(path)
                    }
                  })
                }}
              >
                Choose a file
              </button>
              <button
                className="btn"
                type="button"
                disabled={!runtime || busy}
                onClick={() => {
                  void pickFolder('Choose a save folder').then((path) => {
                    if (path) {
                      void readSave(path)
                    }
                  })
                }}
              >
                Choose a folder
              </button>
            </div>
            {library.length > 0 ? (
              <label className="field">
                <span>Save Library</span>
                <select
                  disabled={!runtime || busy}
                  defaultValue=""
                  onChange={(event) => {
                    if (event.target.value) {
                      void readSave(event.target.value)
                    }
                  }}
                >
                  <option value="">Choose a library save</option>
                  {library.map((save) => (
                    <option key={save.id} value={save.path}>
                      {save.titleName} · {save.saveName}
                    </option>
                  ))}
                </select>
              </label>
            ) : null}
          </section>
          {inspect ? (
            <section className="panel">
              {inspect.coverDataUrl ? (
                <div className="save-cover community-inspect-cover">
                  <img src={inspect.coverDataUrl} alt="" />
                </div>
              ) : null}
              <h2>{inspect.titleName}</h2>
              <p className="save-ppsa">{inspect.titleId ?? 'PPSA not found'}</p>
              <p className="muted">
                {[
                  inspect.platform?.toUpperCase(),
                  inspect.seal === 'encrypted' ? 'Encrypted' : inspect.seal === 'decrypted' ? 'Decrypted' : null,
                  formatCommunitySize(inspect.size),
                  inspect.kind === 'image' ? 'Sealed image' : 'Save folder',
                ]
                  .filter(Boolean)
                  .join(' · ')}
              </p>
              {inspect.shareReady ? (
                <p className="community-notice">
                  Velocity removes account info from a copy of this save before
                  it can be moved into the GitHub share folder. Your original
                  save stays as it is.
                  {inspect.accountPresent ? ' An account ID was found on this save.' : ''}
                </p>
              ) : (
                <p className="community-notice">
                  Decrypt this save before sharing. Velocity removes account
                  info from the decrypted save, then prepares the GitHub files.
                </p>
              )}
              {needsTitle ? (
                <p className="community-notice">
                  Velocity did not find a PPSA for this save. Type the game title
                  so Community search can find it.
                </p>
              ) : (
                <p className="muted">
                  Confirm the game title so people can search for this save in
                  Community.
                </p>
              )}
              <label className="field">
                <span>Game title</span>
                <input
                  type="text"
                  value={titleName}
                  disabled={busy || preparing || Boolean(packed)}
                  placeholder="Minecraft"
                  onChange={(event) => setTitleName(event.target.value)}
                />
              </label>
              <label className="field">
                <span>Save description</span>
                <textarea
                  value={description}
                  disabled={busy || preparing || Boolean(packed)}
                  placeholder="100%, Platinum, or what this save contains"
                  onChange={(event) => setDescription(event.target.value)}
                />
              </label>
              <p className="muted">
                Title a description such as 100%, Platinum, or what the save
                contains.
              </p>
              {preparing || upload?.active ? (
                <Loading
                  label={
                    upload?.phase ||
                    'Removing your account info for this upload'
                  }
                />
              ) : (
                <div className="btn-row">
                  <button
                    className="btn"
                    type="button"
                    disabled={busy || preparing || !canPrepare}
                    onClick={() => void prepare(false)}
                  >
                    {connected ? 'Share' : 'Prepare for GitHub'}
                  </button>
                  {connected ? (
                    <button
                      className="btn"
                      type="button"
                      disabled={busy || preparing || !canPrepare}
                      onClick={() => void prepare(true)}
                    >
                      Prepare manually
                    </button>
                  ) : null}
                </div>
              )}
              {upload?.active ? (
                <div className="btn-row">
                  <p className="muted">
                    {upload.totalFiles > 0
                      ? `${upload.completedFiles} of ${upload.totalFiles} files`
                      : upload.phase}
                    {upload.currentFile ? ` · ${upload.currentFile}` : ''}
                  </p>
                  <button
                    className="btn"
                    type="button"
                    onClick={() => {
                      void cancelGithubShare()
                        .then((status) => setUpload(status))
                        .catch((err: unknown) => {
                          setError(err instanceof Error ? err.message : String(err))
                        })
                    }}
                  >
                    Cancel upload
                  </button>
                </div>
              ) : null}
              {upload?.done && upload.releaseUrl && !upload.error ? (
                <p className="community-notice">
                  This save is in Community. Release: {upload.releaseUrl}
                </p>
              ) : null}
              {upload?.error ? <p className="error">{upload.error}</p> : null}
              {!connected ? (
                <p className="muted">
                  Connect GitHub in Settings to share without leaving Velocity.
                </p>
              ) : null}
            </section>
          ) : null}
          {packed ? (
            <section className="panel">
              <h2>GitHub workflow</h2>
              <p className="muted">
                {packed.overLimit
                  ? 'This save is over 2 GB. Velocity keeps each file under the GitHub limit. The share folder is open, the release notes are copied, and GitHub is ready for a new public repository.'
                  : 'The share folder is open, the release notes are copied, and GitHub is ready for a new public repository.'}
              </p>
              <ol className="note-list">
                <li>Create the public repository, or use one you already have.</li>
                <li>Open Releases and draft a new release.</li>
                <li>Use the prepared tag, title, and notes.</li>
                <li>Drag the prepared save files onto the release and publish it.</li>
                <li>Submit the catalog listing on GitHub so other people can find this game progression save.</li>
              </ol>
              <dl className="meta-list">
                <div>
                  <dt>Repository name</dt>
                  <dd>{packed.repoName}</dd>
                </div>
                <div>
                  <dt>Release tag</dt>
                  <dd>{packed.releaseTag}</dd>
                </div>
                <div>
                  <dt>Release title</dt>
                  <dd>{packed.releaseTitle}</dd>
                </div>
                <div>
                  <dt>Save description</dt>
                  <dd>{packed.description}</dd>
                </div>
              </dl>
              <p>
                <PathLink path={packed.shareDir} />
              </p>
              <ul className="note-list">
                {githubUploadFiles(packed.files).map((file) => (
                  <li key={file.name}>
                    {file.name} · {formatCommunitySize(file.size)}
                  </li>
                ))}
              </ul>
              <p className="muted">
                github-release.txt stays in the share folder as the notes to paste.
                Leave it off the GitHub release.
              </p>
              {copied ? <p className="muted">Copied {copied}.</p> : null}
              <div className="btn-row">
                <button
                  className="btn"
                  type="button"
                  onClick={() => void openGithubWorkflow(packed)}
                >
                  Open GitHub workflow
                </button>
                <button
                  className="btn"
                  type="button"
                  onClick={() => void copyText('release tag', packed.releaseTag)}
                >
                  Copy tag
                </button>
                <button
                  className="btn"
                  type="button"
                  onClick={() => void copyText('release title', packed.releaseTitle)}
                >
                  Copy title
                </button>
                <button
                  className="btn"
                  type="button"
                  onClick={() => void copyText('release notes', packed.releaseNotes)}
                >
                  Copy notes
                </button>
                <button
                  className="btn"
                  type="button"
                  onClick={() => void openUrl(packed.listingIssueUrl)}
                >
                  Submit listing on GitHub
                </button>
              </div>
            </section>
          ) : null}
        </div>
        <div className="btn-row modal-actions">
          <button className="btn" type="button" disabled={preparing} onClick={onClose}>
            Close
          </button>
        </div>
      </section>
    </div>
  )
}

function defaultGameTitle(inspect: CommunityInspect): string {
  if (inspect.titleId) {
    return inspect.titleName
  }
  const name = inspect.titleName.trim()
  if (
    !name ||
    name === inspect.saveName ||
    name === 'Save' ||
    name.toLowerCase().startsWith('sdimg_')
  ) {
    return ''
  }
  return name
}

import { useEffect, useRef, useState } from 'react'
import { save as pickSavePath } from '@tauri-apps/plugin-dialog'
import { revealItemInDir } from '@tauri-apps/plugin-opener'
import {
  cancelSaveJob,
  listAccounts,
  listSaveJobs,
  saveJobResult,
  startSaveJob,
} from '../lib/core'
import { arrangeSaves, isUnknownGame, saveSourceLabel, type GameGroup, type SaveSort } from '../lib/library'
import type { LibrarySave, PsnAccount, SaveJob } from '../lib/types'
import { Loading } from './Loading'
import { PathLink } from './PathLink'

type GameSavesModalProps = {
  game: GameGroup
  runtime: boolean
  initialSaves?: LibrarySave[]
  initialAction?: 'encrypt' | 'decrypt' | 'resign'
  onClose: () => void
}

function finishedLine(operation: string): string {
  if (operation === 'encrypt') {
    return 'Encrypt finished.'
  }
  if (operation === 'decrypt') {
    return 'Decrypt finished.'
  }
  if (operation === 'resign') {
    return 'Re-sign finished.'
  }
  if (operation === 'reregion') {
    return 'Change region finished.'
  }
  if (operation === 'validate') {
    return 'Validate finished.'
  }
  if (operation === 'inspect') {
    return 'Inspect finished.'
  }
  return 'Finished.'
}

function fileNameOf(path: string): string {
  const slash = Math.max(path.lastIndexOf('/'), path.lastIndexOf('\\'))
  return slash >= 0 ? path.slice(slash + 1) : path
}

function resultFileName(saveName: string, operation: string, outputPath: string): string {
  const base = fileNameOf(outputPath)
  if (base.includes('report')) {
    return base
  }
  const dot = base.lastIndexOf('.')
  const ext = dot > 0 ? base.slice(dot) : ''
  const stem = (saveName || 'save').replace(/[\\/:*?"<>|]/g, '').trim() || 'save'
  const kind =
    operation === 'decrypt' || (operation === 'resign' && (base.endsWith('.zip') || base.includes('save-tree')))
      ? 'decrypted'
      : operation === 'encrypt' || operation === 'resign'
        ? 'encrypted'
        : operation === 'reregion'
          ? 'region'
          : 'finished'
  return `${stem}-${kind}${ext}`
}

function folderOf(path: string): string {
  const slash = Math.max(path.lastIndexOf('/'), path.lastIndexOf('\\'))
  return slash > 0 ? path.slice(0, slash) : ''
}

/** Each automatic retry submits a new job to the shared queue, so stop and let the user decide. */
const MAX_AUTO_RETRIES = 2

const ACTIONS = [
  { id: 'inspect', label: 'Inspect' },
  { id: 'validate', label: 'Validate' },
  { id: 'decrypt', label: 'Decrypt' },
  { id: 'encrypt', label: 'Encrypt' },
]

function psnFor(save: LibrarySave, accounts: PsnAccount[]): string | null {
  const hex = save.accountId?.trim().toLowerCase()
  if (!hex) {
    return null
  }
  const match = accounts.find((account) => account.accountHex.toLowerCase() === hex)
  const name = match?.psn?.trim()
  return name ? name : null
}

function sealLabel(seal: LibrarySave['seal']): string | null {
  if (seal === 'encrypted') {
    return 'Encrypted'
  }
  if (seal === 'decrypted') {
    return 'Decrypted'
  }
  return null
}

function saveTitle(save: LibrarySave, accounts: PsnAccount[]) {
  const psn = psnFor(save, accounts)
  const seal = sealLabel(save.seal)
  return (
    <span className="save-list-title">
      <span className="save-list-name">{save.saveName || 'Unnamed save'}</span>
      {seal ? <span className="save-seal">{seal}</span> : null}
      {save.progressPercent != null ? <span className="save-seal">{save.progressPercent}%{save.progressChapter ? ` · Chapter ${save.progressChapter}` : ''}</span> : null}
      {save.saveDescription ? <span className="save-seal">{save.saveDescription}</span> : null}
      {psn ? <span className="save-psn">{psn}</span> : null}
    </span>
  )
}

export function GameSavesModal({ game, runtime, initialSaves, initialAction, onClose }: GameSavesModalProps) {
  const [screen, setScreen] = useState<'pick' | 'job'>(initialAction && initialSaves ? 'job' : 'pick')
  const [selectMultiple, setSelectMultiple] = useState(false)
  const [checked, setChecked] = useState<string[]>([])
  const [chosen, setChosen] = useState<LibrarySave[]>(initialSaves ?? [])
  const [accounts, setAccounts] = useState<PsnAccount[]>([])
  const [accountHex, setAccountHex] = useState('')
  const [titleId, setTitleId] = useState('')
  const [useExistingTitle, setUseExistingTitle] = useState(false)
  const [action, setAction] = useState<string | null>(initialAction ?? null)
  const [job, setJob] = useState<SaveJob | null>(null)
  const [busy, setBusy] = useState(false)
  const [batch, setBatch] = useState<{ index: number; total: number; name: string; completed: number } | null>(null)
  const [retryState, setRetryState] = useState<{ seconds: number; saveName: string; reason: string } | null>(null)
  const retryControlRef = useRef<((decision: 'retry' | 'stop') => void) | null>(null)
  const [savedAt, setSavedAt] = useState<{ label: string; path: string } | null>(null)
  const [sort, setSort] = useState<SaveSort>('name')
  const [error, setError] = useState<string | null>(null)
  const alive = useRef(true)

  useEffect(() => {
    function onKey(event: KeyboardEvent) {
      if (event.key === 'Escape') {
        onClose()
      }
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [onClose])

  useEffect(() => {
    return () => {
      alive.current = false
    }
  }, [])

  useEffect(() => {
    if (!runtime) {
      return
    }
    let cancelled = false
    void listAccounts()
      .then((next) => {
        if (!cancelled) {
          setAccounts(next)
        }
      })
      .catch(() => {
        if (!cancelled) {
          setAccounts([])
        }
      })
    return () => {
      cancelled = true
    }
  }, [runtime])

  const sharedTitleId = chosen.every(
    (save) => (save.titleId ?? '') === (chosen[0]?.titleId ?? ''),
  )
    ? (chosen[0]?.titleId?.trim() ?? '')
    : ''
  const needsDecrypt = chosen.some((save) => save.seal === 'encrypted')
  function actionVisible(id: string): boolean {
    if (id === 'decrypt' && chosen.length > 0 && chosen.every((save) => save.seal === 'decrypted')) {
      return false
    }
    if (id === 'encrypt' && chosen.length > 0 && chosen.every((save) => save.seal === 'encrypted')) {
      return false
    }
    return true
  }
  const regionTitleId = useExistingTitle ? sharedTitleId : titleId.trim()
  const running = busy && job?.state === 'running'
  const visibleSaves = arrangeSaves(game.saves, sort, (save) => psnFor(save, accounts))
  const count = game.saves.length
  const visibleCount = visibleSaves.length
  const subject =
    chosen.length === 1
      ? chosen[0]?.saveName || 'this save'
      : `these ${chosen.length} saves`

  function openJob(saves: LibrarySave[]) {
    setChosen(saves)
    setScreen('job')
    setUseExistingTitle(false)
    setTitleId('')
    setAction(null)
    setJob(null)
    setSavedAt(null)
    setError(null)
  }

  function toggleSave(save: LibrarySave) {
    setChecked((current) =>
      current.includes(save.id)
        ? current.filter((id) => id !== save.id)
        : [...current, save.id],
    )
    setError(null)
  }

  async function waitUntilDone(id: number): Promise<SaveJob | null> {
    for (;;) {
      if (!alive.current) {
        return null
      }
      const jobs = await listSaveJobs()
      if (!alive.current) {
        return null
      }
      const mine = jobs.find((item) => item.id === id) ?? null
      if (mine) {
        setJob(mine)
      }
      if (mine && mine.state !== 'running') {
        return mine
      }
      await new Promise((resolve) => window.setTimeout(resolve, 800))
    }
  }

  function waitForRetry(saveName: string, reason: string): Promise<'retry' | 'stop'> {
    return new Promise((resolve) => {
      let remaining = 5
      setRetryState({ seconds: remaining, saveName, reason })
      const finish = (decision: 'retry' | 'stop') => {
        window.clearInterval(timer)
        retryControlRef.current = null
        if (alive.current) {
          setRetryState(null)
        }
        resolve(decision)
      }
      retryControlRef.current = finish
      const timer = window.setInterval(() => {
        if (!alive.current) {
          finish('stop')
          return
        }
        remaining -= 1
        if (remaining <= 0) {
          finish('retry')
        } else {
          setRetryState({ seconds: remaining, saveName, reason })
        }
      }, 1000)
    })
  }

  async function run(operation: string) {
    if (!runtime || chosen.length === 0 || busy) {
      return
    }
    setBusy(true)
    setError(null)
    setSavedAt(null)
    setRetryState(null)
    setBatch(chosen.length > 1 ? { index: 1, total: chosen.length, name: chosen[0].saveName, completed: 0 } : null)
    setAction(operation)
    try {
      for (let i = 0; i < chosen.length; i += 1) {
        const save = chosen[i]
        let finished: SaveJob | null = null
        let autoRetries = 0
        while (alive.current) {
          if (chosen.length > 1) {
            setBatch({ index: i + 1, total: chosen.length, name: save.saveName, completed: i })
          }
          try {
            const started = await startSaveJob({
              saveId: save.id,
              path: save.path,
              source: save.source,
              platform: save.platform,
              titleName: save.titleName,
              saveName: save.saveName,
              operation,
              accountId: operation === 'resign' ? accountHex : null,
              titleId: operation === 'reregion' ? regionTitleId : null,
            })
            if (!alive.current) {
              return
            }
            setJob(started)
            const result = await waitUntilDone(started.id)
            if (!alive.current || !result) {
              return
            }
            if (result.state === 'cancelled') {
              return
            }
            if (result.state === 'completed') {
              finished = result
              break
            }
            const reason = result.error || 'Velocity could not take the save.'
            if (autoRetries >= MAX_AUTO_RETRIES) {
              setError(reason)
              return
            }
            autoRetries += 1
            const decision = await waitForRetry(save.saveName, reason)
            if (decision === 'stop' || !alive.current) {
              setError(reason)
              return
            }
            setError(null)
          } catch (err) {
            const reason = err instanceof Error ? err.message : String(err)
            if (autoRetries >= MAX_AUTO_RETRIES) {
              setError(reason)
              return
            }
            autoRetries += 1
            const decision = await waitForRetry(save.saveName, reason)
            if (decision === 'stop' || !alive.current) {
              setError(reason)
              return
            }
            setError(null)
          }
        }
        if (!alive.current || !finished) {
          return
        }
        if (chosen.length > 1) {
          setBatch({ index: i + 1, total: chosen.length, name: save.saveName, completed: i + 1 })
        }
        if (!finished.outputPath) {
          setError('Velocity finished, but the result did not come back.')
          continue
        }
        const folder = folderOf(save.path)
        const name = resultFileName(save.saveName, finished.operation, finished.outputPath)
        const dest = await pickSavePath({
          title: 'Save the result',
          defaultPath: folder ? `${folder}/${name}` : name,
        })
        if (!alive.current) {
          return
        }
        if (!dest) {
          setSavedAt({ label: 'Downloaded to', path: finished.outputPath })
          continue
        }
        const saved = await saveJobResult(finished.id, dest)
        setSavedAt({ label: 'Saved to', path: saved })
        setError(null)
        try {
          await revealItemInDir(saved)
        } catch {
          // The file is already saved. The path stays in the popup.
        }
      }
    } catch (err) {
      if (alive.current) {
        setError(err instanceof Error ? err.message : String(err))
      }
    } finally {
      retryControlRef.current = null
      if (alive.current) {
        setRetryState(null)
        setBusy(false)
      }
    }
  }

  function actionClass(id: string): string {
    if (action !== id || !job || job.state === 'running') {
      return 'btn btn-small'
    }
    if (job.state === 'completed') {
      return 'btn btn-small is-ok'
    }
    if (job.state === 'failed') {
      return 'btn btn-small is-bad'
    }
    return 'btn btn-small'
  }

  return (
    <div className="modal-backdrop" role="presentation" onClick={onClose}>
      <section
        className="modal modal-wide"
        role="dialog"
        aria-modal="true"
        aria-labelledby="game-saves-title"
        onClick={(event) => event.stopPropagation()}
      >
        <div className="modal-scroll">
          <p className="modal-step">
            {game.titleId ?? 'PPSA not found'}
            {game.platform ? ` · ${game.platform.toUpperCase()}` : ''}
          </p>
          <h2 id="game-saves-title">{game.titleName}</h2>
          {screen === 'pick' ? (
            <>
              <p className="muted">
                {isUnknownGame(game)
                  ? "These saves don't have a title ID. Pick one to choose a job."
                  : `${count === 1 ? '1 save' : `${count} saves`} for this game. Pick one to choose a job.`}
              </p>
              <label className="check-row">
                <input
                  type="checkbox"
                  checked={selectMultiple}
                  onChange={(event) => {
                    setSelectMultiple(event.target.checked)
                    setChecked([])
                  }}
                />
                Select multiple
              </label>
              {selectMultiple && visibleSaves.length > 0 ? (
                <label className="check-row">
                  <input
                    type="checkbox"
                    checked={visibleSaves.every((save) => checked.includes(save.id))}
                    onChange={(event) => {
                      const visibleIds = visibleSaves.map((save) => save.id)
                      if (event.target.checked) {
                        setChecked((current) => Array.from(new Set([...current, ...visibleIds])))
                      } else {
                        setChecked((current) => current.filter((id) => !visibleIds.includes(id)))
                      }
                    }}
                  />
                  Select all
                </label>
              ) : null}
              <label className="field">
                Sort saves
                <select value={sort} onChange={(event) => setSort(event.target.value as SaveSort)}>
                  <option value="newest">Newest</option>
                  <option value="oldest">Oldest</option>
                  <option value="name">Name, A to Z</option>
                  <option value="name-desc">Name, Z to A</option>
                  <option value="account">Account</option>
                  <option value="encrypted">Encrypted only</option>
                  <option value="decrypted">Decrypted only</option>
                  <option value="progress">Progress, highest first</option>
                  <option value="chapter">Chapter, highest first</option>
                </select>
              </label>
              {sort === 'encrypted' || sort === 'decrypted' ? (
                <p className="muted">
                  {visibleCount === 0
                    ? `No ${sort} saves in this list.`
                    : `Showing ${visibleCount} ${sort} ${visibleCount === 1 ? 'save' : 'saves'}.`}
                </p>
              ) : null}
              {visibleCount === 0 ? null : (
              <ul className="save-list">
                {visibleSaves.map((save) => {
                  const picked = checked.includes(save.id)
                  return (
                    <li className="save-list-item" key={save.id}>
                      <button
                        className={picked ? 'save-pick is-selected' : 'save-pick'}
                        type="button"
                        onClick={() => {
                          if (selectMultiple) {
                            toggleSave(save)
                            return
                          }
                          openJob([save])
                        }}
                      >
                        {saveTitle(save, accounts)}
                        <span className="save-list-meta">{saveSourceLabel(save)}</span>
                      </button>
                    </li>
                  )
                })}
              </ul>
              )}
            </>
          ) : (
            <div className="save-actions">
              <p className="muted">
                {initialAction
                  ? `Quick task: ${initialAction === 'resign' ? 'Re-sign' : initialAction === 'encrypt' ? 'Encrypt' : 'Decrypt'} ${subject}.`
                  : `What should Velocity do with ${subject}?`}
              </p>
              <ul className="save-list">
                {chosen.map((save) => (
                  <li className="save-list-item" key={save.id}>
                    {saveTitle(save, accounts)}
                  </li>
                ))}
              </ul>
              <div className="btn-row">
                {ACTIONS.filter((item) => (!initialAction || item.id === initialAction) && actionVisible(item.id)).map((item) => (
                  <button
                    key={item.id}
                    className={actionClass(item.id)}
                    type="button"
                    disabled={!runtime || busy}
                    onClick={() => void run(item.id)}
                  >
                    {item.label}
                  </button>
                ))}
              </div>
              {(!initialAction || initialAction === 'resign') && accounts.length > 0 ? (
                <label className="field">
                  Saved account
                  <select
                    value={accountHex}
                    disabled={!runtime || busy}
                    onChange={(event) => setAccountHex(event.target.value)}
                  >
                    <option value="">Choose a saved account</option>
                    {accounts.map((account) => (
                      <option key={account.accountHex} value={account.accountHex}>
                        {account.psn ?? 'PSN not found'} · {account.accountId}
                      </option>
                    ))}
                  </select>
                </label>
              ) : !initialAction || initialAction === 'resign' ? (
                <p className="muted">Add an account in Accounts before re-signing.</p>
              ) : null}
              {needsDecrypt ? (
                <p className="muted">
                  An encrypted save can be re-signed. Decrypt it first if you want to change the region.
                </p>
              ) : (
                <p className="muted">
                  A decrypted save is encrypted, re-signed, then decrypted again.
                </p>
              )}
              {(!initialAction || initialAction === 'resign') ? (
                <>
                  <button
                    className={actionClass('resign')}
                    type="button"
                    disabled={!runtime || busy || accountHex === ''}
                    onClick={() => void run('resign')}
                  >
                    Re-sign
                  </button>
                </>
              ) : null}
              {!initialAction ? (
                <>
                  <label className="field">
                    New title ID
                    <input
                      value={useExistingTitle ? sharedTitleId : titleId}
                      disabled={!runtime || busy || useExistingTitle}
                      placeholder="PPSA01234"
                      onChange={(event) => setTitleId(event.target.value)}
                    />
                  </label>
                  <label className="check-row">
                    <input
                      type="checkbox"
                      checked={useExistingTitle}
                      disabled={!runtime || busy || sharedTitleId === ''}
                      onChange={(event) => setUseExistingTitle(event.target.checked)}
                    />
                    Use existing
                  </label>
                  <button
                    className={actionClass('reregion')}
                    type="button"
                    disabled={!runtime || busy || regionTitleId === '' || needsDecrypt}
                    onClick={() => void run('reregion')}
                  >
                    Change region
                  </button>
                </>
              ) : null}
            </div>
          )}
        </div>
        {screen === 'job' && (running || job || savedAt || error) ? (
          <div
            className={
              job?.state === 'failed' || error
                ? 'job-status is-bad'
                : !busy && job?.state === 'completed'
                  ? 'job-status is-ok'
                  : 'job-status'
            }
            aria-live="polite"
          >
            {busy ? (
              <>
                {retryState ? (
                  <div className="stack">
                    <p className="error">{retryState.reason}</p>
                    <p className="muted">
                      Retrying {retryState.saveName} in {retryState.seconds}s…
                    </p>
                    <div className="btn-row">
                      <button
                        className="btn btn-small"
                        type="button"
                        onClick={() => retryControlRef.current?.('retry')}
                      >
                        Try again now
                      </button>
                      <button
                        className="btn btn-small"
                        type="button"
                        onClick={() => retryControlRef.current?.('stop')}
                      >
                        Stop
                      </button>
                    </div>
                  </div>
                ) : (
                  <Loading
                    label={
                      batch && batch.total > 1
                        ? `Save ${batch.index} of ${batch.total} (${batch.name}): ${job?.phase || 'Working on the save.'}`
                        : job?.phase || 'Working on the save.'
                    }
                  />
                )}
                {batch && batch.total > 1 && batch.completed > 0 ? (
                  <p className="muted">
                    Completed {batch.completed} of {batch.total} saves.
                  </p>
                ) : null}
              </>
            ) : null}
            {!busy && job && job.state === 'failed' && job.error ? <p className="error">{job.error}</p> : null}
            {!busy && job && job.state === 'completed' ? (
              <p>
                <strong>
                  {batch && batch.total > 1
                    ? `${finishedLine(job.operation).replace(/\.$/, '')} (${batch.completed} of ${batch.total} saves).`
                    : finishedLine(job.operation)}
                </strong>{' '}
                {savedAt ? (
                  <>
                    {savedAt.label} <PathLink path={savedAt.path} />
                  </>
                ) : (
                  job.summary || job.phase
                )}
              </p>
            ) : null}
            {error ? <p className="error">{error}</p> : null}
          </div>
        ) : null}
        <div className="btn-row modal-actions">
          {screen === 'pick' && selectMultiple ? (
            <button
              className="btn btn-small"
              type="button"
              disabled={!checked.some((id) => visibleSaves.some((save) => save.id === id))}
              onClick={() => {
                const saves = checked
                  .map((id) => visibleSaves.find((save) => save.id === id))
                  .filter((save): save is LibrarySave => save !== undefined)
                if (saves.length > 0) {
                  openJob(saves)
                }
              }}
            >
              Next
            </button>
          ) : null}
          {screen === 'job' && !busy && !initialAction ? (
            <button
              className="btn btn-small"
              type="button"
              onClick={() => {
                setScreen('pick')
                setError(null)
              }}
            >
              Back
            </button>
          ) : null}
          {running && job ? (
            <button className="btn btn-small" type="button" onClick={() => void cancelSaveJob(job.id)}>
              Cancel
            </button>
          ) : null}
          <button className="btn btn-small" type="button" onClick={onClose}>
            Close
          </button>
        </div>
      </section>
    </div>
  )
}

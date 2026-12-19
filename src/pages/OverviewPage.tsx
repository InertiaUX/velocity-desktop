import { useState } from 'react'
import { useNavigate } from 'react-router'
import { GameSavesModal } from '../components/GameSavesModal'
import { EmptyState } from '../components/EmptyState'
import { Loading } from '../components/Loading'
import { PathLink } from '../components/PathLink'
import { importLibrarySave, listLibrary, pickFile, pickFolder } from '../lib/core'
import { groupByGame } from '../lib/library'
import type { LibrarySave } from '../lib/types'
import { useDesktop } from '../state/context'

type QuickTask = 'encrypt' | 'decrypt' | 'resign'

type QuickTaskSave = {
  action: QuickTask
  game: ReturnType<typeof groupByGame>[number]
  initialSaves?: LibrarySave[]
  keyId: string
}

function parentPath(path: string): string | null {
  const slash = Math.max(path.lastIndexOf('/'), path.lastIndexOf('\\'))
  return slash > 0 ? path.slice(0, slash) : null
}

function normalizePath(path: string): string {
  return path.replace(/\\/g, '/').replace(/\/+$/, '').replace(/^\/private/, '')
}

function isSameOrInside(candidate: string, root: string): boolean {
  const left = normalizePath(candidate)
  const right = normalizePath(root)
  return left === right || left.startsWith(`${right}/`)
}

export function OverviewPage() {
  const { ready, error, runtime, status, communityEnabled } = useDesktop()
  const navigate = useNavigate()
  const [quickTask, setQuickTask] = useState<QuickTask | null>(null)
  const [quickTaskSave, setQuickTaskSave] = useState<QuickTaskSave | null>(null)
  const [quickTaskError, setQuickTaskError] = useState<string | null>(null)
  const [quickTaskBusy, setQuickTaskBusy] = useState(false)

  async function chooseQuickTaskSource(kind: 'file' | 'folder') {
    if (!quickTask || !runtime || quickTaskBusy) {
      return
    }
    if (!status?.settings.libraryPath) {
      setQuickTaskError('Choose a library folder in Settings before using Quick Tasks.')
      return
    }
    setQuickTaskBusy(true)
    setQuickTaskError(null)
    try {
      const selected = kind === 'file'
        ? await pickFile(`Choose a save file to ${quickTask === 'resign' ? 're-sign' : quickTask}`)
        : await pickFolder(`Choose a save folder to ${quickTask === 'resign' ? 're-sign' : quickTask}`)
      if (!selected) {
        return
      }
      let sourcePath = selected
      if (
        kind === 'file' &&
        (quickTask === 'encrypt' || quickTask === 'resign') &&
        selected.toLowerCase().endsWith('.decrypted')
      ) {
        sourcePath = parentPath(selected) ?? selected
      }
      const importedPath = await importLibrarySave(sourcePath)
      const saves = await listLibrary()
      const matched = saves.filter((item) => isSameOrInside(item.path, importedPath))
      if (matched.length === 0) {
        throw new Error('Velocity could not identify any saves at that location. Choose a save image or a folder containing saves.')
      }
      const eligible = matched.filter((save) => {
        if (quickTask === 'encrypt') return save.seal !== 'encrypted'
        if (quickTask === 'decrypt') return save.seal !== 'decrypted'
        return true
      })
      if (eligible.length === 0) {
        throw new Error(
          quickTask === 'encrypt'
            ? 'Those saves are already encrypted. Choose a decrypted save to encrypt.'
            : 'Those saves are already decrypted. Choose an encrypted save to decrypt.',
        )
      }
      const firstGroup = groupByGame(eligible)[0]
      if (!firstGroup) {
        throw new Error('Velocity could not identify those saves. Choose a save image or save folder.')
      }
      const game = eligible.length === 1 ? firstGroup : { ...firstGroup, saves: eligible }
      setQuickTaskSave({
        action: quickTask,
        game,
        initialSaves: eligible.length === 1 ? [eligible[0]] : undefined,
        keyId: eligible.map((item) => item.id).join(','),
      })
      setQuickTask(null)
    } catch (err) {
      setQuickTaskError(err instanceof Error ? err.message : String(err))
    } finally {
      setQuickTaskBusy(false)
    }
  }

  if (!ready) {
    return <Loading label="Starting Velocity Desktop." />
  }

  return (
    <div className="stack">
      <header className="page-header">
        <h1>Overview</h1>
        <p className="muted">
          Saved consoles on this computer, plus saves found in the library
          folder.{communityEnabled
            ? ' Community is an experimental module for shared PlayStation saves.'
            : ''}{' '}
          Open a console for saves, jobs, and payload status. Download and
          upload saves from Data Transfer.
        </p>
      </header>
      {error ? <p className="error">{error}</p> : null}
      <div className="stat-grid">
        <article className="stat-card">
          <p className="stat-label">Consoles</p>
          <p className="stat-value">{status?.consoleCount ?? 0}</p>
        </article>
        <article className="stat-card">
          <p className="stat-label">Saves</p>
          <p className="stat-value">{status?.libraryCount ?? 0}</p>
        </article>
        <article className="stat-card">
          <p className="stat-label">Active jobs</p>
          <p className="stat-value">{status?.activeJobs ?? 0}</p>
        </article>
        <article className="stat-card">
          <p className="stat-label">Backups</p>
          <p className="stat-value">{status?.backupCount ?? 0}</p>
        </article>
      </div>
      <section className="panel">
        <h2>Quick Tasks</h2>
        <p className="muted">
          Pick a task, then choose a save file or folder. Velocity adds the save to your library if needed.
        </p>
        <div className="btn-row">
          <button className="btn" type="button" disabled={!runtime} onClick={() => { setQuickTask('encrypt'); setQuickTaskError(null) }}>
            Encrypt
          </button>
          <button className="btn" type="button" disabled={!runtime} onClick={() => { setQuickTask('decrypt'); setQuickTaskError(null) }}>
            Decrypt
          </button>
          <button className="btn" type="button" disabled={!runtime} onClick={() => { setQuickTask('resign'); setQuickTaskError(null) }}>
            Re-sign
          </button>
        </div>
      </section>
      <section className="panel">
        <h2>Worker</h2>
        <p className="muted">
          {status?.workerAvailable
            ? 'A Velocity manager answered on this computer or local network.'
            : 'No Velocity manager is answering yet. A save job can still go through Velocity.'}
        </p>
      </section>
      <section className="panel">
        <h2>Local core</h2>
        <dl className="meta-list">
          <div>
            <dt>Core API</dt>
            <dd>{status?.coreApiVersion ?? 'unavailable'}</dd>
          </div>
          <div>
            <dt>Database</dt>
            <dd>{status?.sqliteReady ? 'Ready' : 'Not ready'}</dd>
          </div>
          <div>
            <dt>Library folder</dt>
            <dd>
              {status?.settings.libraryPath ? (
                <PathLink path={status.settings.libraryPath} />
              ) : (
                'Not chosen yet'
              )}
            </dd>
          </div>
          <div>
            <dt>Backup folder</dt>
            <dd>
              {status?.settings.backupPath ? (
                <PathLink path={status.settings.backupPath} />
              ) : (
                'Not chosen yet'
              )}
            </dd>
          </div>
        </dl>
      </section>
      <EmptyState
        title="Nothing imported yet"
        body="Choose a library folder in Settings, then import saves from files or a connected console."
      />
      {quickTask ? (
        <div className="modal-backdrop" role="presentation" onClick={() => setQuickTask(null)}>
          <section className="modal" role="dialog" aria-modal="true" aria-labelledby="quick-task-title" onClick={(event) => event.stopPropagation()}>
            <p className="modal-step">Quick Tasks</p>
            <h2 id="quick-task-title">{quickTask === 'resign' ? 'Re-sign a save' : `${quickTask[0].toUpperCase()}${quickTask.slice(1)} a save`}</h2>
            <p className="muted">
              Choose a save file or its folder. For decrypted saves, choose the folder when possible so PARAM.SFO and the other save files stay together.
            </p>
            {!status?.settings.libraryPath ? (
              <p className="error">Choose a library folder before running a Quick Task.</p>
            ) : (
              <div className="btn-row">
                <button className="btn" type="button" disabled={quickTaskBusy} onClick={() => void chooseQuickTaskSource('file')}>
                  Choose a file
                </button>
                <button className="btn" type="button" disabled={quickTaskBusy} onClick={() => void chooseQuickTaskSource('folder')}>
                  Choose a folder
                </button>
              </div>
            )}
            {quickTaskBusy ? <Loading label="Preparing the selected save." /> : null}
            {quickTaskError ? <p className="error">{quickTaskError}</p> : null}
            {!status?.settings.libraryPath ? (
              <button className="btn" type="button" onClick={() => { setQuickTask(null); navigate('/settings') }}>
                Open Settings
              </button>
            ) : null}
            <div className="btn-row modal-actions">
              <button className="btn" type="button" disabled={quickTaskBusy} onClick={() => setQuickTask(null)}>Close</button>
            </div>
          </section>
        </div>
      ) : null}
      {quickTaskSave ? (
        <GameSavesModal
          key={`${quickTaskSave.keyId}-${quickTaskSave.action}`}
          game={quickTaskSave.game}
          runtime={Boolean(runtime)}
          initialSaves={quickTaskSave.initialSaves}
          initialAction={quickTaskSave.action}
          onClose={() => setQuickTaskSave(null)}
        />
      ) : null}
    </div>
  )
}

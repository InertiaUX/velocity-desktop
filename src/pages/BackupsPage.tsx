import { useEffect, useState } from 'react'
import { EmptyState } from '../components/EmptyState'
import { listBackupRuns } from '../lib/core'
import type { BackupRun } from '../lib/types'
import { useDesktop } from '../state/context'

export function BackupsPage() {
  const { status, runtime } = useDesktop()
  const backupPath = status?.settings.backupPath
  const [runs, setRuns] = useState<BackupRun[]>([])
  const [error, setError] = useState<string | null>(null)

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
    return () => {
      cancelled = true
    }
  }, [runtime, status?.backupCount])

  return (
    <div className="stack">
      <header className="page-header">
        <h1>Backups</h1>
        <p className="muted">
          Local Data Transfer backups land under your backup folder. Start Backup
          all from a paired console.
        </p>
      </header>
      <section className="panel">
        <h2>Backup folder</h2>
        <p className="muted">
          {backupPath
            ? backupPath
            : 'No backup folder chosen yet. Choose one in Settings, or set a library folder.'}
        </p>
      </section>
      {error ? <p className="error">{error}</p> : null}
      {runs.length === 0 ? (
        <EmptyState
          title="No backups yet"
          body="Pair a PlayStation, then use Backup all saves on that console. Encrypted dumps and manifests will show up here."
        />
      ) : (
        <section className="panel">
          <h2>Recent backups</h2>
          <ul className="pair-wait-list">
            {runs.map((run) => (
              <li key={`${run.consoleId}-${run.stamp}`} className={run.hasManifest ? 'is-done' : 'is-waiting'}>
                <span>{run.hasManifest ? 'Ready' : 'Partial'}</span>
                <span className="path">
                  {run.consoleId} · {run.stamp}
                </span>
                <span className="muted">{run.path}</span>
              </li>
            ))}
          </ul>
        </section>
      )}
    </div>
  )
}

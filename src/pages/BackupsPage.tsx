import { useEffect, useMemo, useState } from 'react'
import { EmptyState } from '../components/EmptyState'
import { Loading } from '../components/Loading'
import { RestoreWizard } from '../components/RestoreWizard'
import { listBackupRuns } from '../lib/core'
import type { BackupRun } from '../lib/types'
import { useDesktop } from '../state/context'

export function BackupsPage() {
  const { status, runtime, consoles } = useDesktop()
  const backupPath = status?.settings.backupPath
  const [runs, setRuns] = useState<BackupRun[]>([])
  const [error, setError] = useState<string | null>(null)
  const [loading, setLoading] = useState(runtime)
  const queryKey = `${runtime}:${status?.backupCount ?? 0}`
  const [seenQuery, setSeenQuery] = useState(queryKey)
  if (seenQuery !== queryKey) {
    setSeenQuery(queryKey)
    setLoading(runtime)
  }
  const [restorePath, setRestorePath] = useState<string | null>(null)
  const [restoreConsoleId, setRestoreConsoleId] = useState<string | null>(null)
  const paired = useMemo(
    () =>
      consoles.filter(
        (console) => console.kind === 'playstation' && console.linkState === 'linked',
      ),
    [consoles],
  )
  const restoreConsole =
    paired.find((console) => console.id === restoreConsoleId) ?? paired[0] ?? null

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

  return (
    <div className="stack">
      <header className="page-header">
        <h1>Backups</h1>
        <p className="muted">
          Local Data Transfer backups land under your backup folder. Start Backup
          all from a paired console, or restore a finished backup back to one.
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
      {loading ? <Loading label="Looking for backups." /> : null}
      {!loading && runs.length === 0 ? (
        <EmptyState
          title="No backups yet"
          body="Pair a PlayStation, then use Backup all on that console. Finished backups show up here and can be restored."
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
                {run.hasManifest ? (
                  <button
                    className="btn btn-small"
                    type="button"
                    disabled={!runtime || paired.length === 0}
                    onClick={() => {
                      setRestorePath(run.path)
                      setRestoreConsoleId(
                        paired.find((console) => console.id === run.consoleId)?.id ??
                          paired[0]?.id ??
                          null,
                      )
                    }}
                  >
                    Restore
                  </button>
                ) : null}
              </li>
            ))}
          </ul>
        </section>
      )}
      {paired.length === 0 && runs.some((run) => run.hasManifest) ? (
        <p className="muted">Pair a PlayStation before restoring a backup.</p>
      ) : null}
      {restoreConsole && restorePath ? (
        <RestoreWizard
          key={`${restoreConsole.id}-${restorePath}`}
          console={restoreConsole}
          runtime={Boolean(runtime)}
          initialPath={restorePath}
          onClose={() => setRestorePath(null)}
        />
      ) : null}
    </div>
  )
}

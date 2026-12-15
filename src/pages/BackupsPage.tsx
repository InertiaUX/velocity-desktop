import { EmptyState } from '../components/EmptyState'
import { useDesktop } from '../state/context'

export function BackupsPage() {
  const { status } = useDesktop()
  const backupPath = status?.settings.backupPath

  return (
    <div className="stack">
      <header className="page-header">
        <h1>Backups</h1>
        <p className="muted">
          Keep local backup versions and restore a previous save from a folder you
          choose.
        </p>
      </header>
      <section className="panel">
        <h2>Backup folder</h2>
        <p className="muted">
          {backupPath
            ? backupPath
            : 'No backup folder chosen yet. External drives and NAS paths can be selected later from Settings.'}
        </p>
      </section>
      <EmptyState
        title="No backups yet"
        body="Manual backups, versions, and restore checks will use the backup folder once that engine is in place."
      />
    </div>
  )
}

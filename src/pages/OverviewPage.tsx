import { EmptyState } from '../components/EmptyState'
import { Loading } from '../components/Loading'
import { PathLink } from '../components/PathLink'
import { useDesktop } from '../state/context'

export function OverviewPage() {
  const { ready, error, status, communityEnabled } = useDesktop()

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
    </div>
  )
}

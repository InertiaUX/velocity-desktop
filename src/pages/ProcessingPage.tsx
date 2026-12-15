import { EmptyState } from '../components/EmptyState'

export function ProcessingPage() {
  return (
    <div className="stack">
      <header className="page-header">
        <h1>Processing</h1>
        <p className="muted">
          Decrypt, encrypt, re-sign, and inspect jobs through a compatible worker.
        </p>
      </header>
      <EmptyState
        title="No processing provider connected"
        body="Velocity Desktop will submit jobs through the worker contract. The React window will not run save transforms itself."
      />
    </div>
  )
}

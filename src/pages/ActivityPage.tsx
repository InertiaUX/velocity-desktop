import { useDesktop } from '../state/context'

export function ActivityPage() {
  const { activity } = useDesktop()

  return (
    <div className="stack">
      <header className="page-header">
        <h1>Activity</h1>
        <p className="muted">Local events from the desktop core.</p>
      </header>
      <section className="panel">
        {activity.length === 0 ? (
          <p className="muted">No activity recorded yet.</p>
        ) : (
          <ul className="activity-list">
            {activity.map((event) => (
              <li key={event.id}>
                <div>
                  <strong>{event.kind}</strong>
                  <p>{event.message}</p>
                </div>
                <time dateTime={event.createdAt}>{event.createdAt}</time>
              </li>
            ))}
          </ul>
        )}
      </section>
    </div>
  )
}

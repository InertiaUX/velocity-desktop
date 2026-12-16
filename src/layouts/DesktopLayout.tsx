import { useState } from 'react'
import { NavLink, Outlet } from 'react-router'
import { Logo } from '../components/Logo'
import { CHANGELOG } from '../lib/changelog'
import { reportIssue } from '../lib/support'
import { useDesktop } from '../state/context'

const workspaceNav = [
  { to: '/', label: 'Overview', end: true },
  { to: '/consoles', label: 'Consoles' },
  { to: '/accounts', label: 'Accounts' },
  { to: '/library', label: 'Save Library' },
  { to: '/transfer', label: 'Data Transfer' },
]

const appNav = [
  { to: '/activity', label: 'Activity' },
  { to: '/settings', label: 'Settings' },
]

export function DesktopLayout() {
  const { status } = useDesktop()
  const consoleCount = status?.consoleCount ?? 0
  const accountCount = status?.accountCount ?? 0
  const version = status?.appVersion ?? ''
  const [notesOpen, setNotesOpen] = useState(false)

  return (
    <div className="desktop-shell">
      <a className="skip-link" href="#main">
        Skip to content
      </a>
      <aside className="sidebar">
        <div className="brand-block">
          <Logo />
          <button className="version-link" type="button" onClick={() => setNotesOpen(true)}>
            {version ? `Version ${version}` : 'Version'}
          </button>
        </div>
        <nav className="nav" aria-label="Workspace">
          <p className="nav-heading">Workspace</p>
          {workspaceNav.map((item) => (
            <NavLink key={item.to} to={item.to} end={item.end}>
              <span>{item.label}</span>
              {item.to === '/consoles' && consoleCount > 0 ? (
                <span className="nav-count">{consoleCount}</span>
              ) : null}
              {item.to === '/accounts' && accountCount > 0 ? (
                <span className="nav-count">{accountCount}</span>
              ) : null}
            </NavLink>
          ))}
        </nav>
        <nav className="nav" aria-label="Application">
          <p className="nav-heading">Application</p>
          {appNav.map((item) => (
            <NavLink key={item.to} to={item.to}>
              {item.label}
            </NavLink>
          ))}
        </nav>
        <div className="sidebar-foot">
          <button
            className="version-link"
            type="button"
            onClick={() => void reportIssue(version)}
          >
            Report an issue
          </button>
        </div>
      </aside>
      {notesOpen ? (
        <div className="modal-backdrop" role="presentation" onClick={() => setNotesOpen(false)}>
          <section
            className="modal"
            role="dialog"
            aria-modal="true"
            aria-labelledby="whats-new-title"
            onClick={(event) => event.stopPropagation()}
          >
            <p className="modal-step">Velocity Beta {version}</p>
            <h2 id="whats-new-title">What's new</h2>
            {CHANGELOG.map((entry) => (
              <div key={entry.version}>
                <h3>{entry.version}</h3>
                <ul className="note-list">
                  {entry.notes.map((note) => (
                    <li key={note}>{note}</li>
                  ))}
                </ul>
              </div>
            ))}
            <div className="btn-row modal-actions">
              <button className="btn btn-small" type="button" onClick={() => setNotesOpen(false)}>
                Close
              </button>
            </div>
          </section>
        </div>
      ) : null}
      <div className="main">
        <header className="topbar">
          <strong>Velocity Desktop</strong>
        </header>
        <main id="main" className="main-inner">
          <Outlet />
        </main>
      </div>
    </div>
  )
}

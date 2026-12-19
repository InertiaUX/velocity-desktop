import { useEffect, useState } from 'react'
import { listen } from '@tauri-apps/api/event'
import { NavLink, Outlet, useNavigate } from 'react-router'
import { Logo } from '../components/Logo'
import { CHANGELOG } from '../lib/changelog'
import { donateToVelocity, reportIssue } from '../lib/support'
import { importLibrarySave, isDesktopRuntime, takeOpenedFiles } from '../lib/core'
import { useDesktop } from '../state/context'

type NavItem = {
  to: string
  label: string
  end?: boolean
  module?: boolean
}

const workspaceNav: NavItem[] = [
  { to: '/', label: 'Overview', end: true },
  { to: '/consoles', label: 'Consoles' },
]

const saveNav: NavItem[] = [
  { to: '/library', label: 'Save Library' },
  { to: '/transfer', label: 'Data Transfer' },
  { to: '/community', label: 'Community', module: true },
]

const toolNav: NavItem[] = [
  { to: '/payloads', label: 'Payloads' },
  { to: '/modules', label: 'Modules' },
  { to: '/accounts', label: 'Accounts' },
]

const appNav: NavItem[] = [
  { to: '/activity', label: 'Activity' },
  { to: '/settings', label: 'Settings' },
]

function NavGroup({
  label,
  items,
  consoleCount,
  accountCount,
}: {
  label: string
  items: NavItem[]
  consoleCount: number
  accountCount: number
}) {
  if (items.length === 0) {
    return null
  }
  return (
    <nav className="nav" aria-label={label}>
      <p className="nav-heading">{label}</p>
      {items.map((item) => (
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
  )
}

export function DesktopLayout() {
  const { status, communityEnabled } = useDesktop()
  const consoleCount = status?.consoleCount ?? 0
  const accountCount = status?.accountCount ?? 0
  const version = status?.appVersion ?? ''
  const [notesOpen, setNotesOpen] = useState(false)
  const navigate = useNavigate()
  const visibleSaves = saveNav.filter((item) => !item.module || communityEnabled)

  useEffect(() => {
    if (!isDesktopRuntime()) return
    let active = true
    let unlisten: (() => void) | undefined
    const openFiles = async (paths: string[]) => {
      let last: string | null = null
      let openError: string | null = null
      for (const path of paths) {
        try { last = await importLibrarySave(path) }
        catch (error) { openError = error instanceof Error ? error.message : String(error) }
      }
      if (active && (last || openError)) navigate('/library', { state: { openedSavePath: last, openedSaveError: openError } })
    }
    void listen<string[]>('velocity-open-files', (event) => { void openFiles(event.payload) }).then((stop) => { unlisten = stop })
    void takeOpenedFiles().then((paths) => { if (paths.length) void openFiles(paths) }).catch(() => undefined)
    return () => { active = false; unlisten?.() }
  }, [navigate])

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
        <NavGroup
          label="Workspace"
          items={workspaceNav}
          consoleCount={consoleCount}
          accountCount={accountCount}
        />
        <NavGroup
          label="Saves"
          items={visibleSaves}
          consoleCount={consoleCount}
          accountCount={accountCount}
        />
        <NavGroup
          label="Tools"
          items={toolNav}
          consoleCount={consoleCount}
          accountCount={accountCount}
        />
        <NavGroup
          label="Application"
          items={appNav}
          consoleCount={consoleCount}
          accountCount={accountCount}
        />
        <div className="sidebar-foot">
          <button
            className="version-link"
            type="button"
            onClick={() => void reportIssue(version)}
          >
            Report an issue
          </button>
          <button
            className="version-link"
            type="button"
            onClick={() => void donateToVelocity()}
          >
            Donate to Velocity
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

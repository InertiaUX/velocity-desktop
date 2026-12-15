import { NavLink, Outlet } from 'react-router'
import { Logo } from '../components/Logo'
import { useDesktop } from '../state/context'

const workspaceNav = [
  { to: '/', label: 'Overview', end: true },
  { to: '/consoles', label: 'Consoles' },
  { to: '/library', label: 'Save Library' },
  { to: '/processing', label: 'Processing' },
  { to: '/backups', label: 'Backups' },
]

const appNav = [
  { to: '/activity', label: 'Activity' },
  { to: '/settings', label: 'Settings' },
]

export function DesktopLayout() {
  const { status } = useDesktop()
  const consoleCount = status?.consoleCount ?? 0

  return (
    <div className="desktop-shell">
      <a className="skip-link" href="#main">
        Skip to content
      </a>
      <aside className="sidebar">
        <Logo />
        <p className="mode-label">Local mode</p>
        <nav className="nav" aria-label="Workspace">
          <p className="nav-heading">Workspace</p>
          {workspaceNav.map((item) => (
            <NavLink key={item.to} to={item.to} end={item.end}>
              <span>{item.label}</span>
              {item.to === '/consoles' && consoleCount > 0 ? (
                <span className="nav-count">{consoleCount}</span>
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
      </aside>
      <div className="main">
        <header className="topbar">
          <strong>Velocity Desktop</strong>
          <span className="badge">Local mode</span>
        </header>
        <main id="main" className="main-inner">
          <Outlet />
        </main>
      </div>
    </div>
  )
}

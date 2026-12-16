import { HashRouter, Navigate, Route, Routes } from 'react-router'
import { DesktopLayout } from './layouts/DesktopLayout'
import { AccountsPage } from './pages/AccountsPage'
import { ActivityPage } from './pages/ActivityPage'
import { ConsolesPage } from './pages/ConsolesPage'
import { DataTransferPage } from './pages/DataTransferPage'
import { OverviewPage } from './pages/OverviewPage'
import { SaveLibraryPage } from './pages/SaveLibraryPage'
import { SettingsPage } from './pages/SettingsPage'
import { DesktopProvider } from './state/desktop'

export default function App() {
  return (
    <DesktopProvider>
      <HashRouter>
        <Routes>
          <Route element={<DesktopLayout />}>
            <Route index element={<OverviewPage />} />
            <Route path="consoles" element={<ConsolesPage />} />
            <Route path="accounts" element={<AccountsPage />} />
            <Route path="library" element={<SaveLibraryPage />} />
            <Route path="transfer" element={<DataTransferPage />} />
            <Route path="backups" element={<Navigate to="/transfer" replace />} />
            <Route path="activity" element={<ActivityPage />} />
            <Route path="settings" element={<SettingsPage />} />
          </Route>
        </Routes>
      </HashRouter>
    </DesktopProvider>
  )
}

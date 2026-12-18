import { HashRouter, Navigate, Route, Routes } from 'react-router'
import { DesktopLayout } from './layouts/DesktopLayout'
import { AccountsPage } from './pages/AccountsPage'
import { ActivityPage } from './pages/ActivityPage'
import { ConsolesPage } from './pages/ConsolesPage'
import { DataTransferPage } from './pages/DataTransferPage'
import { ModulesPage } from './pages/ModulesPage'
import { PayloadsPage } from './pages/PayloadsPage'
import { OverviewPage } from './pages/OverviewPage'
import { CommunityPage } from './pages/CommunityPage'
import { SaveLibraryPage } from './pages/SaveLibraryPage'
import { SettingsPage } from './pages/SettingsPage'
import { useDesktop } from './state/context'
import { DesktopProvider } from './state/desktop'

function CommunityRoute() {
  const { communityEnabled } = useDesktop()
  if (!communityEnabled) {
    return <Navigate to="/settings" replace />
  }
  return <CommunityPage />
}

export default function App() {
  return (
    <DesktopProvider>
      <HashRouter>
        <Routes>
          <Route element={<DesktopLayout />}>
            <Route index element={<OverviewPage />} />
            <Route path="consoles" element={<ConsolesPage />} />
            <Route path="console" element={<Navigate to="/consoles" replace />} />
            <Route path="payloads" element={<PayloadsPage />} />
            <Route path="modules" element={<ModulesPage />} />
            <Route path="accounts" element={<AccountsPage />} />
            <Route path="library" element={<SaveLibraryPage />} />
            <Route path="community" element={<CommunityRoute />} />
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

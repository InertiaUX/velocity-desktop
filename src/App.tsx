import { HashRouter, Route, Routes } from 'react-router'
import { DesktopLayout } from './layouts/DesktopLayout'
import { ActivityPage } from './pages/ActivityPage'
import { BackupsPage } from './pages/BackupsPage'
import { ConsolesPage } from './pages/ConsolesPage'
import { OverviewPage } from './pages/OverviewPage'
import { ProcessingPage } from './pages/ProcessingPage'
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
            <Route path="library" element={<SaveLibraryPage />} />
            <Route path="processing" element={<ProcessingPage />} />
            <Route path="backups" element={<BackupsPage />} />
            <Route path="activity" element={<ActivityPage />} />
            <Route path="settings" element={<SettingsPage />} />
          </Route>
        </Routes>
      </HashRouter>
    </DesktopProvider>
  )
}

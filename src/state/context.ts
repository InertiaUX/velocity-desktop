import { createContext, useContext } from 'react'
import type {
  ActivityEvent,
  ConsoleRecord,
  CoreStatus,
  DesktopSettings,
  ModulesFolder,
} from '../lib/types'

export type DesktopContextValue = {
  ready: boolean
  runtime: boolean
  error: string | null
  status: CoreStatus | null
  activity: ActivityEvent[]
  consoles: ConsoleRecord[]
  modules: ModulesFolder | null
  communityEnabled: boolean
  refresh: () => Promise<void>
  refreshModules: () => Promise<void>
  saveSettings: (settings: DesktopSettings) => Promise<void>
}

export const DesktopContext = createContext<DesktopContextValue | null>(null)

export function useDesktop(): DesktopContextValue {
  const value = useContext(DesktopContext)
  if (!value) {
    throw new Error('useDesktop must be used inside DesktopProvider')
  }
  return value
}

import { invoke } from '@tauri-apps/api/core'
import { open } from '@tauri-apps/plugin-dialog'
import { openUrl } from '@tauri-apps/plugin-opener'
import type {
  ActivityEvent,
  BackupRun,
  BackupStatus,
  ConsoleRecord,
  CoreStatus,
  DesktopSettings,
  LibrarySave,
  PairingStatus,
  UsbAccount,
} from './types'

export function isDesktopRuntime(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window
}

export async function getCoreStatus(): Promise<CoreStatus> {
  return invoke<CoreStatus>('core_status')
}

export async function getSettings(): Promise<DesktopSettings> {
  return invoke<DesktopSettings>('get_settings')
}

export async function updateSettings(
  settings: DesktopSettings,
): Promise<DesktopSettings> {
  return invoke<DesktopSettings>('update_settings', { settings })
}

export async function listActivity(limit = 50): Promise<ActivityEvent[]> {
  return invoke<ActivityEvent[]>('list_activity', { limit })
}

export async function listLibrary(): Promise<LibrarySave[]> {
  return invoke<LibrarySave[]>('list_library')
}

export async function listConsoles(): Promise<ConsoleRecord[]> {
  return invoke<ConsoleRecord[]>('list_consoles')
}

export async function addConsole(
  address: string,
  port?: number,
): Promise<ConsoleRecord> {
  return invoke<ConsoleRecord>('add_console', { address, port })
}

export async function discoverConsoles(): Promise<ConsoleRecord[]> {
  return invoke<ConsoleRecord[]>('discover_consoles')
}

export async function refreshConsoles(): Promise<ConsoleRecord[]> {
  return invoke<ConsoleRecord[]>('refresh_consoles')
}

export async function probeConsole(id: string): Promise<ConsoleRecord> {
  return invoke<ConsoleRecord>('probe_console', { id })
}

export async function forgetConsole(id: string): Promise<void> {
  return invoke('forget_console', { id })
}

export async function discoverPlaystations(): Promise<ConsoleRecord[]> {
  return invoke<ConsoleRecord[]>('discover_playstations')
}

export async function addPlaystation(address: string): Promise<ConsoleRecord> {
  return invoke<ConsoleRecord>('add_playstation', { address })
}

export async function findUsbAccounts(path: string): Promise<UsbAccount[]> {
  return invoke<UsbAccount[]>('find_usb_accounts', { path })
}

export async function linkConsole(
  id: string,
  accountId?: string,
  usbPath?: string,
  usbAccount?: string,
): Promise<ConsoleRecord> {
  return invoke<ConsoleRecord>('link_console', {
    id,
    accountId,
    usbPath,
    usbAccount,
  })
}

export async function unpairConsole(id: string): Promise<ConsoleRecord> {
  return invoke<ConsoleRecord>('unpair_console', { id })
}

export async function startPairingService(id: string): Promise<PairingStatus> {
  return invoke<PairingStatus>('start_pairing', { id })
}

export async function pairingStatus(): Promise<PairingStatus> {
  return invoke<PairingStatus>('pairing_status')
}

export async function cancelPairingService(generation?: number): Promise<PairingStatus> {
  return invoke<PairingStatus>('cancel_pairing', { generation })
}

export async function startConsoleBackup(id: string): Promise<BackupStatus> {
  return invoke<BackupStatus>('start_console_backup', { id })
}

export async function backupStatus(): Promise<BackupStatus> {
  return invoke<BackupStatus>('backup_status')
}

export async function cancelBackup(generation?: number): Promise<BackupStatus> {
  return invoke<BackupStatus>('cancel_backup', { generation })
}

export async function listBackupRuns(): Promise<BackupRun[]> {
  return invoke<BackupRun[]>('list_backup_runs')
}

export async function openConsoleDashboard(
  address: string,
  port: number,
): Promise<void> {
  await openUrl(`http://${address}:${port}/`)
}

export async function pickFolder(title: string): Promise<string | null> {
  const selected = await open({
    title,
    directory: true,
    multiple: false,
  })
  return typeof selected === 'string' ? selected : null
}

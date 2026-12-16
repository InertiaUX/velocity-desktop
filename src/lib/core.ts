import { invoke } from '@tauri-apps/api/core'
import { open } from '@tauri-apps/plugin-dialog'
import { openUrl } from '@tauri-apps/plugin-opener'
import type {
  ActivityEvent,
  BackupRun,
  BackupStatus,
  RestoreStatus,
  SaveJob,
  ConsoleRecord,
  PsnAccount,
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

export async function importLibrarySave(path: string): Promise<string> {
  return invoke<string>('import_library_save', { path })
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

export async function listAccounts(): Promise<PsnAccount[]> {
  return invoke<PsnAccount[]>('list_accounts')
}

export async function checkAccounts(): Promise<PsnAccount[]> {
  return invoke<PsnAccount[]>('check_accounts')
}

export async function addPsnAccount(psn: string): Promise<PsnAccount[]> {
  return invoke<PsnAccount[]>('add_psn_account', { psn })
}

export async function removeAccount(accountHex: string): Promise<PsnAccount[]> {
  return invoke<PsnAccount[]>('remove_account', { accountHex })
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

export async function renameConsole(id: string, name: string): Promise<ConsoleRecord> {
  return invoke<ConsoleRecord>('rename_console', { id, name })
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

export async function backupFolderSpace(): Promise<number> {
  return invoke<number>('backup_folder_space')
}

export async function backupStatus(): Promise<BackupStatus> {
  return invoke<BackupStatus>('backup_status')
}

export async function cancelBackup(generation?: number): Promise<BackupStatus> {
  return invoke<BackupStatus>('cancel_backup', { generation })
}

export async function chooseBackupSaves(
  generation: number,
  entryIds: number[],
): Promise<BackupStatus> {
  return invoke<BackupStatus>('choose_console_backup', { generation, entryIds })
}

export async function finishBackup(generation: number): Promise<BackupStatus> {
  return invoke<BackupStatus>('finish_console_backup', { generation })
}

export async function confirmBackupReady(generation: number): Promise<BackupStatus> {
  return invoke<BackupStatus>('confirm_console_backup', { generation })
}

export async function listBackupRuns(): Promise<BackupRun[]> {
  return invoke<BackupRun[]>('list_backup_runs')
}

export async function startConsoleRestore(
  id: string,
  path: string,
): Promise<RestoreStatus> {
  return invoke<RestoreStatus>('start_console_restore', { id, path })
}

export async function restoreStatus(): Promise<RestoreStatus> {
  return invoke<RestoreStatus>('restore_status')
}

export async function cancelRestore(generation?: number): Promise<RestoreStatus> {
  return invoke<RestoreStatus>('cancel_restore', { generation })
}

export async function startSaveJob(request: {
  saveId: string
  path: string
  source: string
  platform: string | null
  titleName: string
  saveName: string
  operation: string
  accountId?: string | null
  titleId?: string | null
}): Promise<SaveJob> {
  return invoke<SaveJob>('start_save_job', { request })
}

export async function listSaveJobs(): Promise<SaveJob[]> {
  return invoke<SaveJob[]>('list_save_jobs')
}

export async function cancelSaveJob(id: number): Promise<void> {
  return invoke('cancel_save_job', { id })
}

export async function saveJobResult(id: number, dest: string): Promise<string> {
  return invoke<string>('save_job_result', { id, dest })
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

export async function pickFile(title: string): Promise<string | null> {
  const selected = await open({
    title,
    directory: false,
    multiple: false,
  })
  return typeof selected === 'string' ? selected : null
}

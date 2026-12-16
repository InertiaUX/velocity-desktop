export type DesktopSettings = {
  libraryPath: string | null
  backupPath: string | null
  pairingKeyHelper?: string | null
  pairingApiUrl?: string | null
  autoUpdate?: boolean | null
  pairingHostName?: string | null
}

export type CoreStatus = {
  appName: string
  appVersion: string
  coreApiVersion: string
  localMode: boolean
  sqliteReady: boolean
  dataDir: string
  dbPath: string
  settings: DesktopSettings
  consoleCount: number
  accountCount: number
  libraryCount: number
  activeJobs: number
  backupCount: number
  workerAvailable: boolean
}

export type ActivityEvent = {
  id: number
  createdAt: string
  kind: string
  message: string
}

export type ConsoleRecord = {
  id: string
  address: string
  port: number
  name: string
  source: string
  kind: string
  linkState: string
  engineRunning: boolean
  reachable: boolean
  environment: string | null
  managerVersion: string | null
  adapter: string | null
  payload: string | null
  hostId: string | null
  hostType: string | null
  firmware: string | null
  firmwareLabel: string | null
  accountSaved: boolean
  accountHint: string | null
  linkMethod: string | null
  standby: boolean
  hardwareVerified: boolean
  lastSeenAt: string | null
  lastBeaconAt: string | null
  lastProbeAt: string | null
  pairedAt: string | null
  lastError: string | null
  createdAt: string
  managerRunning: boolean
  managerPort: number | null
}

export type PsnAccount = {
  accountId: string
  accountHex: string
  psn: string | null
  source: string
  consoleName: string | null
}

export type UsbAccount = {
  hint: string
  hex: string
}

export type PairingStatus = {
  active: boolean
  consoleId: string | null
  consoleName: string | null
  searchSeen: boolean
  connected: boolean
  apiReady: boolean
  paired: boolean
  message: string
  error: string | null
  generation: number
}

export type LibrarySave = {
  id: string
  titleId: string | null
  titleName: string
  saveName: string
  platform: string | null
  source: string
  path: string
  coverDataUrl: string | null
  accountId: string | null
  seal: 'encrypted' | 'decrypted' | null
  createdAt: number | null
}

export type BackupChoice = {
  id: number
  title: string
  titleId: string | null
  titleName: string | null
  owner: string
  size: number
  downloaded: boolean
}

export type BackupStatus = {
  active: boolean
  consoleId: string | null
  consoleName: string | null
  phase: string
  currentEntryId: number | null
  completedEntries: number
  totalEntries: number
  bytesWritten: number
  transferring: boolean
  currentFile: string | null
  bytesReceived: number
  bytesTotal: number | null
  outputDir: string | null
  error: string | null
  done: boolean
  generation: number
  awaitingSelection: boolean
  choices: BackupChoice[]
  awaitingReady: boolean
  powerDeadlineUnixMs: number | null
  powerWindowMs: number
  preparing: boolean
  freeBytes: number | null
}

export type BackupRun = {
  consoleId: string
  stamp: string
  path: string
  hasManifest: boolean
}

export type SaveJob = {
  id: number
  operation: string
  saveId: string
  saveName: string
  titleName: string
  route: string
  phase: string
  state: string
  error: string | null
  summary: string | null
  outputPath: string | null
}

export type RestoreStatus = {
  active: boolean
  consoleId: string | null
  consoleName: string | null
  phase: string
  currentEntryId: number | null
  completedEntries: number
  totalEntries: number
  bytesSent: number
  backupPath: string | null
  error: string | null
  done: boolean
  generation: number
}

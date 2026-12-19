export type DesktopSettings = {
  libraryPath: string | null
  backupPath: string | null
  pairingKeyHelper?: string | null
  pairingApiUrl?: string | null
  autoUpdate?: boolean | null
  reportErrors?: boolean | null
  pairingHostName?: string | null
  payloadPath?: string | null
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
  progressPercent: number | null
  progressChapter: number | null
  saveDescription: string | null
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

export type Ps5User = {
  userId: string
  name: string
  onlineId: string | null
}

export type Ps5Title = {
  titleId: string
  titleName: string | null
}

export type BackupRun = {
  consoleId: string
  stamp: string
  path: string
  hasManifest: boolean
  saves: BackupChoice[]
  users: Ps5User[]
  titles: Ps5Title[]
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

export type CommunityInspect = {
  path: string
  titleId: string | null
  titleName: string
  saveName: string
  platform: string | null
  seal: 'encrypted' | 'decrypted' | null
  size: number
  kind: string
  coverDataUrl: string | null
  accountPresent: boolean
  shareReady: boolean
}

export type CommunityShareFile = {
  name: string
  size: number
}

export type CommunitySharePackage = {
  shareDir: string
  files: CommunityShareFile[]
  overLimit: boolean
  size: number
  titleId: string | null
  titleName: string
  saveName: string
  description: string
  coverDataUrl: string | null
  repoName: string
  releaseTag: string
  releaseTitle: string
  releaseNotes: string
  githubNewUrl: string
  listingIssueUrl: string
}

export type GithubAccount = {
  connected: boolean
  configured: boolean
  username: string | null
  installUrl: string | null
  installed: boolean | null
}

export type GithubDeviceStart = {
  userCode: string
  verificationUri: string
  expiresIn: number
  interval: number
  installUrl: string | null
}

export type GithubDeviceStatus = {
  state: string
  userCode: string | null
  verificationUri: string | null
  username: string | null
  installUrl: string | null
  installed: boolean | null
  error: string | null
}

export type GithubShareStatus = {
  active: boolean
  phase: string
  currentFile: string | null
  completedFiles: number
  totalFiles: number
  bytesSent: number
  bytesTotal: number | null
  releaseUrl: string | null
  error: string | null
  done: boolean
  generation: number
}

export type CommunityListing = {
  id: string
  titleId: string | null
  titleName: string
  saveName: string
  description: string | null
  platform: string | null
  seal: 'encrypted' | 'decrypted' | null
  size: number
  downloads: number
  fileCount: number
  package: string
  releaseUrl: string
  issueUrl: string | null
  coverDataUrl: string | null
}

export type ModuleInspect = {
  path: string
  id: string
  name: string
  moduleVersion: string
  minDesktop: string
  author: string
  summary: string
  permissions: string[]
  thirdParty: boolean
  alreadyInstalled: boolean
}

export type InstalledModule = {
  id: string
  name: string
  moduleVersion: string
  author: string
  summary: string
  permissions: string[]
  thirdParty: boolean
  path: string
}

export type ModulesFolder = {
  path: string
  modules: InstalledModule[]
}

export type UsbDevice = {
  id: string
  label: string
  present: boolean
}

export type RunningPayload = {
  id: string
  name: string
  version: string | null
  running: boolean
  supportsVelocity: boolean
  canStop: boolean
  note: string | null
}

export type PayloadFile = {
  name: string
  path: string
  size: number
  version: string | null
  supportsVelocity: boolean
}

export type WorkspaceConsole = {
  id: string
  name: string
  address: string
  port: number
  answering: boolean
  engineRunning: boolean
  dashboardAvailable: boolean
  managerVersion: string | null
  firmwareLabel: string | null
  environment: string | null
  hostPreview: boolean
  lastError: string | null
  dashboardUrl: string
  saves: LibrarySave[]
  usb: UsbDevice[]
  running: RunningPayload[]
}

export type ConsoleWorkspace = {
  consoles: WorkspaceConsole[]
  payloadPath: string | null
  payloadFiles: PayloadFile[]
}

export type EnginePayloadInfo = {
  name: string
  path: string
  size: number
  sha256: string
  version: string | null
  source: string
  checked: boolean
}

export type EngineSendTarget = {
  id: string
  name: string
  address: string
  managerPort: number | null
  loaderOpen: boolean
  answering: boolean
}

export type EnginePayloadStatus = {
  latest: EnginePayloadInfo | null
  folder: EnginePayloadInfo | null
  targets: EngineSendTarget[]
  latestError: string | null
}

export type EngineSendResult = {
  consoleId: string
  name: string
  address: string
  managerPort: number
  instanceId: string
  buildId: string | null
  version: string | null
  replaced: boolean
  payloadName: string
  payloadSha256: string
}

export type CommunityDownloadStatus = {
  active: boolean
  phase: string
  currentFile: string | null
  completedFiles: number
  totalFiles: number
  bytesReceived: number
  bytesTotal: number | null
  outputPath: string | null
  error: string | null
  done: boolean
  generation: number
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

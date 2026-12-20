export type ChangelogEntry = {
  version: string
  notes: string[]
}

export const CHANGELOG: ChangelogEntry[] = [
  {
    version: '0.2.6',
    notes: [
      'When a save job gives up waiting for the queue, Velocity now cancels it instead of leaving it queued, so abandoned jobs no longer slow down everyone else.',
      'Quick Tasks retries a failed save automatically up to 2 times, then stops and shows the error so you can decide what to do.',
    ],
  },
  {
    version: '0.2.5',
    notes: [
      'Full backup restores now strip non-save entries (apps, captures, and unbacked-up saves) from the catalogue before sending it to the PS5, fixing "Save 2 is absent from this backup" errors.',
      'Save filename normalization now strips _encrypted, _decrypted, and _resigned suffixes in addition to hyphenated ones.',
      'Added Copy debug log and Open logs folder in Settings -> Issues, along with richer Data Transfer restore traces (including bytes sent and disconnect reasons) so bug reports include what we need to diagnose issues.',
      'Community is now built into the base release, with lazy-loaded game covers from ProsperoPatches/OrbisPatches, regional alias lookup, and a GitHub fallback.',
    ],
  },
  {
    version: '0.2.4',
    notes: [
      'Data Transfer uploads wait up to 30 seconds for the PS5 to drain each chunk (while still responding to Cancel right away), fixing Windows 10060 write timeouts on slower or Wi-Fi links.',
    ],
  },
  {
    version: '0.2.3',
    notes: [
      'Windows uploads over IPv6 find the PS5 link-local route again, so Data Transfer no longer stops with "no IPv6 link-local address" on Windows.',
    ],
  },
  {
    version: '0.2.2',
    notes: [
      'Data Transfer uploads can now send one or more save files or folders from this computer, with automatic PS5 save filename normalization and IPv6 link-local support.',
      'Local PS5 users and Title IDs are logged from your downloads and shown as dropdowns when uploading saves.',
      'Quick Tasks supports choosing a folder with multiple saves, shows per-save batch progress, and automatically retries a failed save after 5 seconds without re-running completed saves.',
      'Save selection menus include a Select all checkbox, and confirmation checkboxes stay checked while you edit fields.',
      'Community and Settings no longer ask for your macOS password every time you open them.',
    ],
  },
  {
    version: '0.2.1',
    notes: [
      'Re-signing a decrypted PS5 save folder works with current Velocity engines again.',
      'Zipped saves can be chosen for re-sign and other save tasks. Velocity unpacks the zip into Save Library first.',
    ],
  },
  {
    version: '0.2.0',
    notes: [
      'Desktop can send diagnostic reports for failed save jobs and uncaught app errors. You can turn this off in Settings.',
      'Save Library shows Velocity backups and downloads with the saves inside each run.',
      'Data Transfer uploads can include selected saves and require confirmation before sending.',
      'Save files can be opened with Velocity and imported into Save Library.',
      'Decrypted Grand Theft Auto VI saves can show their available progress details.',
    ],
  },
  {
    version: '0.1.8',
    notes: [
      'Desktop can send diagnostic reports for failed save jobs and uncaught app errors. You can turn this off in Settings.',
      'Save Library shows Velocity backups and downloads with the saves inside each run.',
      'Data Transfer uploads can include selected saves and require confirmation before sending.',
      'Save files can be opened with Velocity and imported into Save Library.',
      'Decrypted Grand Theft Auto VI saves can show their available progress details.',
    ],
  },
  {
    version: '0.1.7',
    notes: [
      'The Download save list scrolls inside the window, so every save can be reached on smaller screens.',
      'Download all, Download selected, and Finish stay visible at the bottom of the Download window.',
    ],
  },
  {
    version: '0.1.6',
    notes: [
      'Upload progress counts each save after its write finishes, including subset and out-of-order requests from the PS5.',
      'A session that closes before any save is sent, or during a pending write, is reported as an error instead of a finished restore.',
      'The restore result asks you to confirm on the PS5. Desktop can verify its writes, but not that the console applied them.',
    ],
  },
  {
    version: '0.1.5',
    notes: [
      'Community can Connect with GitHub, browse shared saves, and publish a draft release from your library.',
      'Game titles use the PlayStation Titles catalog so library and Community show real names when Velocity has them.',
      'Upload no longer reports a generic PS5 disconnect when the real problem is session-key/API setup; the actual error is shown.',
      'Incomplete backups are no longer shown as ready. Upload explains when manifest.json or metadata.db is missing.',
      'The upload screen warns to keep another USB or PS+ backup before restoring. Do not delete the only console copy before a transfer is confirmed.',
    ],
  },
  {
    version: '0.1.4',
    notes: [
      'Upload no longer reports a generic PS5 disconnect when the real problem is session-key/API setup; the actual error is shown.',
      'Incomplete backups are no longer shown as ready. Upload explains when manifest.json or metadata.db is missing.',
      'The upload screen warns to keep another USB or PS+ backup before restoring. Do not delete the only console copy before a transfer is confirmed.',
    ],
  },
  {
    version: '0.1.3',
    notes: [
      'A decrypted save is encrypted, re-signed, then decrypted again. An encrypted save is re-signed and stays encrypted.',
      'A save listed from the console runs on that manager, and the finished file can be saved.',
      'Download lists each save with the game name when Velocity has one, and the ID stays visible.',
      'The download popup stays on screen when the save list is long.',
      'While a save is copying, the popup shows how much has arrived, the current file, and time left when that can be estimated.',
      'On macOS, the app icon is rounded like the other apps in the Dock.',
      'Download checks that the backup folder has room for the saves you choose. If it does not, you can free up space or pick another folder.',
      'Find PlayStations keeps listening on Windows, so an answering PS5 can be saved with its console name.',
    ],
  },
  {
    version: '0.1.2',
    notes: [
      'Saves in your library are marked Encrypted or Decrypted.',
      'A finished job downloads on its own, then asks where to save the file.',
      'You can sort saves by date, name, or account, and show encrypted or decrypted saves on their own.',
      'The library folder is checked when you open Save Library, so macOS is not asked again on a timer.',
      'Check for updates says you are on the current version when no update is published.',
      'A path can be opened on this computer.',
      'Validate and the other save jobs start without freezing the window.',
      'Data Transfer lists the saves on the console so you can copy the ones you choose. Upload still sends a finished backup.',
      'Download asks you to stand at the PS5, then counts down while you press the power button until it beeps.',
      'After that, Download says Preparing to transfer while it loads the list. You can copy the saves you choose, or all of them.',
      'The app icon is the Velocity V.',
      'A finished encrypt or other save job stays visible at the bottom of the popup, and the result can be opened.',
      'Encrypt sends the decrypted save folder, plus the original image and key that sit beside it.',
      'A finished encrypt is not done until the image is saved on this computer.',
      'A job Velocity refuses names the reason.',
      'You can rename a console, and the name this computer shows during Data Transfer.',
      'Re-sign and change region stay off for an encrypted save.',
      'Re-sign updates param.sfo in the decrypted save on this computer.',
      'Decrypt stays hidden on a decrypted save, and Encrypt stays hidden on an encrypted save.',
      'You can drop or choose a save to copy it into the library folder.',
      'Choosing a save that is already in the library still opens it.',
      'Data Transfer can change the backup folder, and Save Library can switch to that folder.',
    ],
  },
  {
    version: '0.1.1',
    notes: [
      'You can run a job on a save in your library.',
      'Pick one save or several, then choose the job. A finished re-sign can be opened, and other results can be saved next to the original.',
      'You can look up a public PSN and save its account ID.',
      'Backup all and restore are available for a paired PlayStation.',
      'Velocity can check for updates.',
    ],
  },
]

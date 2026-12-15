export type ChangelogEntry = {
  version: string
  notes: string[]
}

export const CHANGELOG: ChangelogEntry[] = [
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

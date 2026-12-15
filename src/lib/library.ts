import type { LibrarySave } from './types'

export type GameGroup = {
  key: string
  titleId: string | null
  titleName: string
  platform: string | null
  coverDataUrl: string | null
  saves: LibrarySave[]
}

/** Group a flat save list into one entry per game, keeping save order. */
export function groupByGame(saves: LibrarySave[]): GameGroup[] {
  const groups = new Map<string, GameGroup>()
  for (const save of saves) {
    const key = (save.titleId ?? save.titleName).toLowerCase()
    let group = groups.get(key)
    if (!group) {
      group = {
        key,
        titleId: save.titleId,
        titleName: save.titleName,
        platform: save.platform,
        coverDataUrl: save.coverDataUrl,
        saves: [],
      }
      groups.set(key, group)
    }
    group.saves.push(save)
    group.titleId ??= save.titleId
    group.platform ??= save.platform
    if (!group.coverDataUrl && save.coverDataUrl) {
      group.coverDataUrl = save.coverDataUrl
    }
  }
  return Array.from(groups.values()).sort((left, right) =>
    left.titleName.toLowerCase().localeCompare(right.titleName.toLowerCase()),
  )
}

/** A readable label for where a save was found. */
export function saveSourceLabel(save: LibrarySave): string {
  if (save.source === 'folder') {
    return 'Library folder'
  }
  return `Console ${save.source}`
}

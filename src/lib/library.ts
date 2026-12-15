import type { LibrarySave } from './types'

/** Saves with no title ID share this library folder. */
export const UNKNOWN_GAME_KEY = 'unknown'

export type GameGroup = {
  key: string
  titleId: string | null
  titleName: string
  platform: string | null
  coverDataUrl: string | null
  saves: LibrarySave[]
}

export function isUnknownGame(group: GameGroup): boolean {
  return group.key === UNKNOWN_GAME_KEY
}

/** Group a flat save list into one entry per game, keeping save order. */
export function groupByGame(saves: LibrarySave[]): GameGroup[] {
  const groups = new Map<string, GameGroup>()
  for (const save of saves) {
    const titleId = save.titleId?.trim() || null
    const known = titleId !== null
    const key = known ? titleId.toLowerCase() : UNKNOWN_GAME_KEY
    let group = groups.get(key)
    if (!group) {
      group = {
        key,
        titleId: known ? titleId : null,
        titleName: known ? save.titleName : 'Unknown',
        platform: save.platform,
        coverDataUrl: known ? save.coverDataUrl : null,
        saves: [],
      }
      groups.set(key, group)
    }
    group.saves.push(save)
    if (known) {
      group.titleId ??= titleId
      group.platform ??= save.platform
      if (!group.coverDataUrl && save.coverDataUrl) {
        group.coverDataUrl = save.coverDataUrl
      }
    } else if (group.platform !== save.platform) {
      group.platform = null
    }
  }
  const unknown = groups.get(UNKNOWN_GAME_KEY)
  if (unknown) {
    unknown.saves.sort((left, right) =>
      left.saveName.toLowerCase().localeCompare(right.saveName.toLowerCase()),
    )
  }
  return Array.from(groups.values()).sort((left, right) => {
    if (left.key === UNKNOWN_GAME_KEY) {
      return 1
    }
    if (right.key === UNKNOWN_GAME_KEY) {
      return -1
    }
    return left.titleName.toLowerCase().localeCompare(right.titleName.toLowerCase())
  })
}

/** A readable label for where a save was found. */
export function saveSourceLabel(save: LibrarySave): string {
  if (save.source === 'folder') {
    return 'Library folder'
  }
  return `Console ${save.source}`
}

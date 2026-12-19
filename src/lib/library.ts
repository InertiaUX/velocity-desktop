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

export type SaveSort =
  | 'newest'
  | 'oldest'
  | 'name'
  | 'name-desc'
  | 'account'
  | 'encrypted'
  | 'decrypted'
  | 'progress'
  | 'chapter'

function byName(left: LibrarySave, right: LibrarySave): number {
  return (left.saveName || 'Unnamed save').localeCompare(right.saveName || 'Unnamed save', undefined, {
    sensitivity: 'base',
  })
}

function accountKey(save: LibrarySave, accountName: (save: LibrarySave) => string | null): string {
  const psn = accountName(save)?.trim().toLowerCase()
  if (psn) {
    return `0:${psn}`
  }
  const hex = save.accountId?.trim().toLowerCase()
  if (hex) {
    return `1:${hex}`
  }
  return '2:'
}

/** Order and narrow the saves shown for one game. */
export function arrangeSaves(
  saves: LibrarySave[],
  sort: SaveSort,
  accountName: (save: LibrarySave) => string | null,
): LibrarySave[] {
  const visible =
    sort === 'encrypted'
      ? saves.filter((save) => save.seal === 'encrypted')
      : sort === 'decrypted'
        ? saves.filter((save) => save.seal === 'decrypted')
        : saves.slice()
  const copy = visible.slice()
  copy.sort((left, right) => {
    if (sort === 'progress') return (right.progressPercent ?? -1) - (left.progressPercent ?? -1) || byName(left, right)
    if (sort === 'chapter') return (right.progressChapter ?? -1) - (left.progressChapter ?? -1) || byName(left, right)
    if (sort === 'newest' || sort === 'oldest') {
      if (left.createdAt == null && right.createdAt == null) {
        return byName(left, right)
      }
      if (left.createdAt == null) {
        return 1
      }
      if (right.createdAt == null) {
        return -1
      }
      const delta = sort === 'newest' ? right.createdAt - left.createdAt : left.createdAt - right.createdAt
      return delta || byName(left, right)
    }
    if (sort === 'name-desc') {
      return byName(right, left)
    }
    if (sort === 'account') {
      const accounts = accountKey(left, accountName).localeCompare(accountKey(right, accountName))
      return accounts || byName(left, right)
    }
    return byName(left, right)
  })
  return copy
}

/** A readable label for where a save was found. */
export function saveSourceLabel(save: LibrarySave): string {
  if (save.source === 'folder') {
    return 'Library folder'
  }
  return `Console ${save.source}`
}

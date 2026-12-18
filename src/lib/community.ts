import type { CommunityListing } from './types'

export type CommunityGame = {
  key: string
  titleId: string | null
  titleName: string
  platform: string | null
  downloads: number
  coverDataUrl: string | null
  saves: CommunityListing[]
}

export function communityGameKey(save: CommunityListing): string {
  const titleId = save.titleId?.trim()
  if (titleId) {
    return titleId.toLowerCase()
  }
  const titleName = save.titleName.trim()
  if (titleName) {
    return `game:${titleName.toLowerCase()}`
  }
  return `save:${save.releaseUrl}`
}

export function groupCommunityByGame(saves: CommunityListing[]): CommunityGame[] {
  const groups = new Map<string, CommunityGame>()
  for (const save of saves) {
    const titleId = save.titleId?.trim() || null
    const key = communityGameKey(save)
    let group = groups.get(key)
    if (!group) {
      group = {
        key,
        titleId,
        titleName: save.titleName,
        platform: save.platform,
        downloads: 0,
        coverDataUrl: save.coverDataUrl,
        saves: [],
      }
      groups.set(key, group)
    }
    group.saves.push(save)
    group.downloads += save.downloads
    group.platform ??= save.platform
    group.coverDataUrl ??= save.coverDataUrl
  }
  return Array.from(groups.values())
    .map((group) => ({
      ...group,
      saves: group.saves.slice().sort((left, right) => right.downloads - left.downloads),
    }))
    .sort((left, right) => {
      const downloads = right.downloads - left.downloads
      if (downloads !== 0) {
        return downloads
      }
      return left.titleName.toLowerCase().localeCompare(right.titleName.toLowerCase())
    })
}

export function matchesCommunityQuery(game: CommunityGame, query: string): boolean {
  const needle = query.trim().toLowerCase()
  if (!needle) {
    return true
  }
  if (game.titleName.toLowerCase().includes(needle)) {
    return true
  }
  if (game.titleId?.toLowerCase().includes(needle)) {
    return true
  }
  return game.saves.some((save) => {
    if (save.saveName.toLowerCase().includes(needle)) {
      return true
    }
    return save.description?.toLowerCase().includes(needle) ?? false
  })
}

export function saveLabel(save: CommunityListing): string {
  return save.description?.trim() || save.saveName
}

export function formatCommunitySize(size: number): string {
  if (size < 1024) {
    return `${size} B`
  }
  if (size < 1024 * 1024) {
    return `${(size / 1024).toFixed(1)} KB`
  }
  if (size < 1024 * 1024 * 1024) {
    return `${(size / (1024 * 1024)).toFixed(1)} MB`
  }
  return `${(size / (1024 * 1024 * 1024)).toFixed(1)} GB`
}

export function topDownloadedSaves(saves: CommunityListing[], limit = 5): CommunityListing[] {
  return saves
    .slice()
    .sort((left, right) => right.downloads - left.downloads || left.titleName.localeCompare(right.titleName))
    .slice(0, limit)
}

export function githubUploadFiles<T extends { name: string }>(files: T[]): T[] {
  return files.filter((file) => file.name !== 'github-release.txt')
}

export function packageLabel(listing: CommunityListing): string {
  if (listing.package === 'archive' || listing.fileCount <= 2) {
    return 'One GitHub file'
  }
  return `${listing.fileCount} GitHub files`
}

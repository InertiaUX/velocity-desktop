import { openUrl } from '@tauri-apps/plugin-opener'
import { isDesktopRuntime } from './core'

const ISSUE_URL = 'https://github.com/InertiaUX/velocity-desktop/issues/new'

export function issueUrl(version: string): string {
  const body = [
    'What happened:',
    '',
    '',
    '---',
    `Velocity Desktop ${version || 'unknown'}`,
    typeof navigator === 'undefined' ? '' : navigator.platform,
  ]
    .filter(Boolean)
    .join('\n')
  const params = new URLSearchParams({
    title: '',
    body,
  })
  return `${ISSUE_URL}?${params.toString()}`
}

export async function reportIssue(version: string): Promise<void> {
  const url = issueUrl(version)
  if (!isDesktopRuntime()) {
    window.open(url, '_blank', 'noopener')
    return
  }
  await openUrl(url)
}

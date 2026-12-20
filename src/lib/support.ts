import { openUrl } from '@tauri-apps/plugin-opener'
import { isDesktopRuntime } from './core'

const ISSUE_URL = 'https://github.com/InertiaUX/velocity-desktop/issues/new'
const DONATION_URL = 'https://www.paypal.com/donate/?hosted_button_id=VF2N6SCHNHNTG'

export function issueUrl(version: string): string {
  const body = [
    'What happened:',
    '',
    'Debug log (use Settings -> Issues -> Copy debug log, or attach velocity-debug-report.txt):',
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

export async function donateToVelocity(): Promise<void> {
  if (!isDesktopRuntime()) {
    window.open(DONATION_URL, '_blank', 'noopener')
    return
  }
  await openUrl(DONATION_URL)
}

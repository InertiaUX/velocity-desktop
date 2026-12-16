import { isDesktopRuntime } from './core'

export async function checkForUpdate(install: boolean): Promise<string> {
  if (!isDesktopRuntime()) {
    return 'Open this window through Velocity Desktop, not a browser tab.'
  }
  const { check } = await import('@tauri-apps/plugin-updater')
  let update
  try {
    update = await check()
  } catch (err) {
    const message =
      err instanceof Error
        ? err.message
        : typeof err === 'string'
          ? err
          : err && typeof err === 'object' && 'message' in err && typeof err.message === 'string'
            ? err.message
            : String(err)
    if (message.includes('Could not fetch a valid release JSON')) {
      return "You're on the current version."
    }
    return 'Velocity could not check for an update.'
  }
  if (!update) {
    return "You're on the current version."
  }
  if (!install) {
    return `Version ${update.version} is available.`
  }
  try {
    await update.downloadAndInstall()
    const { relaunch } = await import('@tauri-apps/plugin-process')
    await relaunch()
  } catch {
    return `Version ${update.version} is available, but it could not be installed.`
  }
  return `Installing ${update.version}.`
}

import { openPath, revealItemInDir } from '@tauri-apps/plugin-opener'
import { isDesktopRuntime } from '../lib/core'

type PathLinkProps = {
  path: string
}

export function PathLink({ path }: PathLinkProps) {
  if (!isDesktopRuntime()) {
    return <span className="path-link">{path}</span>
  }
  return (
    <button
      className="path-link"
      type="button"
      onClick={() => {
        void revealItemInDir(path).catch(() => openPath(path).catch(() => undefined))
      }}
    >
      {path}
    </button>
  )
}

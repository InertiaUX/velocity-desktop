import { useEffect, useState } from 'react'
import { TitleCover } from './TitleCover'
import { openUrl, revealItemInDir } from '@tauri-apps/plugin-opener'
import { PathLink } from './PathLink'
import {
  cancelCommunityDownload,
  communityDownloadStatus,
  startCommunityDownload,
} from '../lib/core'
import {
  formatCommunitySize,
  packageLabel,
  saveLabel,
  type CommunityGame,
} from '../lib/community'
import type { CommunityDownloadStatus, CommunityListing } from '../lib/types'

type CommunityGameModalProps = {
  game: CommunityGame
  runtime: boolean
  libraryReady: boolean
  onClose: () => void
  onDownloaded: () => void
}

export function CommunityGameModal({
  game,
  runtime,
  libraryReady,
  onClose,
  onDownloaded,
}: CommunityGameModalProps) {
  const [chosen, setChosen] = useState<CommunityListing | null>(game.saves[0] ?? null)
  const [status, setStatus] = useState<CommunityDownloadStatus | null>(null)
  const [error, setError] = useState<string | null>(null)

  useEffect(() => {
    if (!status?.active) {
      return
    }
    const timer = window.setInterval(() => {
      void communityDownloadStatus()
        .then((next) => {
          setStatus(next)
          if (next.done && !next.error) {
            onDownloaded()
          }
        })
        .catch((err: unknown) => {
          setError(err instanceof Error ? err.message : String(err))
        })
    }, 400)
    return () => window.clearInterval(timer)
  }, [status?.active, onDownloaded])

  async function download(listing: CommunityListing) {
    if (!libraryReady) {
      setError('Choose a library folder in Save Library before downloading.')
      return
    }
    setError(null)
    setChosen(listing)
    try {
      const next = await startCommunityDownload(listing.releaseUrl)
      setStatus(next)
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err))
    }
  }

  return (
    <div className="modal-backdrop" role="presentation" onClick={onClose}>
      <section
        className="modal modal-download"
        role="dialog"
        aria-modal="true"
        aria-labelledby="community-game-title"
        onClick={(event) => event.stopPropagation()}
      >
        <div className="modal-download-head">
          <TitleCover
            titleId={game.titleId}
            coverDataUrl={game.coverDataUrl}
            fallback={game.titleId ?? game.platform?.toUpperCase() ?? game.titleName}
            className="save-cover community-inspect-cover"
            fallbackClassName="save-cover-fallback"
            eager
          />
          <h2 id="community-game-title">{game.titleName}</h2>
          <p className="save-ppsa">{game.titleId ?? 'PPSA not found'}</p>
          <p className="muted">
            Velocity will fetch every GitHub file, check each hash, rebuild the
            save, remove account info, then add it to Save Library.
          </p>
        </div>
        <div className="modal-scroll">
          {error ? <p className="error">{error}</p> : null}
          <ul className="save-list">
            {game.saves.map((save) => (
              <li key={save.releaseUrl} className="save-row">
                <div>
                  <strong>{saveLabel(save)}</strong>
                  <p className="muted">
                    {[
                      save.description ? save.saveName : null,
                      formatCommunitySize(save.size),
                      save.platform?.toUpperCase(),
                      save.titleId,
                      packageLabel(save),
                      save.downloads === 1 ? '1 download' : `${save.downloads} downloads`,
                    ]
                      .filter(Boolean)
                      .join(' · ')}
                  </p>
                </div>
                <div className="btn-row">
                  <button
                    className="btn btn-small"
                    type="button"
                    onClick={() => void openUrl(save.releaseUrl)}
                  >
                    Open release
                  </button>
                  <button
                    className="btn btn-small"
                    type="button"
                    disabled={!runtime || Boolean(status?.active)}
                    onClick={() => void download(save)}
                  >
                    Download
                  </button>
                </div>
              </li>
            ))}
          </ul>
          {status ? (
            <div className={status.error ? 'job-status' : status.done ? 'job-status is-ok' : 'job-status'}>
              <strong>{status.phase}</strong>
              {status.currentFile ? <p>{status.currentFile}</p> : null}
              <p className="muted">
                {status.completedFiles} of {status.totalFiles} files
                {status.bytesTotal
                  ? ` · ${formatCommunitySize(status.bytesReceived)} of ${formatCommunitySize(status.bytesTotal)}`
                  : ''}
              </p>
              {status.error ? <p className="error">{status.error}</p> : null}
              {status.outputPath ? (
                <p>
                  <PathLink path={status.outputPath} />
                </p>
              ) : null}
              {status.active ? (
                <button
                  className="btn btn-small"
                  type="button"
                  onClick={() => void cancelCommunityDownload(status.generation).then(setStatus)}
                >
                  Stop
                </button>
              ) : null}
              {status.outputPath ? (
                <button
                  className="btn btn-small"
                  type="button"
                  onClick={() => void revealItemInDir(status.outputPath ?? '')}
                >
                  Show in folder
                </button>
              ) : null}
            </div>
          ) : chosen ? null : (
            <p className="muted">Choose a save to download.</p>
          )}
        </div>
        <div className="btn-row modal-actions">
          <button className="btn" type="button" onClick={onClose}>
            Close
          </button>
        </div>
      </section>
    </div>
  )
}

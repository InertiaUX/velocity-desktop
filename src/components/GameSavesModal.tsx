import { useEffect } from 'react'
import type { GameGroup } from '../lib/library'
import { saveSourceLabel } from '../lib/library'

type GameSavesModalProps = {
  game: GameGroup
  onClose: () => void
}

export function GameSavesModal({ game, onClose }: GameSavesModalProps) {
  useEffect(() => {
    function onKey(event: KeyboardEvent) {
      if (event.key === 'Escape') {
        onClose()
      }
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [onClose])

  const count = game.saves.length

  return (
    <div className="modal-backdrop" role="presentation" onClick={onClose}>
      <section
        className="modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby="game-saves-title"
        onClick={(event) => event.stopPropagation()}
      >
        <p className="modal-step">
          {game.titleId ?? 'PPSA not found'}
          {game.platform ? ` · ${game.platform.toUpperCase()}` : ''}
        </p>
        <h2 id="game-saves-title">{game.titleName}</h2>
        <p className="muted">
          {count === 1 ? '1 save' : `${count} saves`} for this game.
        </p>
        <ul className="save-list">
          {game.saves.map((save) => (
            <li className="save-list-item" key={save.id}>
              <span className="save-list-name">{save.saveName || 'Unnamed save'}</span>
              <span className="save-list-meta">{saveSourceLabel(save)}</span>
            </li>
          ))}
        </ul>
        <div className="btn-row modal-actions">
          <button className="btn btn-small" type="button" onClick={onClose}>
            Close
          </button>
        </div>
      </section>
    </div>
  )
}

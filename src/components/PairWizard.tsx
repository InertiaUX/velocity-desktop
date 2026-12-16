import { useEffect, useState } from 'react'
import {
  cancelPairingService,
  pairingStatus,
  startPairingService,
} from '../lib/core'
import type { ConsoleRecord, PairingStatus, UsbAccount } from '../lib/types'

type PairStep = {
  id: string
  title: string
  body: string
  wait?: boolean
  account?: boolean
}

type PairWizardProps = {
  console: ConsoleRecord
  computerName: string
  busy: string | null
  runtime: boolean
  accountDraft: string
  usbAccounts: UsbAccount[]
  usbChoice: string
  error: string | null
  onAccountDraft: (value: string) => void
  onUsbChoice: (value: string) => void
  onFindUsb: () => void
  onPair: () => void
  onClose: () => void
}

function pairWaitStatus(
  consoleName: string,
  computerName: string,
  network: PairingStatus | null,
): string {
  if (network?.paired) {
    return `Pairing saved for ${consoleName}.`
  }
  if (network?.connected) {
    return network.message || `${consoleName} connected. Pairing was not saved.`
  }
  if (network?.searchSeen) {
    return `${consoleName} found ${computerName}. Waiting for the console to connect.`
  }
  if (network?.active) {
    return `Waiting for ${consoleName} to connect.`
  }
  return network?.message ?? 'Starting the pairing network service…'
}

function pairSteps(console: ConsoleRecord, computerName: string): PairStep[] {
  const steps: PairStep[] = []
  if (!console.reachable) {
    steps.push({
      id: 'awake',
      title: `Turn on ${console.name}`,
      body: 'Leave the PS5 on its home screen, on the same network as this computer.',
    })
  }
  steps.push({
    id: 'data-transfer',
    title: 'Open Data Transfer',
    body: `On ${console.name}, open Settings, then System, then System Software, then Data Transfer.`,
  })
  steps.push({
    id: 'wait',
    title: `Select ${computerName}`,
    body: `Select ${computerName} when it appears. After the console connects, keep this window open until pairing finishes. The PS5 may say it cannot transfer data. That can happen during pairing.`,
    wait: true,
  })
  steps.push({
    id: 'account',
    title: 'Save the PSN account',
    body: 'If pairing is still not saved, enter the decimal PSN account ID of a user signed in on this PS5, or read it from a PS4 USB backup. The ID is not a password. Keep the full digit string.',
    account: true,
  })
  return steps
}

export function PairWizard({
  console,
  computerName,
  busy,
  runtime,
  accountDraft,
  usbAccounts,
  usbChoice,
  error,
  onAccountDraft,
  onUsbChoice,
  onFindUsb,
  onPair,
  onClose,
}: PairWizardProps) {
  const [steps] = useState(() => pairSteps(console, computerName))
  const [index, setIndex] = useState(0)
  const [network, setNetwork] = useState<PairingStatus | null>(null)
  const [networkError, setNetworkError] = useState<string | null>(null)
  const step = steps[Math.min(index, steps.length - 1)]
  const last = index >= steps.length - 1
  const canPair =
    Boolean((accountDraft ?? '').trim() || usbChoice) && busy === null && runtime

  useEffect(() => {
    if (!runtime) {
      return
    }
    let cancelled = false
    let generation: number | null = null
    void startPairingService(console.id)
      .then((status) => {
        generation = status.generation
        if (cancelled) {
          void cancelPairingService(status.generation).catch(() => undefined)
          return
        }
        setNetwork(status)
        setNetworkError(status.error)
      })
      .catch((err: unknown) => {
        if (!cancelled) {
          setNetworkError(err instanceof Error ? err.message : String(err))
        }
      })
    const timer = window.setInterval(() => {
      void pairingStatus()
        .then((status) => {
          if (!cancelled) {
            setNetwork(status)
            if (status.error) {
              setNetworkError(status.error)
            }
          }
        })
        .catch((err: unknown) => {
          if (!cancelled) {
            setNetworkError(err instanceof Error ? err.message : String(err))
          }
        })
    }, 400)
    return () => {
      cancelled = true
      window.clearInterval(timer)
      if (generation !== null) {
        void cancelPairingService(generation).catch(() => undefined)
      }
    }
  }, [console.id, runtime])

  useEffect(() => {
    if (network?.paired) {
      onClose()
    }
  }, [network?.paired, onClose])

  useEffect(() => {
    function onKey(event: KeyboardEvent) {
      if (event.key === 'Escape') {
        onClose()
      }
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [onClose])

  return (
    <div className="modal-backdrop" role="presentation" onClick={onClose}>
      <section
        className="modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby="pair-wizard-title"
        onClick={(event) => event.stopPropagation()}
      >
        <p className="modal-step">
          Step {index + 1} of {steps.length}
        </p>
        <h2 id="pair-wizard-title">{step.title}</h2>
        <p className="muted">{step.body}</p>
        {step.wait ? (
          <div className="pair-wait" aria-live="polite">
            <p className="pair-wait-status">
              {pairWaitStatus(console.name, computerName, network)}
            </p>
            <ul className="pair-wait-list">
              <li className={network?.connected ? 'is-done' : 'is-waiting'}>
                <span>{network?.connected ? 'Connected' : 'Waiting'}</span>
                Console connection
              </li>
              <li className={network?.apiReady || network?.paired ? 'is-done' : 'is-waiting'}>
                <span>{network?.apiReady || network?.paired ? 'Ready' : 'Waiting'}</span>
                Velocity API
              </li>
              <li className={network?.paired ? 'is-done' : 'is-waiting'}>
                <span>{network?.paired ? 'Saved' : 'Not saved'}</span>
                Pairing
              </li>
            </ul>
          </div>
        ) : null}
        {error || networkError ? <p className="error">{error ?? networkError}</p> : null}
        {step.account ? (
          <form
            className="pair-panel"
            onSubmit={(event) => {
              event.preventDefault()
              if (canPair) {
                onPair()
              }
            }}
          >
            <label className="muted" htmlFor="pair-account-id">
              PSN account ID
            </label>
            <input
              id="pair-account-id"
              className="field"
              value={accountDraft}
              onChange={(event) => onAccountDraft(event.target.value)}
              placeholder="Decimal ID or 16-hex ID"
              disabled={!runtime || busy !== null}
              autoComplete="off"
              spellCheck={false}
            />
            {usbAccounts.length ? (
              <select
                className="field"
                value={usbChoice}
                onChange={(event) => onUsbChoice(event.target.value)}
                aria-label="USB backup account"
              >
                <option value="">Choose the USB account</option>
                {usbAccounts.map((account) => (
                  <option key={account.hex} value={account.hex}>
                    {account.hint}
                  </option>
                ))}
              </select>
            ) : null}
            <button
              className="btn btn-small"
              type="button"
              disabled={!runtime || busy !== null}
              onClick={onFindUsb}
            >
              {busy?.startsWith('usb-') ? 'Reading…' : 'Find in PS4 USB backup'}
            </button>
          </form>
        ) : null}
        <div className="btn-row modal-actions">
          <button className="btn btn-small" type="button" onClick={onClose}>
            Cancel
          </button>
          {index > 0 ? (
            <button
              className="btn btn-small"
              type="button"
              onClick={() => setIndex((current) => Math.max(0, current - 1))}
            >
              Back
            </button>
          ) : null}
          {last ? (
            <button
              className="btn btn-small"
              type="button"
              disabled={!canPair}
              onClick={onPair}
            >
              {busy?.startsWith('link-') ? 'Pairing…' : 'Pair'}
            </button>
          ) : (
            <button
              className="btn btn-small"
              type="button"
              onClick={() => setIndex((current) => Math.min(steps.length - 1, current + 1))}
            >
              Next
            </button>
          )}
        </div>
      </section>
    </div>
  )
}

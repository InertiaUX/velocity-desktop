import { useMemo, useState } from 'react'
import { BackupWizard } from '../components/BackupWizard'
import { RestoreWizard } from '../components/RestoreWizard'
import { ConsoleArt } from '../components/ConsoleArt'
import { EmptyState } from '../components/EmptyState'
import { Loading } from '../components/Loading'
import { PairWizard } from '../components/PairWizard'
import {
  addConsole,
  addPlaystation,
  discoverConsoles,
  discoverPlaystations,
  findUsbAccounts,
  forgetConsole,
  linkConsole,
  openConsoleDashboard,
  pickFolder,
  probeConsole,
  refreshConsoles,
  unpairConsole,
} from '../lib/core'
import type { ConsoleRecord, UsbAccount } from '../lib/types'
import { useDesktop } from '../state/context'

function kindLabel(console: ConsoleRecord): string {
  if (console.kind === 'playstation') {
    return console.hostType?.trim() || 'PS5'
  }
  return 'Velocity'
}

function statusLabel(console: ConsoleRecord): string {
  if (console.kind === 'playstation') {
    if (console.linkState === 'linked') {
      return console.standby ? 'Paired, standby' : 'Paired'
    }
    return 'Not answering'
  }
  return console.engineRunning ? 'Velocity running' : 'Not answering'
}

function statusClass(console: ConsoleRecord): string {
  if (console.kind === 'playstation') {
    return console.linkState === 'linked' ? 'pill pill-ok' : 'pill'
  }
  return console.engineRunning ? 'pill pill-ok' : 'pill'
}

function secondaryLine(console: ConsoleRecord): string {
  if (console.kind === 'playstation') {
    return [console.address, console.firmwareLabel ?? console.firmware]
      .filter(Boolean)
      .join(' · ')
  }
  return [`${console.address}:${console.port}`, console.environment]
    .filter(Boolean)
    .join(' · ')
}

export function ConsolesPage() {
  const { runtime, consoles, refresh } = useDesktop()
  const [manualAddress, setManualAddress] = useState('')
  const [manualKind, setManualKind] = useState<'playstation' | 'manager'>('playstation')
  const [busy, setBusy] = useState<string | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [selectedId, setSelectedId] = useState<string | null>(null)
  const [accountDraft, setAccountDraft] = useState('')
  const [usbAccounts, setUsbAccounts] = useState<UsbAccount[]>([])
  const [usbChoice, setUsbChoice] = useState('')
  const [pairingId, setPairingId] = useState<string | null>(null)
  const [backupId, setBackupId] = useState<string | null>(null)
  const [restoreId, setRestoreId] = useState<string | null>(null)

  const selected = useMemo(
    () => consoles.find((console) => console.id === selectedId) ?? null,
    [consoles, selectedId],
  )
  const pairingConsole = useMemo(
    () => consoles.find((console) => console.id === pairingId) ?? null,
    [consoles, pairingId],
  )
  const backupConsole = useMemo(
    () => consoles.find((console) => console.id === backupId) ?? null,
    [consoles, backupId],
  )
  const restoreConsole = useMemo(
    () => consoles.find((console) => console.id === restoreId) ?? null,
    [consoles, restoreId],
  )

  async function run(kind: string, work: () => Promise<void>) {
    if (!runtime) {
      return
    }
    setBusy(kind)
    setError(null)
    try {
      await work()
      await refresh()
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setBusy(null)
    }
  }

  function selectConsole(console: ConsoleRecord) {
    setSelectedId(console.id)
    setAccountDraft('')
    setUsbAccounts([])
    setUsbChoice('')
  }

  function startPairing(console: ConsoleRecord) {
    selectConsole(console)
    setPairingId(console.id)
  }

  return (
    <div className="stack">
      <header className="page-header">
        <h1>Consoles</h1>
        <p className="muted">
          Locate PlayStations and Velocity managers. Pair a PS5 when you need
          to.
        </p>
      </header>
      {error ? <p className="error">{error}</p> : null}
      {busy === 'ps-scan' ? <Loading label="Searching for PlayStations." /> : null}
      {busy === 'scan' ? <Loading label="Searching for Velocity." /> : null}
      {busy === 'refresh' ? <Loading label="Checking saved consoles." /> : null}

      <section className="panel locator-bar">
        <div className="locator-head">
          <h2>Locate consoles</h2>
          <div className="btn-row locator-actions">
            <button
              className="btn"
              type="button"
              disabled={!runtime || busy !== null}
              onClick={() =>
                void run('ps-scan', async () => {
                  const found = await discoverPlaystations()
                  const first = found.find((console) => console.kind === 'playstation')
                  if (first && !selectedId) {
                    setSelectedId(first.id)
                  }
                })
              }
            >
              {busy === 'ps-scan' ? 'Searching…' : 'Find PlayStations'}
            </button>
            <button
              className="btn"
              type="button"
              disabled={!runtime || busy !== null}
              onClick={() =>
                void run('scan', async () => {
                  const found = await discoverConsoles()
                  const first = found.find((console) => console.kind !== 'playstation')
                  if (first && !selectedId) {
                    setSelectedId(first.id)
                  }
                })
              }
            >
              {busy === 'scan' ? 'Scanning…' : 'Find Velocity'}
            </button>
            <button
              className="btn"
              type="button"
              disabled={!runtime || busy !== null}
              onClick={() =>
                void run('refresh', async () => {
                  await refreshConsoles()
                })
              }
            >
              {busy === 'refresh' ? 'Checking…' : 'Check saved'}
            </button>
          </div>
        </div>
        <details className="manual-drawer">
          <summary>Enter IP address manually</summary>
          <form
            className="field-row"
            onSubmit={(event) => {
              event.preventDefault()
              void run('manual-add', async () => {
                const saved =
                  manualKind === 'playstation'
                    ? await addPlaystation(manualAddress)
                    : await addConsole(manualAddress)
                setManualAddress('')
                setSelectedId(saved.id)
              })
            }}
          >
            <select
              className="field field-kind"
              value={manualKind}
              onChange={(event) =>
                setManualKind(event.target.value as 'playstation' | 'manager')
              }
              disabled={!runtime || busy !== null}
              aria-label="Console kind"
            >
              <option value="playstation">PS5</option>
              <option value="manager">Velocity manager</option>
            </select>
            <input
              className="field"
              value={manualAddress}
              onChange={(event) => setManualAddress(event.target.value)}
              placeholder={
                manualKind === 'playstation' ? '192.168.1.20' : '127.0.0.1:8888'
              }
              disabled={!runtime || busy !== null}
              aria-label="Console address"
            />
            <button
              className="btn"
              type="submit"
              disabled={!runtime || busy !== null || !manualAddress.trim()}
            >
              {busy === 'manual-add' ? 'Saving…' : 'Add'}
            </button>
          </form>
        </details>
      </section>

      {consoles.length === 0 ? (
        <EmptyState
          title="No consoles saved"
          body="Find PlayStations, find Velocity, or enter an IP address."
        />
      ) : (
        <div className="console-grid">
          {consoles.map((console) => {
            const selectedRow = console.id === selectedId
            const needsPair =
              console.kind === 'playstation' && console.linkState !== 'linked'
            return (
              <article
                className={selectedRow ? 'console-tile selected' : 'console-tile'}
                key={console.id}
              >
                <button
                  className="console-tile-main"
                  type="button"
                  onClick={() => selectConsole(console)}
                  aria-pressed={selectedRow}
                >
                  <span className="console-art">
                    <ConsoleArt kind={console.kind} />
                  </span>
                  <span className="console-tile-name">{console.name}</span>
                  <span className="console-tile-sub">
                    <span className="console-tile-kind">{kindLabel(console)}</span>
                    {needsPair && console.reachable ? null : (
                      <span className={statusClass(console)}>
                        {statusLabel(console)}
                      </span>
                    )}
                  </span>
                  <span className="console-tile-meta">{secondaryLine(console)}</span>
                </button>
                <div className="console-tile-actions">
                  {needsPair ? (
                    <button
                      className="btn btn-small"
                      type="button"
                      disabled={!runtime || busy !== null}
                      onClick={() => startPairing(console)}
                    >
                      Pair
                    </button>
                  ) : null}
                  {console.kind === 'playstation' && console.linkState === 'linked' ? (
                    <>
                      <button
                        className="btn btn-small"
                        type="button"
                        disabled={!runtime || busy !== null}
                        onClick={() => setBackupId(console.id)}
                      >
                        Backup all
                      </button>
                      <button
                        className="btn btn-small"
                        type="button"
                        disabled={!runtime || busy !== null}
                        onClick={() => setRestoreId(console.id)}
                      >
                        Restore
                      </button>
                    </>
                  ) : null}
                  <button
                    className="btn btn-small"
                    type="button"
                    disabled={!runtime || busy !== null}
                    onClick={() =>
                      void run(console.id, async () => {
                        await probeConsole(console.id)
                      })
                    }
                  >
                    {busy === console.id ? 'Checking…' : 'Check'}
                  </button>
                  {console.kind !== 'playstation' || console.managerRunning ? (
                    <button
                      className="btn btn-small"
                      type="button"
                      disabled={!runtime}
                      onClick={() =>
                        void openConsoleDashboard(
                          console.address,
                          console.managerPort ?? console.port,
                        )
                      }
                    >
                      Dashboard
                    </button>
                  ) : null}
                  <button
                    className="btn btn-small"
                    type="button"
                    disabled={!runtime || busy !== null}
                    onClick={() =>
                      void run(`forget-${console.id}`, async () => {
                        await forgetConsole(console.id)
                        if (selectedId === console.id) {
                          setSelectedId(null)
                        }
                        if (pairingId === console.id) {
                          setPairingId(null)
                        }
                      })
                    }
                  >
                    Forget
                  </button>
                </div>
              </article>
            )
          })}
        </div>
      )}

      {selected ? (
        <section className="panel selected-console">
          <div className="console-card-head">
            <div>
              <h2>{selected.name}</h2>
              <p className="path">{secondaryLine(selected)}</p>
            </div>
            {selected.kind === 'playstation' &&
            selected.linkState !== 'linked' &&
            selected.reachable ? null : (
              <span className={statusClass(selected)}>{statusLabel(selected)}</span>
            )}
          </div>
          <p className="console-detail">
            {selected.kind === 'playstation'
              ? [
                  selected.hostId ? `Host ID ${selected.hostId}` : null,
                  selected.accountHint,
                  selected.lastSeenAt ? `Last seen ${selected.lastSeenAt}` : null,
                ]
                  .filter(Boolean)
                  .join(' · ')
              : [
                  selected.payload,
                  selected.hardwareVerified ? 'Hardware verified' : 'Hardware unverified',
                  selected.lastSeenAt ? `Last seen ${selected.lastSeenAt}` : null,
                ]
                  .filter(Boolean)
                  .join(' · ')}
          </p>
          {selected.lastError &&
          ((selected.kind === 'playstation' && !selected.reachable) ||
            (selected.kind !== 'playstation' && !selected.engineRunning)) ? (
            <p className="error">{selected.lastError}</p>
          ) : null}

          {selected.kind !== 'playstation' ? (
            <p className="muted">
              {selected.environment === 'host-preview'
                ? 'Host preview is a development process on this computer. It is not a hardware result.'
                : 'Open the manager dashboard to run save jobs on this console. Pairing is only for a PlayStation.'}
            </p>
          ) : selected.linkState === 'linked' ? (
            <div className="pair-panel">
              <p className="muted">
                This PS5 is paired on this computer
                {selected.pairedAt ? ` · ${selected.pairedAt}` : ''}. Backup all
                copies encrypted saves over Data Transfer. Restore sends a backup
                back to this PS5.
              </p>
              <div className="console-tile-actions">
                <button
                  className="btn btn-small"
                  type="button"
                  disabled={!runtime || busy !== null}
                  onClick={() => setBackupId(selected.id)}
                >
                  Backup all saves
                </button>
                <button
                  className="btn btn-small"
                  type="button"
                  disabled={!runtime || busy !== null}
                  onClick={() => setRestoreId(selected.id)}
                >
                  Restore
                </button>
                <button
                  className="btn btn-small"
                  type="button"
                  disabled={!runtime || busy !== null}
                  onClick={() =>
                    void run(`unpair-${selected.id}`, async () => {
                      await unpairConsole(selected.id)
                    })
                  }
                >
                  {busy === `unpair-${selected.id}` ? 'Forgetting…' : 'Forget pairing'}
                </button>
              </div>
            </div>
          ) : (
            <div className="pair-panel">
              <button
                className="btn btn-small"
                type="button"
                disabled={!runtime || busy !== null}
                onClick={() => startPairing(selected)}
              >
                Pair
              </button>
            </div>
          )}
        </section>
      ) : consoles.length > 0 ? (
        <p className="muted">Select a console to pair a PS5 or open a manager.</p>
      ) : null}

      {pairingConsole && pairingConsole.kind === 'playstation' && pairingConsole.linkState !== 'linked' ? (
        <PairWizard
          key={pairingConsole.id}
          console={pairingConsole}
          busy={busy}
          runtime={Boolean(runtime)}
          accountDraft={accountDraft}
          usbAccounts={usbAccounts}
          usbChoice={usbChoice}
          error={error}
          onAccountDraft={setAccountDraft}
          onUsbChoice={setUsbChoice}
          onFindUsb={() =>
            void run(`usb-${pairingConsole.id}`, async () => {
              const folder = await pickFolder('Choose a PS4 USB backup folder')
              if (!folder) {
                return
              }
              const found = await findUsbAccounts(folder)
              setUsbAccounts(found)
              if (found.length === 1) {
                setUsbChoice(found[0].hex)
              }
            })
          }
          onPair={() =>
            void run(`link-${pairingConsole.id}`, async () => {
              await linkConsole(
                pairingConsole.id,
                accountDraft,
                undefined,
                usbChoice,
              )
              setAccountDraft('')
              setUsbAccounts([])
              setUsbChoice('')
              setPairingId(null)
            })
          }
          onClose={() => {
            setPairingId(null)
            void refresh()
          }}
        />
      ) : null}

      {backupConsole && backupConsole.kind === 'playstation' && backupConsole.linkState === 'linked' ? (
        <BackupWizard
          key={backupConsole.id}
          console={backupConsole}
          runtime={Boolean(runtime)}
          onClose={() => {
            setBackupId(null)
            void refresh()
          }}
        />
      ) : null}

      {restoreConsole && restoreConsole.kind === 'playstation' && restoreConsole.linkState === 'linked' ? (
        <RestoreWizard
          key={restoreConsole.id}
          console={restoreConsole}
          runtime={Boolean(runtime)}
          onClose={() => {
            setRestoreId(null)
            void refresh()
          }}
        />
      ) : null}
    </div>
  )
}

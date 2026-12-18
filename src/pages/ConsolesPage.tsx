import { useEffect, useMemo, useRef, useState } from 'react'
import { Link } from 'react-router'
import { ConsoleArt } from '../components/ConsoleArt'
import { ConsoleWork } from '../components/ConsoleWork'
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
  getConsoleWorkspace,
  linkConsole,
  pickFolder,
  probeConsole,
  refreshConsoles,
  renameConsole,
  unpairConsole,
} from '../lib/core'
import type { ConsoleRecord, ConsoleWorkspace, UsbAccount, WorkspaceConsole } from '../lib/types'
import { useDesktop } from '../state/context'

type ConsoleTile = {
  id: string
  name: string
  address: string
  kind: string
  record: ConsoleRecord | null
  workspace: WorkspaceConsole | null
}

function kindLabel(tile: ConsoleTile): string {
  if (tile.workspace?.hostPreview) {
    return 'Development'
  }
  if (tile.record?.kind === 'playstation' || tile.kind === 'playstation') {
    return tile.record?.hostType?.trim() || 'PS5'
  }
  return 'Velocity'
}

function statusLabel(tile: ConsoleTile): string {
  if (tile.record?.kind === 'playstation') {
    if (tile.record.linkState === 'linked') {
      return tile.record.standby ? 'Paired, standby' : 'Paired'
    }
    return tile.workspace?.engineRunning ? 'Velocity running' : 'Saved'
  }
  if (tile.workspace?.engineRunning || tile.record?.engineRunning) {
    return 'Velocity running'
  }
  return 'Not answering'
}

function statusClass(tile: ConsoleTile): string {
  if (tile.record?.kind === 'playstation' && tile.record.linkState === 'linked') {
    return 'pill pill-ok'
  }
  return tile.workspace?.engineRunning || tile.record?.engineRunning
    ? 'pill pill-ok'
    : 'pill'
}

function secondaryLine(tile: ConsoleTile): string {
  if (tile.record?.kind === 'playstation') {
    return [tile.address, tile.record.firmwareLabel ?? tile.record.firmware]
      .filter(Boolean)
      .join(' · ')
  }
  const port = tile.workspace?.port ?? tile.record?.port
  return [port ? `${tile.address}:${port}` : tile.address, tile.record?.environment]
    .filter(Boolean)
    .join(' · ')
}

export function ConsolesPage() {
  const { runtime, consoles, refresh, status } = useDesktop()
  const [workspace, setWorkspace] = useState<ConsoleWorkspace | null>(null)
  const [workspaceLoading, setWorkspaceLoading] = useState(false)
  const workspaceLoaded = useRef(false)
  const [manualAddress, setManualAddress] = useState('')
  const [manualKind, setManualKind] = useState<'playstation' | 'manager'>('playstation')
  const [busy, setBusy] = useState<string | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [selectedId, setSelectedId] = useState<string | null>(null)
  const [accountDraft, setAccountDraft] = useState('')
  const [usbAccounts, setUsbAccounts] = useState<UsbAccount[]>([])
  const [usbChoice, setUsbChoice] = useState('')
  const [pairingId, setPairingId] = useState<string | null>(null)
  const [nameDraft, setNameDraft] = useState<string | null>(null)

  const tiles = useMemo(() => {
    const items: ConsoleTile[] = consoles.map((console) => ({
      id: console.id,
      name: console.name,
      address: console.address,
      kind: console.kind,
      record: console,
      workspace:
        workspace?.consoles.find((item) => item.address === console.address) ??
        null,
    }))
    for (const item of workspace?.consoles ?? []) {
      if (items.some((tile) => tile.address === item.address)) {
        continue
      }
      items.push({
        id: item.id,
        name: item.name,
        address: item.address,
        kind: item.hostPreview ? 'manager' : 'playstation',
        record: null,
        workspace: item,
      })
    }
    return items
  }, [consoles, workspace])

  const selected = useMemo(
    () => tiles.find((tile) => tile.id === selectedId) ?? tiles[0] ?? null,
    [tiles, selectedId],
  )
  const draftName = nameDraft ?? selected?.name ?? ''

  const pairingConsole = useMemo(
    () => consoles.find((console) => console.id === pairingId) ?? null,
    [consoles, pairingId],
  )

  async function refreshWorkspace() {
    if (!runtime) {
      return
    }
    setWorkspaceLoading(true)
    try {
      setWorkspace(await getConsoleWorkspace())
    } finally {
      setWorkspaceLoading(false)
    }
  }

  useEffect(() => {
    if (!runtime) {
      return
    }
    let cancelled = false
    if (!workspaceLoaded.current) {
      setWorkspaceLoading(true)
    }
    void getConsoleWorkspace()
      .then((next) => {
        if (!cancelled) {
          setWorkspace(next)
          workspaceLoaded.current = true
        }
      })
      .catch((err: unknown) => {
        if (!cancelled) {
          setError(err instanceof Error ? err.message : String(err))
        }
      })
      .finally(() => {
        if (!cancelled) {
          setWorkspaceLoading(false)
        }
      })
    return () => {
      cancelled = true
    }
  }, [runtime, consoles])

  async function run(kind: string, work: () => Promise<void>) {
    if (!runtime) {
      return
    }
    setBusy(kind)
    setError(null)
    try {
      await work()
      await refresh()
      await refreshWorkspace()
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setBusy(null)
    }
  }

  function selectConsole(tile: ConsoleTile) {
    setSelectedId(tile.id)
    setNameDraft(tile.name)
    setAccountDraft('')
    setUsbAccounts([])
    setUsbChoice('')
  }

  function startPairing(console: ConsoleRecord) {
    setSelectedId(console.id)
    setPairingId(console.id)
  }

  return (
    <div className="stack">
      <header className="page-header">
        <h1>Consoles</h1>
        <p className="muted">
          Find a PlayStation, then stay on that console for pairing, saves,
          and jobs.
        </p>
      </header>
      {error ? <p className="error">{error}</p> : null}
      {busy === 'ps-scan' ? <Loading label="Searching for PlayStations." /> : null}
      {busy === 'scan' ? <Loading label="Searching for a Velocity engine." /> : null}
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
              {busy === 'scan' ? 'Scanning…' : 'Find Velocity Engine'}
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

      {tiles.length === 0 ? (
        <EmptyState
          title="No consoles saved"
          body="Find PlayStations, find Velocity, or enter an IP address."
        />
      ) : (
        <div className="console-grid">
          {tiles.map((tile) => {
            const selectedRow = tile.id === selected?.id
            const needsPair =
              tile.record?.kind === 'playstation' &&
              tile.record.linkState !== 'linked'
            return (
              <article
                className={selectedRow ? 'console-tile selected' : 'console-tile'}
                key={tile.id}
              >
                <button
                  className="console-tile-main"
                  type="button"
                  onClick={() => selectConsole(tile)}
                  aria-pressed={selectedRow}
                >
                  <span className="console-art">
                    <ConsoleArt kind={tile.record?.kind ?? tile.kind} />
                  </span>
                  <span className="console-tile-name">{tile.name}</span>
                  <span className="console-tile-sub">
                    <span className="console-tile-kind">{kindLabel(tile)}</span>
                    {needsPair && tile.record?.reachable ? null : (
                      <span className={statusClass(tile)}>{statusLabel(tile)}</span>
                    )}
                  </span>
                  <span className="console-tile-meta">{secondaryLine(tile)}</span>
                </button>
                <div className="console-tile-actions">
                  {needsPair && tile.record ? (
                    <button
                      className="btn btn-small"
                      type="button"
                      disabled={!runtime || busy !== null}
                      onClick={() => startPairing(tile.record!)}
                    >
                      Pair
                    </button>
                  ) : null}
                  {tile.record ? (
                    <button
                      className="btn btn-small"
                      type="button"
                      disabled={!runtime || busy !== null}
                      onClick={() =>
                        void run(tile.record!.id, async () => {
                          await probeConsole(tile.record!.id)
                        })
                      }
                    >
                      {busy === tile.record.id ? 'Checking…' : 'Check'}
                    </button>
                  ) : null}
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
            <span className={statusClass(selected)}>{statusLabel(selected)}</span>
          </div>
          <p className="console-detail">
            {selected.record?.kind === 'playstation'
              ? [
                  selected.record.hostId ? `Host ID ${selected.record.hostId}` : null,
                  selected.record.accountHint,
                  selected.record.lastSeenAt
                    ? `Last seen ${selected.record.lastSeenAt}`
                    : null,
                ]
                  .filter(Boolean)
                  .join(' · ')
              : [
                  selected.record?.payload,
                  selected.record
                    ? selected.record.hardwareVerified
                      ? 'Hardware verified'
                      : 'Hardware unverified'
                    : null,
                  selected.record?.lastSeenAt
                    ? `Last seen ${selected.record.lastSeenAt}`
                    : null,
                ]
                  .filter(Boolean)
                  .join(' · ')}
          </p>
          {selected.record?.lastError &&
          ((selected.record.kind === 'playstation' && !selected.record.reachable) ||
            (selected.record.kind !== 'playstation' &&
              !selected.record.engineRunning)) ? (
            <p className="error">{selected.record.lastError}</p>
          ) : null}

          {selected.record?.kind === 'playstation' &&
          selected.record.linkState === 'linked' ? (
            <div className="console-tile-actions">
              <Link className="btn btn-small" to="/transfer">
                Open Data Transfer
              </Link>
            </div>
          ) : selected.record?.kind === 'playstation' ? (
            <div className="console-tile-actions">
              <button
                className="btn btn-small"
                type="button"
                disabled={!runtime || busy !== null}
                onClick={() => startPairing(selected.record!)}
              >
                Pair
              </button>
            </div>
          ) : null}

          {selected.record ? (
            <details className="manual-drawer">
              <summary>Manage this console</summary>
              <form
                className="field-row"
                onSubmit={(event) => {
                  event.preventDefault()
                  void run(`rename-${selected.record!.id}`, async () => {
                    const saved = await renameConsole(selected.record!.id, draftName)
                    setNameDraft(saved.name)
                  })
                }}
              >
                <input
                  className="field"
                  value={draftName}
                  onChange={(event) => setNameDraft(event.target.value)}
                  disabled={!runtime || busy !== null}
                  aria-label="Console name"
                  maxLength={32}
                />
                <button
                  className="btn"
                  type="submit"
                  disabled={!runtime || busy !== null || draftName.trim() === ''}
                >
                  {busy === `rename-${selected.record.id}` ? 'Saving…' : 'Rename'}
                </button>
              </form>
              <div className="console-tile-actions">
                {selected.record.kind === 'playstation' &&
                selected.record.linkState === 'linked' ? (
                  <button
                    className="btn btn-small"
                    type="button"
                    disabled={!runtime || busy !== null}
                    onClick={() =>
                      void run(`unpair-${selected.record!.id}`, async () => {
                        await unpairConsole(selected.record!.id)
                      })
                    }
                  >
                    {busy === `unpair-${selected.record.id}`
                      ? 'Forgetting…'
                      : 'Forget pairing'}
                  </button>
                ) : null}
                <button
                  className="btn btn-small"
                  type="button"
                  disabled={!runtime || busy !== null}
                  onClick={() =>
                    void run(`forget-${selected.record!.id}`, async () => {
                      await forgetConsole(selected.record!.id)
                      setSelectedId(null)
                      setNameDraft(null)
                      if (pairingId === selected.record!.id) {
                        setPairingId(null)
                      }
                    })
                  }
                >
                  Forget this console
                </button>
              </div>
            </details>
          ) : null}
        </section>
      ) : null}

      {workspaceLoading ? <Loading label="Checking the console manager." /> : null}
      {selected?.workspace ? (
        <ConsoleWork
          key={selected.workspace.id}
          selected={selected.workspace}
          onRefresh={async () => {
            await refresh()
            await refreshWorkspace()
          }}
        />
      ) : selected ? (
        <p className="muted">
          {selected.record?.kind === 'playstation' && !selected.workspace
            ? selected.record.linkState === 'linked'
              ? 'This PS5 is paired. Open Data Transfer to copy saves, or start Velocity Engine to browse saves and run jobs here.'
              : 'This PlayStation is saved. Pair it for Data Transfer, or start Velocity Engine to browse saves and run jobs here.'
            : 'Velocity Engine is not answering on this console yet.'}
        </p>
      ) : null}

      {pairingConsole && pairingConsole.kind === 'playstation' && pairingConsole.linkState !== 'linked' ? (
        <PairWizard
          key={pairingConsole.id}
          console={pairingConsole}
          computerName={status?.settings.pairingHostName?.trim() || 'Velocity Pairing'}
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
    </div>
  )
}

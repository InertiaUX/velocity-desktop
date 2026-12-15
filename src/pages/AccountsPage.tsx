import { useEffect, useState, type FormEvent } from 'react'
import { openUrl } from '@tauri-apps/plugin-opener'
import { Loading } from '../components/Loading'
import { addPsnAccount, checkAccounts, isDesktopRuntime, removeAccount } from '../lib/core'
import type { PsnAccount } from '../lib/types'
import { useDesktop } from '../state/context'

const LOOKUP_MISSED = 'Velocity could not find that PSN.'
const PROFILE_URL = 'https://web.np.playstation.com/api/basicProfile/v1/profile/users/me'
const PLAYSTATION_URL = 'https://www.playstation.com/'

function openGuide(url: string) {
  if (!isDesktopRuntime()) {
    window.open(url, '_blank', 'noopener')
    return
  }
  void openUrl(url)
}

function whereLabel(account: PsnAccount): string {
  if (account.source === 'psn') {
    return account.consoleName ? `Added from ${account.consoleName}` : 'Added from PSN'
  }
  if (account.source === 'manual') {
    return 'Account ID saved on this computer'
  }
  if (account.consoleName) {
    return account.source === 'console'
      ? `Saved with ${account.consoleName}`
      : `From ${account.consoleName}`
  }
  return 'On this computer'
}

export function AccountsPage() {
  const { runtime, refresh } = useDesktop()
  const [accounts, setAccounts] = useState<PsnAccount[]>([])
  const [psn, setPsn] = useState('')
  const [loading, setLoading] = useState(runtime)
  const [busy, setBusy] = useState<string | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [lookupHelp, setLookupHelp] = useState(false)
  const queryKey = runtime ? 'desktop' : 'browser'
  const [seenQuery, setSeenQuery] = useState(queryKey)
  if (seenQuery !== queryKey) {
    setSeenQuery(queryKey)
    setLoading(runtime)
  }

  useEffect(() => {
    if (!runtime) {
      return
    }
    let cancelled = false
    void checkAccounts()
      .then((next) => {
        if (!cancelled) {
          setAccounts(next)
          setError(null)
          void refresh()
        }
      })
      .catch((err: unknown) => {
        if (!cancelled) {
          setError(err instanceof Error ? err.message : String(err))
        }
      })
      .finally(() => {
        if (!cancelled) {
          setLoading(false)
        }
      })
    return () => {
      cancelled = true
    }
  }, [runtime, refresh])

  async function checkAgain() {
    if (!runtime || busy) {
      return
    }
    setBusy('check')
    setError(null)
    setLookupHelp(false)
    try {
      setAccounts(await checkAccounts())
      await refresh()
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setBusy(null)
    }
  }

  async function addAccount(event: FormEvent) {
    event.preventDefault()
    if (!runtime || busy || psn.trim() === '') {
      return
    }
    setBusy('add')
    setError(null)
    setLookupHelp(false)
    try {
      setAccounts(await addPsnAccount(psn.trim()))
      setPsn('')
      await refresh()
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err)
      setError(message)
      setLookupHelp(message === LOOKUP_MISSED)
    } finally {
      setBusy(null)
    }
  }

  async function remove(account: PsnAccount) {
    if (!runtime || busy) {
      return
    }
    setBusy(account.accountHex)
    setError(null)
    try {
      setAccounts(await removeAccount(account.accountHex))
      await refresh()
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setBusy(null)
    }
  }

  return (
    <div className="stack">
      <header className="page-header">
        <h1>Accounts</h1>
        <p className="muted">
          PSN accounts saved on this computer. Velocity can read them from a manager on your
          network, or look up a public PSN.
        </p>
      </header>
      <section className="panel">
        <h2>Add from PSN</h2>
        <p className="muted">Enter a PSN, or paste an account ID.</p>
        <form className="field-row" onSubmit={(event) => void addAccount(event)}>
          <label className="field" htmlFor="psn-name">
            PSN
            <input
              id="psn-name"
              value={psn}
              disabled={!runtime || busy !== null}
              placeholder="Your PSN"
              autoComplete="off"
              onChange={(event) => setPsn(event.target.value)}
            />
          </label>
          <button className="btn" type="submit" disabled={!runtime || busy !== null || psn.trim() === ''}>
            Add
          </button>
        </form>
        {lookupHelp ? (
          <div className="account-help">
            <p className="error">{LOOKUP_MISSED}</p>
            <p className="muted">
              Check for accounts while Velocity is running on the PlayStation, or paste an ID into
              the same field.
            </p>
            <p className="muted">A 16-character hex ID is the PS4 USB save folder name.</p>
            <p className="muted">
              The long decimal ID is accountId from{' '}
              <button type="button" className="text-link" onClick={() => openGuide(PROFILE_URL)}>
                {PROFILE_URL}
              </button>{' '}
              after you sign in at{' '}
              <button type="button" className="text-link" onClick={() => openGuide(PLAYSTATION_URL)}>
                playstation.com
              </button>
              .
            </p>
          </div>
        ) : null}
      </section>
      <div className="locator-head">
        <h2>On this computer</h2>
        <button className="btn" type="button" disabled={!runtime || busy !== null} onClick={() => void checkAgain()}>
          Check for accounts
        </button>
      </div>
      {error && !lookupHelp ? <p className="error">{error}</p> : null}
      {loading || busy === 'check' ? <Loading label="Checking for accounts." /> : null}
      {!loading && accounts.length === 0 ? (
        <section className="panel">
          <p className="muted">
            No accounts yet. Check while Velocity is running on the PlayStation, or add your PSN.
          </p>
        </section>
      ) : null}
      {accounts.length > 0 ? (
        <ul className="account-list">
          {accounts.map((account) => (
            <li key={account.accountHex}>
              <div>
                <strong>{account.psn ?? 'PSN not found'}</strong>
                <p className="muted">{whereLabel(account)}</p>
                <p className="account-id">Account ID {account.accountId}</p>
                <p className="account-id">{account.accountHex}</p>
              </div>
              <button
                className="btn btn-small"
                type="button"
                disabled={busy !== null}
                onClick={() => void remove(account)}
              >
                Remove
              </button>
            </li>
          ))}
        </ul>
      ) : null}
    </div>
  )
}

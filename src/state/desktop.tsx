import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import {
  getCoreStatus,
  isDesktopRuntime,
  listActivity,
  listConsoles,
  updateSettings,
} from '../lib/core'
import type {
  ActivityEvent,
  ConsoleRecord,
  CoreStatus,
  DesktopSettings,
} from '../lib/types'
import { checkForUpdate } from '../lib/updates'
import { DesktopContext } from './context'

const BROWSER_ERROR =
  'Open this window through Velocity Desktop, not a browser tab.'

export function DesktopProvider({ children }: { children: ReactNode }) {
  const runtime = isDesktopRuntime()
  const [ready, setReady] = useState(!runtime)
  const [error, setError] = useState<string | null>(runtime ? null : BROWSER_ERROR)
  const [status, setStatus] = useState<CoreStatus | null>(null)
  const [activity, setActivity] = useState<ActivityEvent[]>([])
  const [consoles, setConsoles] = useState<ConsoleRecord[]>([])
  const updateChecked = useRef(false)

  const refresh = useCallback(async () => {
    if (!runtime) {
      return
    }
    const [nextStatus, nextActivity, nextConsoles] = await Promise.all([
      getCoreStatus(),
      listActivity(),
      listConsoles(),
    ])
    setStatus(nextStatus)
    setActivity(nextActivity)
    setConsoles(nextConsoles)
    setError(null)
    setReady(true)
  }, [runtime])

  const saveSettings = useCallback(
    async (settings: DesktopSettings) => {
      const saved = await updateSettings(settings)
      setStatus((current) => (current ? { ...current, settings: saved } : current))
      await refresh()
    },
    [refresh],
  )

  useEffect(() => {
    if (!runtime) {
      return
    }

    let cancelled = false

    void (async () => {
      try {
        const [nextStatus, nextActivity, nextConsoles] = await Promise.all([
          getCoreStatus(),
          listActivity(),
          listConsoles(),
        ])
        if (cancelled) {
          return
        }
        setStatus(nextStatus)
        setActivity(nextActivity)
        setConsoles(nextConsoles)
        setError(null)
      } catch (err) {
        if (!cancelled) {
          setError(err instanceof Error ? err.message : String(err))
        }
      } finally {
        if (!cancelled) {
          setReady(true)
        }
      }
    })()

    return () => {
      cancelled = true
    }
  }, [runtime])

  useEffect(() => {
    if (!runtime || !status || updateChecked.current) {
      return
    }
    if (status.settings.autoUpdate === false) {
      updateChecked.current = true
      return
    }
    updateChecked.current = true
    void checkForUpdate(true).catch(() => undefined)
  }, [runtime, status])

  useEffect(() => {
    if (!runtime) {
      return
    }
    const timer = window.setInterval(() => {
      void refresh().catch((err: unknown) => {
        setError(err instanceof Error ? err.message : String(err))
      })
    }, 5000)
    return () => {
      window.clearInterval(timer)
    }
  }, [runtime, refresh])

  const value = useMemo(
    () => ({
      ready,
      runtime,
      error,
      status,
      activity,
      consoles,
      refresh,
      saveSettings,
    }),
    [ready, runtime, error, status, activity, consoles, refresh, saveSettings],
  )

  return <DesktopContext.Provider value={value}>{children}</DesktopContext.Provider>
}

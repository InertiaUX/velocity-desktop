import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import {
  getCoreStatus,
  getModulesFolder,
  isDesktopRuntime,
  listActivity,
  listConsoles,
  reportClientError,
  updateSettings,
} from '../lib/core'
import type {
  ActivityEvent,
  ConsoleRecord,
  CoreStatus,
  DesktopSettings,
  ModulesFolder,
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
  const [modules, setModules] = useState<ModulesFolder | null>(null)
  const updateChecked = useRef(false)

  const refreshModules = useCallback(async () => {
    if (!runtime) {
      return
    }
    setModules(await getModulesFolder())
  }, [runtime])

  const refresh = useCallback(async () => {
    if (!runtime) {
      return
    }
    const [nextStatus, nextActivity, nextConsoles, nextModules] = await Promise.all([
      getCoreStatus(),
      listActivity(),
      listConsoles(),
      getModulesFolder(),
    ])
    setStatus(nextStatus)
    setActivity(nextActivity)
    setConsoles(nextConsoles)
    setModules(nextModules)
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
        const [nextStatus, nextActivity, nextConsoles, nextModules] = await Promise.all([
          getCoreStatus(),
          listActivity(),
          listConsoles(),
          getModulesFolder(),
        ])
        if (cancelled) {
          return
        }
        setStatus(nextStatus)
        setActivity(nextActivity)
        setConsoles(nextConsoles)
        setModules(nextModules)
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
    if (!runtime) {
      return
    }
    const reported = new Set<string>()
    const sendOnce = (code: 'frontend_error' | 'unhandled_promise') => {
      if (reported.has(code)) {
        return
      }
      reported.add(code)
      void reportClientError(code).catch(() => undefined)
    }
    const onError = () => sendOnce('frontend_error')
    const onUnhandledRejection = () => sendOnce('unhandled_promise')
    window.addEventListener('error', onError)
    window.addEventListener('unhandledrejection', onUnhandledRejection)
    return () => {
      window.removeEventListener('error', onError)
      window.removeEventListener('unhandledrejection', onUnhandledRejection)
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

  const communityEnabled = Boolean(
    modules?.modules.some((item) => item.id === 'community'),
  )

  const value = useMemo(
    () => ({
      ready,
      runtime,
      error,
      status,
      activity,
      consoles,
      modules,
      communityEnabled,
      refresh,
      refreshModules,
      saveSettings,
    }),
    [
      ready,
      runtime,
      error,
      status,
      activity,
      consoles,
      modules,
      communityEnabled,
      refresh,
      refreshModules,
      saveSettings,
    ],
  )

  return <DesktopContext.Provider value={value}>{children}</DesktopContext.Provider>
}

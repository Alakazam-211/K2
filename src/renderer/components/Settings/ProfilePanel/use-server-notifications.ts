// The servers Your Settings → Notifications lists, each read and written
// with its own login (notifications-model.ts). One server failing, offline
// or too old never holds up the others. Everything stays in this hook's
// memory: nothing is stored, shared or sent anywhere else.

import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { useConnectHostStore } from '@/stores/connect-host'
import { isWebClient } from '@/lib/is-web'
import { windowTopBarTarget } from '@/components/TopBar/top-bar-scope'
import { setMyServerBell, setMyWorkspacePush, type NotifyPrefs } from '../sections/notify-api'
import { fetchMyEmailNotices, setMyNoticeMute } from '../sections/email-notice-api'
import type { SaveState } from '../controls/SettingControls'
import { useProfilePanel } from './profile-panel-context'
import { profileServers, type ProfileServer } from './server-profiles-model'
import { mayWriteNotify, readServerNotifications, type NotifyServerState } from './notifications-model'

const LOADING: NotifyServerState = { kind: 'loading' }
const SAVED_MS = 2000

export interface ServerNotifications {
  servers: ProfileServer[]
  stateOf: (server: ProfileServer) => NotifyServerState
  reload: (server: ProfileServer) => void
  /** Your bell for `server`: every push from it on or off. */
  setBell: (server: ProfileServer, enabled: boolean) => void
  /** Your push for one agent there; null: back to the default. */
  setPush: (server: ProfileServer, projectId: string, threadPush: boolean | null) => void
  /** Your email notices from one agent there. */
  setEmail: (server: ProfileServer, projectId: string, on: boolean) => void
  /** The last write's outcome on one row (`bell`, `push:<id>`, `email:<id>`). */
  saveOf: (server: ProfileServer, row: string) => SaveState
  /** A write is in flight on `server`. */
  busy: (server: ProfileServer) => boolean
}

/** A newer read or write for `key`: an older answer is dropped. */
function bump(generations: Map<string, number>, key: string): number {
  const gen = (generations.get(key) ?? 0) + 1
  generations.set(key, gen)
  return gen
}

type OkState = Extract<NotifyServerState, { kind: 'ok' }>

/** A card's values after a `notify/prefs` write (its answer is the read's
 *  shape). */
function withPrefs(prefs: NotifyPrefs): (prev: OkState) => NotifyServerState {
  return (prev) => ({ ...prev, prefs })
}

function errorText(e: unknown): string {
  return e instanceof Error ? e.message : String(e)
}

export function useServerNotifications(): ServerNotifications {
  const { serverName } = useProfilePanel()
  const hosts = useConnectHostStore((s) => s.hosts)
  const activeHost = useConnectHostStore((s) => s.activeHost)
  const web = isWebClient()
  const servers = useMemo(
    () => profileServers(hosts, activeHost, web, windowTopBarTarget().scope, serverName),
    [hosts, activeHost, web, serverName],
  )

  const [states, setStates] = useState<Record<string, NotifyServerState>>({})
  const [saves, setSaves] = useState<Record<string, SaveState>>({})
  const [inFlight, setInFlight] = useState<ReadonlySet<string>>(new Set())
  const generation = useRef(new Map<string, number>())
  const timers = useRef(new Map<string, ReturnType<typeof setTimeout>>())
  const statesRef = useRef(states)
  statesRef.current = states
  const unmounted = useRef(false)
  useEffect(() => {
    unmounted.current = false
    const t = timers.current
    return () => {
      unmounted.current = true
      for (const id of t.values()) clearTimeout(id)
    }
  }, [])

  const read = useCallback((server: ProfileServer) => {
    const gen = bump(generation.current, server.key)
    setStates((s) => ({ ...s, [server.key]: LOADING }))
    void readServerNotifications(server).then((state) => {
      if (generation.current.get(server.key) !== gen || unmounted.current) return
      setStates((s) => ({ ...s, [server.key]: state }))
    })
  }, [])

  const serverKeys = servers.map((s) => `${s.key}|${s.hostKey}`).join(',')
  useEffect(() => {
    for (const s of servers) read(s)
    return () => {
      for (const s of servers) bump(generation.current, s.key)
    }
    // The list's identity is its keys.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [serverKeys, read])

  const stateOf = useCallback((server: ProfileServer): NotifyServerState => states[server.key] ?? LOADING, [states])

  const note = useCallback((key: string, state: SaveState) => {
    const old = timers.current.get(key)
    if (old) clearTimeout(old)
    timers.current.delete(key)
    setSaves((m) => ({ ...m, [key]: state }))
    if (state === 'saved') {
      timers.current.set(
        key,
        setTimeout(() => {
          timers.current.delete(key)
          if (!unmounted.current) setSaves((m) => ({ ...m, [key]: 'idle' }))
        }, SAVED_MS),
      )
    }
  }, [])

  /** One write to `server`, only when its card was read as yours; the
   *  answer replaces the card's values. */
  const write = useCallback(
    (server: ProfileServer, row: string, run: () => Promise<(prev: OkState) => NotifyServerState>) => {
      const current = statesRef.current[server.key] ?? LOADING
      if (!mayWriteNotify(server, current)) return
      const key = `${server.key}|${row}`
      setInFlight((s) => new Set(s).add(server.key))
      void run().then(
        (next) => {
          if (unmounted.current) return
          // A read in flight is older than this answer.
          bump(generation.current, server.key)
          setStates((s) => {
            const prev = s[server.key]
            return prev?.kind === 'ok' ? { ...s, [server.key]: next(prev) } : s
          })
          note(key, 'saved')
        },
        (e: unknown) => {
          if (!unmounted.current) note(key, { error: errorText(e) || `Couldn’t reach ${server.name}.` })
        },
      ).finally(() => {
        if (unmounted.current) return
        setInFlight((s) => {
          const n = new Set(s)
          n.delete(server.key)
          return n
        })
      })
    },
    [note],
  )

  const setBell = useCallback(
    (server: ProfileServer, enabled: boolean) =>
      write(server, 'bell', async () => withPrefs(await setMyServerBell(enabled, server.scope))),
    [write],
  )

  const setPush = useCallback(
    (server: ProfileServer, projectId: string, threadPush: boolean | null) =>
      write(server, `push:${projectId}`, async () => withPrefs(await setMyWorkspacePush(projectId, threadPush, server.scope))),
    [write],
  )

  const setEmail = useCallback(
    (server: ProfileServer, projectId: string, on: boolean) =>
      write(server, `email:${projectId}`, async () => {
        await setMyNoticeMute(server.scope, projectId, !on)
        const email = await fetchMyEmailNotices(server.scope)
        return (prev) => ({ ...prev, email })
      }),
    [write],
  )

  const saveOf = useCallback((server: ProfileServer, row: string): SaveState => saves[`${server.key}|${row}`] ?? 'idle', [saves])
  const busy = useCallback((server: ProfileServer) => inFlight.has(server.key), [inFlight])

  return { servers, stateOf, reload: read, setBell, setPush, setEmail, saveOf, busy }
}

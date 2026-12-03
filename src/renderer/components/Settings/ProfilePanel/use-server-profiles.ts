// The servers Home Server and Server Profiles list, each read with its own
// login, and how each compares with home. Everything stays in this hook's
// memory: nothing is stored, shared or sent anywhere else.

import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { useConnectHostStore } from '@/stores/connect-host'
import { isWebClient } from '@/lib/is-web'
import { windowTopBarTarget } from '@/components/TopBar/top-bar-scope'
import { useProfilePanel } from './profile-panel-context'
import { homeOf, useHomeServerStore } from './home-server'
import { picturesLookAlike } from './picture-match'
import {
  mayWriteAs,
  profileDiffs,
  profileServers,
  readPictureBytes,
  readServerProfile,
  type HomeProfile,
  type ProfileField,
  type ProfileServer,
  type ServerState,
} from './server-profiles-model'

const LOADING: ServerState = { kind: 'loading' }

export interface ServerProfiles {
  servers: ProfileServer[]
  home: ProfileServer | null
  stateOf: (server: ProfileServer) => ServerState
  /** What differs from home; null while it isn't known (home or the
   *  server still reading, or the pictures being compared). */
  diffsOf: (server: ProfileServer) => ProfileField[] | null
  /** Read one server again (or every one). */
  reload: (server?: ProfileServer) => void
  /** Home's three values and its picture's bytes, read again now, for a
   *  sync. Null when home can't be read. */
  homeProfile: () => Promise<HomeProfile | null>
  /** What to write to `server` from a fresh home read. */
  fieldsFor: (server: ProfileServer, home: HomeProfile) => ProfileField[]
  homeReachable: boolean
  /** Home couldn't be read (offline, signed out, refused, too old). */
  homeDown: boolean
  chooseHome: (server: ProfileServer) => void
  /** Your picture on `server` (a data URL), once read; null: none yet. */
  pictureUrlOf: (server: ProfileServer) => string | null
}

export function useServerProfiles(): ServerProfiles {
  const { serverName } = useProfilePanel()
  const hosts = useConnectHostStore((s) => s.hosts)
  const activeHost = useConnectHostStore((s) => s.activeHost)
  const choice = useHomeServerStore((s) => s.choice)
  const choose = useHomeServerStore((s) => s.choose)
  const web = isWebClient()
  const servers = useMemo(
    () => profileServers(hosts, activeHost, web, windowTopBarTarget().scope, serverName),
    [hosts, activeHost, web, serverName],
  )
  const home = homeOf(servers, choice, web)

  const [states, setStates] = useState<Record<string, ServerState>>({})
  const [alike, setAlike] = useState<Record<string, boolean>>({})
  // Picture bytes by server and hash, and comparisons made: this open only.
  const bytes = useRef(new Map<string, Promise<string | null>>())
  const generation = useRef(new Map<string, number>())
  const comparing = useRef(new Set<string>())
  const unmounted = useRef(false)
  useEffect(() => {
    unmounted.current = false
    return () => {
      unmounted.current = true
    }
  }, [])

  const read = useCallback((server: ProfileServer) => {
    const gen = (generation.current.get(server.key) ?? 0) + 1
    generation.current.set(server.key, gen)
    setStates((s) => ({ ...s, [server.key]: LOADING }))
    void readServerProfile(server).then((state) => {
      if (generation.current.get(server.key) !== gen) return
      setStates((s) => ({ ...s, [server.key]: state }))
    })
  }, [])

  const serverKeys = servers.map((s) => `${s.key}|${s.hostKey}`).join(',')
  useEffect(() => {
    for (const s of servers) read(s)
    return () => {
      // A late answer after the list changed (or the page closed) is dropped.
      for (const s of servers) generation.current.set(s.key, (generation.current.get(s.key) ?? 0) + 1)
    }
    // The list's identity is its keys.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [serverKeys, read])

  const stateOf = useCallback((server: ProfileServer): ServerState => states[server.key] ?? LOADING, [states])

  const pictureOf = useCallback((server: ProfileServer, login: string, hash: string): Promise<string | null> => {
    const k = `${server.hostKey}|${hash}`
    let p = bytes.current.get(k)
    if (!p) {
      p = readPictureBytes(server.scope, login).catch(() => null)
      bytes.current.set(k, p)
    }
    return p
  }, [])

  // Each row's own picture, read once per server and hash, for its face.
  const [urls, setUrls] = useState<Record<string, string>>({})
  useEffect(() => {
    for (const s of servers) {
      const st = states[s.key]
      if (st?.kind !== 'ok' || !st.values.pictureHash) continue
      const k = `${s.hostKey}|${st.values.pictureHash}`
      if (k in urls) continue
      void pictureOf(s, st.pictureLogin, st.values.pictureHash).then((url) => {
        if (url && !unmounted.current) setUrls((m) => (k in m ? m : { ...m, [k]: url }))
      })
    }
  }, [servers, states, urls, pictureOf])
  const pictureUrlOf = useCallback(
    (server: ProfileServer): string | null => {
      const st = states[server.key]
      if (st?.kind !== 'ok' || !st.values.pictureHash) return null
      return urls[`${server.hostKey}|${st.values.pictureHash}`] ?? null
    },
    [states, urls],
  )

  // Compare pictures whose hashes differ (each server re-encodes).
  const homeState = home ? states[home.key] : undefined
  useEffect(() => {
    if (!home || homeState?.kind !== 'ok' || !homeState.values.pictureHash) return
    const homeHash = homeState.values.pictureHash
    for (const s of servers) {
      if (s.key === home.key) continue
      const st = states[s.key]
      if (st?.kind !== 'ok' || !st.values.pictureHash || st.values.pictureHash === homeHash) continue
      const pair = `${homeHash}|${s.hostKey}|${st.values.pictureHash}`
      if (pair in alike || comparing.current.has(pair)) continue
      comparing.current.add(pair)
      void Promise.all([
        pictureOf(home, homeState.pictureLogin, homeHash),
        pictureOf(s, st.pictureLogin, st.values.pictureHash),
      ])
        .then(([a, b]) => (a && b ? picturesLookAlike(a, b) : false))
        .then((same) => {
          comparing.current.delete(pair)
          if (!unmounted.current) setAlike((m) => (pair in m ? m : { ...m, [pair]: same }))
        })
    }
  }, [home, homeState, servers, states, alike, pictureOf])

  const diffsOf = useCallback(
    (server: ProfileServer): ProfileField[] | null => {
      if (!home || server.key === home.key) return null
      const st = states[server.key]
      if (homeState?.kind !== 'ok' || st?.kind !== 'ok') return null
      const a = homeState.values.pictureHash
      const b = st.values.pictureHash
      let same: boolean | null = null
      if (a && b && a !== b) {
        const pair = `${a}|${server.hostKey}|${b}`
        if (!(pair in alike)) return null
        same = alike[pair]
      }
      return profileDiffs(homeState.values, st.values, same)
    },
    [home, homeState, states, alike],
  )

  const reload = useCallback(
    (server?: ProfileServer) => {
      for (const s of server ? [server] : servers) read(s)
    },
    [servers, read],
  )

  // A sync reads home again first: never cached or stale home values.
  const homeProfile = useCallback(async (): Promise<HomeProfile | null> => {
    if (!home) return null
    const fresh = await readServerProfile(home)
    if (!unmounted.current) setStates((s) => ({ ...s, [home.key]: fresh }))
    // Never copied from a home read with another server's owner key.
    if (fresh.kind !== 'ok' || !mayWriteAs(home, fresh.credential)) return null
    const hash = fresh.values.pictureHash
    const picture = hash ? await readPictureBytes(home.scope, fresh.pictureLogin).catch(() => null) : null
    // A picture that couldn't be read is never sent as "none".
    if (hash && !picture) return null
    return { values: fresh.values, picture }
  }, [home])

  const fieldsFor = useCallback(
    (server: ProfileServer, fresh: HomeProfile): ProfileField[] => {
      const st = states[server.key]
      if (st?.kind !== 'ok') return []
      const a = fresh.values.pictureHash
      const b = st.values.pictureHash
      const pair = `${a}|${server.hostKey}|${b}`
      return profileDiffs(fresh.values, st.values, a && b && a !== b && pair in alike ? alike[pair] : null)
    },
    [states, alike],
  )

  /** Home was read as yours and can be synced from (not offline, signed
   *  out, refused, or another server's owner key). False while it is still
   *  being read. */
  const homeReachable = !!home && homeState?.kind === 'ok' && mayWriteAs(home, homeState.credential)
  const homeDown = !!homeState && homeState.kind !== 'loading' && !homeReachable

  const chooseHome = useCallback((server: ProfileServer) => choose(server.hostKey), [choose])

  return { servers, home, stateOf, diffsOf, reload, homeProfile, fieldsFor, homeReachable, homeDown, chooseHome, pictureUrlOf }
}

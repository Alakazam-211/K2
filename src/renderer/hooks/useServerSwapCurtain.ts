import { useEffect, useLayoutEffect, useRef } from 'react'
import { activeHostKey, useConnectHostStore } from '@/stores/connect-host'
import { markHostSwitchStage, markSwitchStart } from '@/lib/switch-timing'
import { dropSwapCurtain, raiseSwapCurtain, swapCurtainBuildMs } from '@/lib/server-swap-curtain'

/** The element the window's React tree is in (index.tsx). */
const ROOT_ID = 'root'

/**
 * ConnectionGate's side of a server switch (lib/server-swap-curtain).
 *
 * At the click, the connect-host store flips `activeHost` before React
 * renders the switch, so the window still shows the old server's app: if
 * one is on screen, a still copy of it goes up and a `host` switch trace
 * starts. A switch to a server that needs a password raises nothing, and
 * neither does the switch a sign-in finishes (its page was on top).
 *
 * - `appShown`: this render shows the app for `hostKey`.
 * - `hold`: the gate is only connecting (or showing the app). False on a
 *   failed connect, a migration, a failed load or the Voice & Chat only
 *   screen: the curtain comes down at once, before that screen paints.
 *   A sign-in drops it in the store change that raises it.
 *
 * A cold start shows no app before its first mount, so nothing goes up.
 */
export function useServerSwapCurtain({
  hostKey,
  appShown,
  hold,
}: {
  hostKey: string
  appShown: boolean
  hold: boolean
}): void {
  // The server whose app is on screen (set after each commit).
  const shownKey = useRef<string | null>(null)
  // The note for the switch trace: what building the copy cost at the click.
  const curtainNote = useRef<string | undefined>(undefined)

  useEffect(() => {
    return useConnectHostStore.subscribe((s, prev) => {
      if (s.pendingSignIn && !prev.pendingSignIn) dropSwapCurtain('signin', false)
      const next = activeHostKey(s.activeHost)
      const before = activeHostKey(prev.activeHost)
      if (next === before || shownKey.current !== before) return
      markSwitchStart('host', next)
      curtainNote.current = undefined
      if (s.pendingSignIn || prev.pendingSignIn) return
      if (s.activeHost !== 'local' && !s.activeHost.token) return
      const root = typeof document !== 'undefined' ? document.getElementById(ROOT_ID) : null
      if (root && raiseSwapCurtain(root)) curtainNote.current = `curtain=${Math.round(swapCurtainBuildMs())}ms`
    })
  }, [])

  useLayoutEffect(() => {
    const was = shownKey.current
    const now = appShown ? hostKey : null
    shownKey.current = now
    if (was === now) return
    if (was !== null) markHostSwitchStage('old_unmount', curtainNote.current)
    if (now !== null) markHostSwitchStage('gate_ready')
  })

  useLayoutEffect(() => {
    if (!hold) dropSwapCurtain('gate', false)
  })

  useEffect(() => () => dropSwapCurtain('unmount', false), [])
}

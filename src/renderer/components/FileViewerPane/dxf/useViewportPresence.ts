// The DXF tab's viewport in presence (0.47.2): wires `viewport-presence.ts`
// to the room's server. On only while the file is a doc there (its CAD core
// or the any-file core is on, `GET /cli/docs/cores?path=`), and publishing
// only while this tab is the one shown and the window is visible.

import { useCallback, useEffect, useRef, useState } from 'react'
import { useOptionalRoom } from '@/components/Room/RoomContext'
import { useIsTabVisible } from '@/contexts/TabVisibilityContext'
import type { ServerScope } from '@/kessel/server-scope'
import { postTier0View } from '@/lib/docs-tier0'
import { fetchLiveDocCore, liveDocsAvailable } from '@/lib/live-doc-core'
import { onDocCoresChanged } from '@/stores/session-events'
import { createViewportPresence, regionOf, visibleModelBox, type ViewBox, type ViewportPresence } from './viewport-presence'

/** The cores whose drawings are docs with presence (tier 0). */
const PRESENCE_CORES = new Set(['cad', 'any-file'])

/** Whether `path` is a doc with presence on `scope`'s server now. */
function usePresenceOn(scope: ServerScope | null, path: string | undefined): boolean {
  const [on, setOn] = useState(false)
  useEffect(() => {
    if (!scope || !path || !liveDocsAvailable(scope)) {
      setOn(false)
      return
    }
    let current = true
    const check = (): void => {
      fetchLiveDocCore(scope, path)
        .then((c) => current && setOn(c.on && PRESENCE_CORES.has(c.core)))
        .catch(() => current && setOn(false))
    }
    check()
    const off = onDocCoresChanged(scope, check)
    return () => {
      current = false
      off()
    }
  }, [scope, path])
  return on
}

function pageVisible(): boolean {
  return typeof document === 'undefined' || document.visibilityState === 'visible'
}

/**
 * A callback for the viewer's `apply(viewBox)`: what is on screen, in model
 * units, goes to presence (throttled). `el` is the element the SVG is
 * fitted into.
 */
export function useViewportPresence(filePath: string | undefined): (v: ViewBox, el: Element | null) => void {
  const scope = useOptionalRoom()?.scope ?? null
  const on = usePresenceOn(scope, filePath)
  const tabVisible = useIsTabVisible()
  const pub = useRef<ViewportPresence | null>(null)
  // The last view shown, so a publisher made later (the core check
  // answered after the first paint) starts from what is on screen.
  const last = useRef<{ path: string | undefined; region: string } | null>(null)
  const [pageShown, setPageShown] = useState(pageVisible)

  useEffect(() => {
    const onChange = (): void => setPageShown(pageVisible())
    document.addEventListener('visibilitychange', onChange)
    return () => document.removeEventListener('visibilitychange', onChange)
  }, [])

  useEffect(() => {
    if (!on || !scope || !filePath) return
    const p = createViewportPresence({
      post: (region) => postTier0View(scope, filePath, region),
      now: () => Date.now(),
      setTimer: (fn, ms) => setTimeout(fn, ms),
      clearTimer: (t) => clearTimeout(t as ReturnType<typeof setTimeout>),
    })
    pub.current = p
    if (last.current !== null && last.current.path === filePath) p.update(last.current.region)
    return () => {
      p.dispose()
      if (pub.current === p) pub.current = null
    }
  }, [on, scope, filePath])

  useEffect(() => {
    pub.current?.setVisible(on && tabVisible && pageShown)
  }, [on, tabVisible, pageShown])

  return useCallback((v: ViewBox, el: Element | null) => {
    const r = el?.getBoundingClientRect()
    const region = regionOf(visibleModelBox(v, r ? { width: r.width, height: r.height } : null))
    last.current = { path: filePath, region }
    pub.current?.update(region)
  }, [filePath])
}

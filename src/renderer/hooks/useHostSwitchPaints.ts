import { useEffect, useRef } from 'react'
import { perfCount } from '@/lib/perf/perf-count'
import { markHostSwitchStage } from '@/lib/switch-timing'
import { afterNextPaint, swapCurtainAppPainted, swapCurtainContentPainted } from '@/lib/server-swap-curtain'

/**
 * The app's side of a server switch (ConnectionGate keys the app by server,
 * so it mounts once per server): count the mount, and tell the timing trace
 * and the swap curtain when the app first painted and when it first painted
 * content (`contentReady`). The curtain fades out on content, or soon after
 * the first paint if content is slow.
 */
export function useHostSwitchPaints(contentReady: boolean): void {
  const counted = useRef(false)
  useEffect(() => {
    if (!counted.current) {
      counted.current = true
      perfCount('serverswitch.mount')
    }
    return afterNextPaint(() => {
      markHostSwitchStage('app_paint')
      swapCurtainAppPainted()
    })
  }, [])
  const contentSeen = useRef(false)
  useEffect(() => {
    if (!contentReady || contentSeen.current) return
    contentSeen.current = true
    return afterNextPaint(() => {
      markHostSwitchStage('content_paint')
      swapCurtainContentPainted()
    })
  }, [contentReady])
}

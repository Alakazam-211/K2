// When each message's `held_in_turn` line may show (`turnWaitLeftMs`): the
// app remembers when it first had the state, and draws again once the first
// of them is due. No timer runs while none waits.
import { useEffect, useMemo, useRef, useState } from 'react'
import type { OverlayThreadItem } from '@/components/SessionView/overlayThread'
import { deliveryOf, turnWaitLeftMs } from './threadDelivery'

/** The ids whose line must not show yet. */
export function useTurnWaits(items: readonly OverlayThreadItem[]): ReadonlySet<string> {
  const received = useRef(new Map<string, number>())
  const [tick, setTick] = useState(0)
  const { early, dueIn } = useMemo(() => {
    const now = Date.now()
    const had = received.current
    const held = new Map<string, number>()
    const early = new Set<string>()
    let dueIn = Infinity
    for (const it of items) {
      const d = it.doc.delivery != null && !it.pending ? deliveryOf(it.doc) : null
      if (d?.state !== 'held_in_turn') continue
      const at = had.get(it.id) ?? now
      held.set(it.id, at)
      const left = turnWaitLeftMs(d, at, now)
      if (left > 0) {
        early.add(it.id)
        dueIn = Math.min(dueIn, left)
      }
    }
    received.current = held
    return { early: early.size > 0 ? early : NONE, dueIn }
    // `tick`: a wait ran out.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [items, tick])
  useEffect(() => {
    if (!Number.isFinite(dueIn)) return
    const t = setTimeout(() => setTick((n) => n + 1), dueIn + 5)
    return () => clearTimeout(t)
  }, [dueIn, early])
  return early
}

const NONE: ReadonlySet<string> = new Set()

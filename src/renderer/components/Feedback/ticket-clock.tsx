// Tickets board — the relative-time clock ("2m ago").
//
// The board owns one clock and ticks it every 30 s while its page is on
// screen. Only the things that print a time listen to it: each card's age
// label (`TicketAge`) and the open ticket's view (`TicketNow`). A tick
// therefore redraws the labels whose text changed, never the cards, the
// list or the board. A label outside any board (no clock) reads the time
// once when it draws.

import React, { createContext, useContext, useEffect, useState, useSyncExternalStore } from 'react'
import { formatRelativeTime } from '@/lib/format-relative-time'

/** How often the age labels move on. */
export const TICKET_CLOCK_MS = 30_000

const nowSeconds = (): number => Math.floor(Date.now() / 1000)

export interface TicketClock {
  /** The clock's time, in unix seconds. */
  now(): number
  subscribe(listener: () => void): () => void
  /** Read the time again and tell the listeners if it moved. */
  tick(): void
}

export function createTicketClock(): TicketClock {
  let now = nowSeconds()
  const listeners = new Set<() => void>()
  return {
    now: () => now,
    subscribe(listener) {
      listeners.add(listener)
      return () => {
        listeners.delete(listener)
      }
    },
    tick() {
      const next = nowSeconds()
      if (next === now) return
      now = next
      for (const l of [...listeners]) l()
    },
  }
}

export const TicketClockContext = createContext<TicketClock | null>(null)

const noSubscribe = (): (() => void) => () => {}

/** The board's clock, ticking every 30 s while `paused` is false. Showing
 *  the page again brings the labels up to date at once. */
export function useTicketClock(paused: boolean): TicketClock {
  const [clock] = useState(createTicketClock)
  useEffect(() => {
    if (paused) return
    clock.tick()
    const id = setInterval(() => clock.tick(), TICKET_CLOCK_MS)
    return () => clearInterval(id)
  }, [clock, paused])
  return clock
}

/** The current time from the board's clock (unix seconds), redrawing the
 *  caller on each tick. */
export function useTicketNow(): number {
  const clock = useContext(TicketClockContext)
  const fallback = useState(nowSeconds)[0]
  return useSyncExternalStore(clock ? clock.subscribe : noSubscribe, clock ? clock.now : () => fallback)
}

/** Draws `children(nowSec)` and redraws it on each tick, so its parent
 *  doesn't have to. */
export function TicketNow({ children }: { children: (nowSec: number) => React.ReactNode }): React.JSX.Element {
  return <>{children(useTicketNow())}</>
}

/** A card's age ("2m ago"): redraws only when its own text changes. A
 *  given `nowSec` fixes the time instead (a card drawn on its own). */
export function TicketAge({
  createdAt,
  nowSec,
}: {
  createdAt: number | null | undefined
  nowSec?: number
}): React.JSX.Element {
  const ctx = useContext(TicketClockContext)
  const clock = nowSec === undefined ? ctx : null
  const fallback = useState(nowSeconds)[0]
  const label = useSyncExternalStore(clock ? clock.subscribe : noSubscribe, () =>
    formatRelativeTime(createdAt, clock ? clock.now() : (nowSec ?? fallback)),
  )
  return (
    <span data-testid="card-age" className="tabular-nums flex-shrink-0">
      {label}
    </span>
  )
}

// The account comes first. On a brand-new computer "Create your admin user"
// is up and can't be put off, so what opens by itself (What's new and its
// card, "Get this server ready for Apps") waits until the server no longer
// asks for an admin user. One rule (`adminUserNeeded`), one wait: everything
// waiting shares one question to the daemon and is let go together, in the
// order it began to wait.
//
// Then one at a time: What's new (and its card) holds the first window from
// the moment it starts waiting until it has nothing to show or is closed, and
// the Apps offer waits behind that hold too. So the two are never up together,
// and a press on one can't close or mark the other.

import { useEffect, useState, useSyncExternalStore } from 'react'
import { adminUserNeeded } from './OwnerAccountPrompt'

/** How often a waiting window asks again. */
export const ACCOUNT_FIRST_POLL_MS = 2000

const waiting = new Set<() => void>()
let timer: ReturnType<typeof setTimeout> | null = null
let asking = false

function ask(ms: number): void {
  if (timer === null && !asking) timer = setTimeout(() => void check(), ms)
}

async function check(): Promise<void> {
  timer = null
  if (!waiting.size) return
  asking = true
  let wait: boolean
  try {
    wait = await adminUserNeeded()
  } finally {
    asking = false
  }
  if (!waiting.size) return
  if (wait) return ask(ACCOUNT_FIRST_POLL_MS)
  const ready = [...waiting]
  waiting.clear()
  for (const go of ready) go()
}

/** Calls `then` once no admin user is needed: starts waiting after
 *  `firstMs`, asking every `ACCOUNT_FIRST_POLL_MS` while the form is up.
 *  Returns a stop; with nothing left waiting, nothing more is asked. */
export function afterAdminUser(then: () => void, firstMs = 0): () => void {
  const go = (): void => then()
  const start = setTimeout(() => {
    waiting.add(go)
    ask(0)
  }, firstMs)
  return () => {
    clearTimeout(start)
    waiting.delete(go)
    if (!waiting.size && timer !== null) {
      clearTimeout(timer)
      timer = null
    }
  }
}

let holds = 0
const holdWatchers = new Set<() => void>()

/** Holds the first window (What's new while it checks or is open): what
 *  waits `behindHolds` stays away until every hold is let go. Returns the
 *  release; calling it twice lets go once. */
export function holdFirstWindow(): () => void {
  holds += 1
  holdWatchers.forEach((f) => f())
  let held = true
  return () => {
    if (!held) return
    held = false
    holds -= 1
    holdWatchers.forEach((f) => f())
  }
}

function watchHolds(f: () => void): () => void {
  holdWatchers.add(f)
  return () => void holdWatchers.delete(f)
}
const nothingHeld = (): boolean => holds === 0

/** False until the server no longer asks for an admin user (servers and
 *  windows that never ask turn true at the first answer). `behindHolds`:
 *  also false while the first window is held (What's new), and again
 *  whenever it is held later. */
export function useAdminUserSettled({ behindHolds = false }: { behindHolds?: boolean } = {}): boolean {
  const [settled, setSettled] = useState(false)
  useEffect(() => afterAdminUser(() => setSettled(true)), [])
  const free = useSyncExternalStore(watchHolds, nothingHeld, nothingHeld)
  return settled && (!behindHolds || free)
}

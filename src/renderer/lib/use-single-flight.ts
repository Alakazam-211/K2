// One submit at a time for a form that sends a password.
//
// A `busy` React state is not enough: Enter plus a click, or a double
// click, can both run before the re-render that disables the button, and
// each would send the password (each try counts toward the server's
// lockout). A ref is set at once, so the second call sees it and does
// nothing.
import { useRef } from 'react'

export interface SingleFlight {
  /** Run `fn` unless a run is already in flight; then return undefined. */
  run<T>(fn: () => Promise<T>): Promise<T | undefined>
}

export function useSingleFlight(): SingleFlight {
  const inFlight = useRef(false)
  const api = useRef<SingleFlight | null>(null)
  if (!api.current) {
    api.current = {
      async run<T>(fn: () => Promise<T>): Promise<T | undefined> {
        if (inFlight.current) return undefined
        inFlight.current = true
        try {
          return await fn()
        } finally {
          inFlight.current = false
        }
      },
    }
  }
  return api.current
}

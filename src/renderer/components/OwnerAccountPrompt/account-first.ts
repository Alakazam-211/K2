// The account comes first. On a brand-new computer "Create your admin user"
// is up and can't be put off, so what opens by itself (What's new and its
// card, "Get this server ready for Apps") waits until the server no longer
// asks for an admin user. One rule (`adminUserNeeded`), one wait.

import { useEffect, useState } from 'react'
import { adminUserNeeded } from './OwnerAccountPrompt'

/** How often a waiting window asks again. */
export const ACCOUNT_FIRST_POLL_MS = 2000

/** Calls `then` once no admin user is needed: asks after `firstMs`, then
 *  every `ACCOUNT_FIRST_POLL_MS` while the form is up. Returns a stop. */
export function afterAdminUser(then: () => void, firstMs = 0): () => void {
  let gone = false
  let id = setTimeout(async function check(): Promise<void> {
    const wait = await adminUserNeeded()
    if (gone) return
    if (wait) id = setTimeout(check, ACCOUNT_FIRST_POLL_MS)
    else then()
  }, firstMs)
  return () => {
    gone = true
    clearTimeout(id)
  }
}

/** False until the server no longer asks for an admin user (servers and
 *  windows that never ask turn true at the first answer). */
export function useAdminUserSettled(): boolean {
  const [settled, setSettled] = useState(false)
  useEffect(() => afterAdminUser(() => setSettled(true)), [])
  return settled
}

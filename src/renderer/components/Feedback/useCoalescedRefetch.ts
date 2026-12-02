// Tickets — read the list when it's shown, then once per burst of ticket
// events: an agent filing, a reply and a status change can land together,
// and each one used to read every ticket again.

import { useEffect, useRef } from 'react'

/** A burst of ticket events within this window reads the list once, at
 *  its end. */
export const TICKET_REFETCH_COALESCE_MS = 500

/** Calls `load` when `active` turns true, and after `revision` changes
 *  while active: at most once per `ms`, always after the last change
 *  (trailing). Events while inactive wait; turning active reads anyway. */
export function useCoalescedRefetch(
  active: boolean,
  revision: number,
  load: () => void,
  ms: number = TICKET_REFETCH_COALESCE_MS,
): void {
  const loadRef = useRef(load)
  loadRef.current = load
  const revisionRef = useRef(revision)
  revisionRef.current = revision
  const seen = useRef(revision)
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null)

  // Shown: read now. Hidden or gone: drop a pending read (showing reads).
  useEffect(() => {
    if (!active) return
    seen.current = revisionRef.current
    loadRef.current()
    return () => {
      if (timer.current !== null) clearTimeout(timer.current)
      timer.current = null
    }
  }, [active])

  useEffect(() => {
    if (!active || revision === seen.current) return
    seen.current = revision
    if (timer.current !== null) return
    timer.current = setTimeout(() => {
      timer.current = null
      loadRef.current()
    }, ms)
  }, [active, revision, ms])
}

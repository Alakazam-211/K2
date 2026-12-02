// Tickets — a fresh list read keeps the row objects that didn't change, so
// the memoised cards of unchanged tickets don't redraw on every read.

import type { FeedbackListRow } from './feedback-api'

function sameValue(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true
  if (Array.isArray(a) && Array.isArray(b)) {
    return a.length === b.length && a.every((v, i) => Object.is(v, b[i]))
  }
  return false
}

/** Same fields, compared one level deep (arrays of plain values by item). */
export function sameTicketRow(a: FeedbackListRow, b: FeedbackListRow): boolean {
  const ka = Object.keys(a) as (keyof FeedbackListRow)[]
  if (ka.length !== Object.keys(b).length) return false
  return ka.every((k) => sameValue(a[k], b[k]))
}

/** `next` with each row that equals its previous self swapped for that
 *  previous object. Returns `prev` itself when nothing changed at all. */
export function keepUnchangedRows(
  prev: FeedbackListRow[] | null,
  next: FeedbackListRow[],
): FeedbackListRow[] {
  if (!prev || prev.length === 0) return next
  const byId = new Map(prev.map((r) => [r.id, r]))
  let allSame = prev.length === next.length
  const out = next.map((row, i) => {
    const old = byId.get(row.id)
    if (old && sameTicketRow(old, row)) {
      if (prev[i] !== old) allSame = false
      return old
    }
    allSame = false
    return row
  })
  return allSame ? prev : out
}

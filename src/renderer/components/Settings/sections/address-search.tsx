// Settings → Email hosting → Addresses: find an address in a long list.
//
// The owner table arrives whole (the list route has no paging), so the search
// filters the loaded rows as you type: case-insensitive, over the text each
// row shows (the full address and the workspace that holds it), keeping the
// list's order. The list follows a deferred copy of the query, so the field
// stays quick on a long list while the rows catch up. The field is the shared SearchField (its × and Escape clear
// it); `/` focuses it like the Heartbeats search, and ⌘F stays the Settings
// search.

import React, { useDeferredValue, useEffect, useMemo, useRef, useState } from 'react'
import { Button, SearchField } from '@/components/ui'
import { SettingsLoadState } from '../controls/SettingControls'
import { escOwnedByDialog } from '../settings-esc'
import type { AddressRow } from './email-api'

/** The rows whose shown text (the address, the holding workspace) contains
 *  the query. Case-insensitive; the query is trimmed; empty keeps every row.
 *  Order is kept. */
export function filterAddresses(rows: readonly AddressRow[], query: string): AddressRow[] {
  const q = query.trim().toLowerCase()
  if (!q) return [...rows]
  return rows.filter((r) => r.address.toLowerCase().includes(q) || (r.holderWorkspace ?? '').toLowerCase().includes(q))
}

/** Rows grouped by domain (the part after @), domains A to Z, rows in order. */
export function groupByDomain(rows: readonly AddressRow[]): [string, AddressRow[]][] {
  const byDomain = new Map<string, AddressRow[]>()
  for (const r of rows) {
    const dom = r.address.split('@')[1] ?? 'Other'
    const list = byDomain.get(dom) ?? []
    list.push(r)
    byDomain.set(dom, list)
  }
  return [...byDomain.entries()].sort(([a], [b]) => a.localeCompare(b))
}

export interface AddressSearch {
  query: string
  setQuery: (q: string) => void
  /** The rows that match, in the list's order. */
  shown: AddressRow[]
  fieldRef: React.MutableRefObject<HTMLInputElement | null>
}

export function useAddressSearch(rows: readonly AddressRow[] | null): AddressSearch {
  const [query, setQuery] = useState('')
  const fieldRef = useRef<HTMLInputElement | null>(null)
  const deferredQuery = useDeferredValue(query)
  const shown = useMemo(() => filterAddresses(rows ?? [], deferredQuery), [rows, deferredQuery])

  // `/` focuses the search while it's on screen, unless someone is typing
  // somewhere or a dialog is open on top.
  useEffect(() => {
    const onKey = (e: KeyboardEvent): void => {
      if (e.key !== '/' || e.metaKey || e.ctrlKey || e.altKey || !fieldRef.current) return
      const t = e.target as HTMLElement | null
      if (t && (t.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName))) return
      if (escOwnedByDialog(e)) return
      e.preventDefault()
      fieldRef.current.focus()
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [])

  return { query, setQuery, shown, fieldRef }
}

export function AddressSearchField({ search }: { search: AddressSearch }): React.JSX.Element {
  return (
    <div>
      <SearchField
        ref={search.fieldRef}
        className="w-60 max-w-full"
        value={search.query}
        onChange={(e) => search.setQuery(e.target.value)}
        placeholder="Search addresses"
        aria-label="Search addresses"
        data-testid="hosting-address-search"
      />
    </div>
  )
}

export function AddressNoMatch({ search }: { search: AddressSearch }): React.JSX.Element {
  const clear = (): void => {
    search.setQuery('')
    search.fieldRef.current?.focus()
  }
  return (
    <SettingsLoadState
      kind="empty"
      title={`No addresses match “${search.query.trim()}”`}
      action={
        <Button variant="quiet" onClick={clear}>
          Clear search
        </Button>
      }
      testId="hosting-address-no-match"
    />
  )
}

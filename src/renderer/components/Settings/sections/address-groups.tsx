// Settings → Email hosting → Addresses: the list body. Live addresses in one
// card per domain; retired ones behind "Show retired (N)", closed by default,
// so a long history doesn't bury the addresses that still get mail. Also the
// set of rows whose access panel is open: a row's panel (and its reads) mount
// only when someone opens it.

import React, { useCallback, useMemo, useState } from 'react'
import { Button } from '@/components/ui'
import { SettingsGroup } from '../controls/SettingControls'
import { groupByDomain } from './address-search'
import type { AddressRow } from './email-api'

export function AddressGroups({
  rows,
  renderRow,
}: {
  /** The rows the search shows, in the list's order. */
  rows: readonly AddressRow[]
  renderRow: (r: AddressRow) => React.ReactNode
}): React.JSX.Element {
  const [showRetired, setShowRetired] = useState(false)
  const live = useMemo(() => groupByDomain(rows.filter((r) => r.status !== 'retired')), [rows])
  const retired = useMemo(() => rows.filter((r) => r.status === 'retired'), [rows])
  return (
    <>
      {live.map(([dom, list]) => (
        <SettingsGroup key={dom} title={dom} card testId="hosting-address-group">
          {list.map(renderRow)}
        </SettingsGroup>
      ))}
      {retired.length > 0 ? (
        <div className="space-y-2">
          <Button variant="quiet" aria-expanded={showRetired} onClick={() => setShowRetired((v) => !v)} data-testid="hosting-address-retired-toggle">
            {showRetired ? 'Hide' : 'Show'} retired ({retired.length})
          </Button>
          {showRetired ? (
            <SettingsGroup card testId="hosting-address-retired">
              {retired.map(renderRow)}
            </SettingsGroup>
          ) : null}
        </div>
      ) : null}
    </>
  )
}

/** Which rows are open: `isOpen(id)` and `toggle(id)`. */
export function useOpenRows(): { isOpen: (id: string) => boolean; toggle: (id: string) => void } {
  const [open, setOpen] = useState<ReadonlySet<string>>(() => new Set())
  const toggle = useCallback((id: string) => {
    setOpen((cur) => {
      const next = new Set(cur)
      if (next.has(id)) next.delete(id)
      else next.add(id)
      return next
    })
  }, [])
  const isOpen = useCallback((id: string) => open.has(id), [open])
  return { isOpen, toggle }
}

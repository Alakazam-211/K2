// @vitest-environment jsdom
//
// The address list follows a deferred copy of the query: while a new query is
// pending, the field shows it at once and the rows still show the old one.
// useDeferredValue is held at the old value here to stand for "pending".

import { describe, it, expect, vi } from 'vitest'
import { act, renderHook } from '@testing-library/react'
import type { AddressRow } from './email-api'

const held = vi.hoisted(() => ({ value: undefined as unknown }))

vi.mock('react', async (orig) => {
  const real = await orig<typeof import('react')>()
  return {
    ...real,
    useDeferredValue: <T,>(v: T): T => (held.value === undefined ? v : (held.value as T)),
  }
})

import { useAddressSearch } from './address-search'

const row = (id: string, address: string): AddressRow => ({ id, address, status: 'active', createdAt: 0, retiredAt: null, holderProjectId: 'p', holderWorkspace: 'ops' })
const ROWS = [row('1', 'alpha@example.com'), row('2', 'delta@example.com')]

describe('useAddressSearch', () => {
  it('filters on the deferred query, not the typed one', () => {
    const { result } = renderHook(() => useAddressSearch(ROWS))
    held.value = ''
    act(() => result.current.setQuery('delta'))
    expect(result.current.query).toBe('delta')
    expect(result.current.shown.map((r) => r.id)).toEqual(['1', '2'])
    held.value = 'delta'
    act(() => result.current.setQuery('delta '))
    expect(result.current.shown.map((r) => r.id)).toEqual(['2'])
  })
})

// @vitest-environment jsdom
//
// Settings → Email hosting → Addresses: the search over the loaded list. The
// helper matches what a row shows (address, holding workspace), ignoring case
// and outer spaces, and keeps the order; the tab shows the field only when
// there are addresses, filters as you type, says when nothing matches and
// clears back to every row. The mail API is mocked; nothing reaches a daemon.

import { describe, it, expect, beforeEach, vi, afterEach } from 'vitest'
import { render, screen, fireEvent, cleanup, within } from '@testing-library/react'
import type { AddressRow } from './email-api'

const h = vi.hoisted(() => ({
  fetchAllAddresses: vi.fn(),
}))

vi.mock('./email-api', async (orig) => ({
  ...(await orig<typeof import('./email-api')>()),
  fetchMailStatus: () =>
    Promise.resolve({
      ok: true, consistent: true, supported: true, state: 'running', version: '0.16.25', pinnedVersion: '0.16.25',
      hostname: 'mail.example.com', portPlan: 'tls-alpn', enableProgress: null, lastError: null, health: null,
    }),
  fetchDomains: () => Promise.resolve([]),
  fetchApprovals: () => Promise.resolve([]),
  fetchInboxes: () => Promise.resolve([]),
  fetchAllAddresses: (...a: unknown[]) => h.fetchAllAddresses(...a),
  onWindowServerMailChanged: () => () => {},
}))

import { EmailHostingSection } from './EmailHostingSection'
import { filterAddresses } from './address-search'

function row(id: string, address: string, holderWorkspace: string | null): AddressRow {
  return { id, address, status: 'active', createdAt: 1751510000, retiredAt: null, holderProjectId: `ws-${id}`, holderWorkspace }
}

// List order on purpose: zulu-alpha comes before alpha, so a sort would show.
const ROWS: AddressRow[] = [
  row('1', 'zulu-alpha@example.com', 'ops'),
  row('2', 'alpha@example.com', 'bravo'),
  row('3', 'bravo@example.net', 'charlie'),
  row('4', 'delta@example.com', 'Alpha Desk'),
]

const ids = (rs: AddressRow[]): string[] => rs.map((r) => r.id)

describe('filterAddresses', () => {
  it('matches the local part', () => {
    expect(ids(filterAddresses(ROWS, 'delta'))).toEqual(['4'])
  })
  it('matches the domain', () => {
    expect(ids(filterAddresses(ROWS, 'example.net'))).toEqual(['3'])
  })
  it('matches the workspace that holds the address', () => {
    expect(ids(filterAddresses(ROWS, 'ops'))).toEqual(['1'])
    expect(ids(filterAddresses(ROWS, 'charlie'))).toEqual(['3'])
  })
  it('ignores case and keeps the list order', () => {
    expect(ids(filterAddresses(ROWS, 'ALPHA'))).toEqual(['1', '2', '4'])
  })
  it('trims the query', () => {
    expect(ids(filterAddresses(ROWS, '  delta  '))).toEqual(['4'])
  })
  it('keeps every row in the original order for an empty or blank query', () => {
    expect(ids(filterAddresses(ROWS, ''))).toEqual(['1', '2', '3', '4'])
    expect(ids(filterAddresses(ROWS, '   '))).toEqual(['1', '2', '3', '4'])
  })
  it('skips a removed workspace without failing', () => {
    expect(ids(filterAddresses([row('9', 'echo@example.com', null)], 'removed'))).toEqual([])
  })
})

async function openAddresses(): Promise<void> {
  render(<EmailHostingSection />)
  await screen.findByText('Running')
  fireEvent.click(screen.getByRole('tab', { name: 'Addresses' }))
}

const shownAddresses = (): string[] => screen.queryAllByTestId('hosting-address-row').map((el) => el.getAttribute('data-address') ?? '')

beforeEach(() => {
  h.fetchAllAddresses.mockReset()
})
afterEach(cleanup)

describe('Addresses tab search', () => {
  it('filters the rows as you type and keeps their order', async () => {
    h.fetchAllAddresses.mockResolvedValue(ROWS)
    await openAddresses()
    const field = await screen.findByRole('searchbox', { name: 'Search addresses' })
    expect(field.getAttribute('placeholder')).toBe('Search addresses')
    expect(shownAddresses()).toEqual(['zulu-alpha@example.com', 'alpha@example.com', 'delta@example.com', 'bravo@example.net'])
    fireEvent.change(field, { target: { value: 'Alpha' } })
    expect(shownAddresses()).toEqual(['zulu-alpha@example.com', 'alpha@example.com', 'delta@example.com'])
    expect(screen.queryByText('example.net')).toBeNull()
  })

  it('says when nothing matches, and Clear search brings every row back and refocuses the field', async () => {
    h.fetchAllAddresses.mockResolvedValue(ROWS)
    await openAddresses()
    const field = await screen.findByRole('searchbox', { name: 'Search addresses' })
    fireEvent.change(field, { target: { value: '  nobody ' } })
    expect(shownAddresses()).toEqual([])
    const none = screen.getByTestId('hosting-address-no-match')
    expect(none.textContent).toContain('No addresses match “nobody”')
    expect(screen.queryByText('No addresses yet')).toBeNull()
    field.blur()
    fireEvent.click(within(none).getByRole('button', { name: 'Clear search' }))
    expect((field as HTMLInputElement).value).toBe('')
    expect(shownAddresses()).toHaveLength(4)
    expect(screen.queryByTestId('hosting-address-no-match')).toBeNull()
    expect(document.activeElement).toBe(field)
  })

  it('Escape in the field clears the text', async () => {
    h.fetchAllAddresses.mockResolvedValue(ROWS)
    await openAddresses()
    const field = await screen.findByRole('searchbox', { name: 'Search addresses' })
    fireEvent.change(field, { target: { value: 'delta' } })
    expect(shownAddresses()).toEqual(['delta@example.com'])
    fireEvent.keyDown(field, { key: 'Escape' })
    expect((field as HTMLInputElement).value).toBe('')
    expect(shownAddresses()).toHaveLength(4)
  })

  it('/ focuses the field when no one is typing', async () => {
    h.fetchAllAddresses.mockResolvedValue(ROWS)
    await openAddresses()
    const field = await screen.findByRole('searchbox', { name: 'Search addresses' })
    expect(document.activeElement).not.toBe(field)
    fireEvent.keyDown(document.body, { key: '/' })
    expect(document.activeElement).toBe(field)
  })

  it('hides the field while the list loads', async () => {
    h.fetchAllAddresses.mockReturnValue(new Promise(() => {}))
    await openAddresses()
    expect(await screen.findByText('Loading addresses…')).toBeTruthy()
    expect(screen.queryByRole('searchbox', { name: 'Search addresses' })).toBeNull()
  })

  it('hides the field when there are no addresses yet', async () => {
    h.fetchAllAddresses.mockResolvedValue([])
    await openAddresses()
    expect(await screen.findByText('No addresses yet')).toBeTruthy()
    expect(screen.queryByRole('searchbox', { name: 'Search addresses' })).toBeNull()
  })
})

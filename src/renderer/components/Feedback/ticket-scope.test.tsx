// @vitest-environment jsdom
// "You" on a Home ticket from another server is that server's names for
// your login there (its whoami), never the window's (Kessel Steward S3);
// drafts are kept per server and ticket.

import { describe, it, expect, vi, afterEach } from 'vitest'
import { cleanup, renderHook, waitFor } from '@testing-library/react'
import React from 'react'

const h = vi.hoisted(() => ({ whoami: vi.fn() }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => {}), listen: vi.fn(async () => () => {}) }))
vi.mock('./useTicketMe', () => ({ fetchTicketWhoami: h.whoami }))
vi.mock('@/components/Settings/sections/useNotifyPrefs', () => ({
  // The window's rule: here, `owner` and `rosita` are you.
  useIsYouAuthor: () => (a: string) => a === 'owner' || a === 'rosita',
}))

import { TicketScopeProvider, useTicketDraftKey, useTicketIsElsewhere, useTicketIsYou } from './ticket-scope'
import type { ServerScope } from '@/kessel/server-scope'

const B = { id: 'host:b.k2.dev', hostKey: 'b.k2.dev', isRemote: true, isWindowHost: () => false } as unknown as ServerScope
/** The window's own server, pinned as a Home scope. */
const OWN = { id: 'host:local', hostKey: 'local', isRemote: false, isWindowHost: () => true } as unknown as ServerScope

afterEach(() => {
  cleanup()
  h.whoami.mockReset()
})

function wrapper({ children }: { children: React.ReactNode }): React.JSX.Element {
  return <TicketScopeProvider scope={B}>{children}</TicketScopeProvider>
}

describe('useTicketIsYou', () => {
  it('on the window’s server: today’s rule', () => {
    const { result } = renderHook(() => useTicketIsYou())
    expect(result.current('rosita')).toBe(true)
    expect(h.whoami).not.toHaveBeenCalled()
  })

  it('on another server: that server’s names for your login there, not the window’s', async () => {
    h.whoami.mockResolvedValue({ owner: false, username: 'zoe', ticketMe: ['zoe'] })
    const { result } = renderHook(() => ({ isYou: useTicketIsYou(), draft: useTicketDraftKey('t1') }), { wrapper })
    expect(result.current.isYou('zoe')).toBe(false)
    await waitFor(() => expect(result.current.isYou(' Zoe ')).toBe(true))
    expect(result.current.isYou('rosita')).toBe(false)
    expect(result.current.isYou('owner')).toBe(false)
    expect(h.whoami).toHaveBeenCalledWith(B)
    expect(result.current.draft).toBe('b.k2.dev|t1')
  })

  it('a failed whoami there: no one is you', async () => {
    h.whoami.mockRejectedValue(new Error('down'))
    const { result } = renderHook(() => useTicketIsYou(), { wrapper })
    await waitFor(() => expect(h.whoami).toHaveBeenCalled())
    expect(result.current('rosita')).toBe(false)
  })
})

describe('useTicketIsElsewhere (Kessel Steward N2)', () => {
  it('the window’s own server, pinned: not elsewhere (Thread, Open in window and the terminal stay)', () => {
    const own = ({ children }: { children: React.ReactNode }): React.JSX.Element => (
      <TicketScopeProvider scope={OWN}>{children}</TicketScopeProvider>
    )
    expect(renderHook(() => useTicketIsElsewhere(), { wrapper: own }).result.current).toBe(false)
  })

  it('another server: elsewhere', () => {
    expect(renderHook(() => useTicketIsElsewhere(), { wrapper }).result.current).toBe(true)
  })

  it('no provider: the window’s own view', () => {
    expect(renderHook(() => useTicketIsElsewhere()).result.current).toBe(false)
  })
})

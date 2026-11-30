// @vitest-environment jsdom
//
// The confirm sheet for turning an agent's switches on (0.46.20): mounted,
// it is the host daemonCliPost asks; it shows the server's own confirm step
// for exactly the ask's binding and answers its token, or null on cancel;
// unmounted, it is gone.

import { afterEach, describe, expect, it, vi } from 'vitest'
import type { ReactNode } from 'react'

vi.mock('@/components/Settings/sections/DataSourceConfirm', () => ({
  ConfirmStep: (p: { action: string; secretId: string; onToken: (t: string) => void; onCancel: () => void }): ReactNode => (
    <div data-testid="mock-confirm" data-action={p.action} data-secret={p.secretId}>
      <button type="button" data-testid="mock-confirm-ok" onClick={() => p.onToken('tok_1')}>
        ok
      </button>
      <button type="button" data-testid="mock-confirm-cancel" onClick={() => p.onCancel()}>
        cancel
      </button>
    </div>
  ),
}))

import { act } from 'react'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { PresenceConfirmHost } from './PresenceConfirmHost'
import { presenceHost } from '@/lib/presence-confirm'
import { primaryScope } from '@/kessel/server-scope'

const ASK = { action: 'agent-access-on', secretId: 'ws1:batch:agents_hire,compute' }

afterEach(() => cleanup())

describe('PresenceConfirmHost', () => {
  it('shows the confirm for exactly the ask and answers its token', async () => {
    render(<PresenceConfirmHost />)
    const host = presenceHost()
    expect(host).not.toBeNull()
    let answer: Promise<string | null> = Promise.resolve(null)
    act(() => {
      answer = host!(primaryScope(), ASK)
    })
    await waitFor(() => expect(screen.getByTestId('presence-confirm-sheet')).toBeTruthy())
    const step = screen.getByTestId('mock-confirm')
    expect([step.getAttribute('data-action'), step.getAttribute('data-secret')]).toEqual(['agent-access-on', ASK.secretId])
    fireEvent.click(screen.getByTestId('mock-confirm-ok'))
    expect(await answer).toBe('tok_1')
    expect(screen.queryByTestId('presence-confirm-sheet')).toBeNull()
  })

  it('cancel answers null, and an unmounted host is gone', async () => {
    const { unmount } = render(<PresenceConfirmHost />)
    let answer: Promise<string | null> = Promise.resolve('x')
    act(() => {
      answer = presenceHost()!(primaryScope(), ASK)
    })
    await waitFor(() => expect(screen.getByTestId('mock-confirm-cancel')).toBeTruthy())
    fireEvent.click(screen.getByTestId('mock-confirm-cancel'))
    expect(await answer).toBeNull()
    unmount()
    expect(presenceHost()).toBeNull()
  })
})

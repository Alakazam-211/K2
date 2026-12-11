// @vitest-environment jsdom
// The Garden's permission sheet draws the card as the desktop Thread does:
// the Admin tag while the server has two kinds of card, Dismiss for a
// person who may answer, and an expiry line that moves with the clock.
// Fixtures are made up (lab.k2.dev, alice).

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'

vi.mock('@/lib/daemon-cli', () => ({ daemonCliPost: vi.fn(), daemonCliGet: vi.fn() }))
vi.mock('@/lib/thread-viewer', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  useThreadViewer: () => null,
}))
vi.mock('@/components/Settings/sections/postal-api', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  fetchPostalFriends: vi.fn(async () => ({ ok: true, state: 'on', handle: null, friends: [] })),
}))

import { ZenPermissionSheet } from './ZenPermissionSheet'
import { threadItemsFromSnapshot, type OverlayThreadItem } from '@/components/SessionView/overlayThread'
import { permissionDoc } from '@/components/SessionView/permissionCard.fixtures'
import { fakeScope } from '@/test-utils/fake-scope'

const EXPIRES = 1761319200

function itemOf(doc: Record<string, unknown>): OverlayThreadItem {
  const snap = threadItemsFromSnapshot({ conversation_id: 'c', items: [{ collection: 'thread', seq: 1, id: doc.id, doc }] })
  const it = snap.items[0]
  if (!it) throw new Error('no item')
  return it
}

beforeEach(() => {
  vi.useFakeTimers()
  vi.setSystemTime((EXPIRES - 30 * 60) * 1000)
})
afterEach(() => {
  cleanup()
  vi.useRealTimers()
})

function draw(dismiss = vi.fn(async () => {})): { dismiss: typeof dismiss } {
  const item = itemOf(permissionDoc({}))
  const scope = fakeScope('lab.k2.dev')
  render(
    <ZenPermissionSheet
      ask={{ address: 'sales', cardId: item.id }}
      onDone={() => {}}
      target={() => ({ item, scope, threadAddr: 'sales@lab.k2.dev' })}
      onChange={() => () => undefined}
      dismiss={dismiss}
    />,
  )
  return { dismiss }
}

describe('guard: the Garden permission sheet matches the Thread', () => {
  it('guard: the Admin tag shows while the server has two kinds of card', () => {
    draw()
    expect(screen.getByTestId('permission-admin-tag').textContent).toBe('Admin')
  })

  it('guard: Dismiss is there and dismisses the card on its Thread', async () => {
    const { dismiss } = draw()
    fireEvent.click(screen.getByTestId('thread-card-dismiss'))
    fireEvent.click(screen.getByTestId('thread-card-dismiss-confirm'))
    await act(async () => {})
    expect(dismiss).toHaveBeenCalledTimes(1)
    expect(dismiss.mock.calls[0].slice(0, 2)).toEqual(['sales', item0Id()])
  })

  it('guard: the expiry line moves as time passes', () => {
    draw()
    expect(screen.getByTestId('permission-expiry').textContent).toBe('expires in 30 minutes')
    act(() => {
      vi.advanceTimersByTime(10 * 60 * 1000)
    })
    expect(screen.getByTestId('permission-expiry').textContent).toBe('expires in 20 minutes')
  })
})

function item0Id(): string {
  return String(permissionDoc({}).id)
}

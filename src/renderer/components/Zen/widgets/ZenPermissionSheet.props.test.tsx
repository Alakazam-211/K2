// @vitest-environment jsdom
// The Garden's permission sheet hands the card the same props the Thread
// does: who answered it (in the viewer's words), the Admin tag, Dismiss and
// a ticking clock. The card itself is stubbed to read them.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render } from '@testing-library/react'

const seen = vi.hoisted(() => ({ props: [] as Array<Record<string, unknown>> }))
vi.mock('@/components/SessionView/ChoiceCard', () => ({
  ChoiceCard: (p: Record<string, unknown>) => {
    seen.props.push(p)
    return null
  },
}))
vi.mock('@/lib/daemon-cli', () => ({ daemonCliPost: vi.fn(), daemonCliGet: vi.fn() }))
vi.mock('@/lib/thread-viewer', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  useThreadViewer: () => null,
}))

import { ZenPermissionSheet } from './ZenPermissionSheet'
import { threadItemsFromSnapshot } from '@/components/SessionView/overlayThread'
import { permissionDoc } from '@/components/SessionView/permissionCard.fixtures'
import { fakeScope } from '@/test-utils/fake-scope'

afterEach(() => {
  cleanup()
  seen.props.length = 0
})

describe('guard: the Garden permission sheet passes the Thread’s props', () => {
  it('guard: answeredBy, adminTag, onDismiss and nowSec reach the card', () => {
    const doc = permissionDoc({
      choice: { status: 'answered', answer: 'Allow', answeredBy: { kind: 'user', login: 'alice' }, answeredAt: 1761061200 },
    })
    const item = threadItemsFromSnapshot({ conversation_id: 'c', items: [{ collection: 'thread', seq: 1, id: doc.id, doc }] }).items[0]
    if (!item) throw new Error('no item')
    render(
      <ZenPermissionSheet
        ask={{ address: 'sales', cardId: item.id }}
        onDone={() => {}}
        target={() => ({ item, scope: fakeScope('lab.k2.dev'), threadAddr: 'sales@lab.k2.dev' })}
        onChange={() => () => undefined}
        dismiss={async () => {}}
      />,
    )
    const p = seen.props.at(-1)
    expect(p).toBeTruthy()
    expect(p?.answeredBy).toBe('alice')
    expect(p?.adminTag).toBe(true)
    expect(typeof p?.onDismiss).toBe('function')
    expect(typeof p?.nowSec).toBe('number')
  })
})

// After a hire (0.46.20): the app sends the hire's one turn-on request (one
// confirm, through daemonCliPost) to exactly /cli/agent-access/set, and says
// what stayed off.

import { beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({ daemonCliPost: vi.fn() }))

vi.mock('@/lib/daemon-cli', async () => {
  const { primaryOnly } = await import('@/test-utils/scope')
  return { daemonCliPost: primaryOnly((...a: unknown[]) => h.daemonCliPost(...a)) }
})

import { primaryScope } from '@/kessel/server-scope'
import { turnOnAfterHire, type HireTurnOn } from '@/lib/hire-turn-on'

const REQ: HireTurnOn['turnOnRequest'] = { route: '/cli/agent-access/set', body: { workspace: 'ops', toggles: ['agents_hire', 'app_core:db'], value: true } }

function notifier(): { notify: (m: string, t: string) => void; said: Array<[string, string]> } {
  const said: Array<[string, string]> = []
  return { notify: (m, t) => said.push([m, t]), said }
}

describe('turnOnAfterHire', () => {
  beforeEach(() => {
    h.daemonCliPost.mockReset()
  })

  it('nothing left off: sends nothing, says nothing', async () => {
    const n = notifier()
    expect(await turnOnAfterHire(primaryScope(), {}, n.notify)).toBe('none')
    expect(h.daemonCliPost).not.toHaveBeenCalled()
    expect(n.said).toEqual([])
  })

  it('sends exactly the listed switches, once, and says nothing when all went on', async () => {
    h.daemonCliPost.mockResolvedValue({ ok: true, results: [{ toggle: 'agents_hire', ok: true }, { toggle: 'app_core:db', ok: true }] })
    const n = notifier()
    expect(await turnOnAfterHire(primaryScope(), { notice: 'off', turnOnRequest: REQ }, n.notify)).toBe('on')
    expect(h.daemonCliPost.mock.calls).toEqual([['agent-access/set', { workspace: 'ops', toggles: ['agents_hire', 'app_core:db'], value: true }]])
    expect(n.said).toEqual([])
  })

  it('a route other than agent-access/set is never sent; the notice is shown', async () => {
    const n = notifier()
    const other = { route: '/cli/somewhere-else', body: REQ!.body }
    expect(await turnOnAfterHire(primaryScope(), { notice: 'These switches are off: X.', turnOnRequest: other }, n.notify)).toBe('left')
    expect(h.daemonCliPost).not.toHaveBeenCalled()
    expect(n.said).toEqual([['These switches are off: X.', 'info']])
  })

  it('cancelled or refused: the notice stays, as a warning', async () => {
    h.daemonCliPost.mockImplementation(async () => {
      throw new Error('needs a confirm')
    })
    const n = notifier()
    expect(await turnOnAfterHire(primaryScope(), { notice: 'These switches are off: X.', turnOnRequest: REQ }, n.notify)).toBe('left')
    expect(n.said).toEqual([['These switches are off: X.', 'warning']])
  })

  it('names the switches that stayed off, and the desktop-only ones apart', async () => {
    h.daemonCliPost.mockResolvedValue({
      ok: false,
      results: [
        { toggle: 'agents_hire', setting: 'Let this agent hire agents', ok: true },
        { toggle: 'app_core:db', setting: 'What its Apps may use: Database', ok: false },
      ],
    })
    const n = notifier()
    const made: HireTurnOn = {
      turnOnRequest: REQ,
      turnOn: [{ toggle: 'vault_manage', setting: 'Let this agent manage server-wide secrets', desktopOnly: true }],
    }
    expect(await turnOnAfterHire(primaryScope(), made, n.notify)).toBe('partly')
    expect(n.said).toEqual([
      [
        'These switches stayed off: What its Apps may use: Database. Turn them on in Settings → Agents → ops → Permissions. Turn each of these on by itself at the desktop: Let this agent manage server-wide secrets.',
        'warning',
      ],
    ])
  })
})

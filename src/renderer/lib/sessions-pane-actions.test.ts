// The Sessions pane's row menu: what each kind of row offers, and Stop.

import { describe, expect, it, vi } from 'vitest'
import { runSessionMenuChoice, sessionRowMenuItems, stopSession, type SessionMenuDeps } from './sessions-pane-actions'
import type { SessionItem } from './sessions-model'

function item(over: Partial<SessionItem>): SessionItem {
  return {
    agentName: 'tab-pg1', kind: 'sidecar', role: 'sidecar', name: 'reviewer', address: 'website/reviewer', handle: 'reviewer',
    state: 'idle', stateText: 'Idle 3m', age: null, detail: 'Claude', line3: null, unread: 0, unreadMuted: false, unseen: null,
    cli: 'claude', model: null, paneGroupId: 'pg1', conversationId: 'c1', sessionId: 's1', ...over,
  }
}

const PRIMARY = item({ agentName: 'p-website', kind: 'primary', role: 'main', name: 'Primary', address: 'website', handle: null, paneGroupId: null })
const SIDECAR = item({})
const CHAT = item({ agentName: 'tab-pg2', role: 'chat', name: 'codex', handle: null, address: null, paneGroupId: 'pg2' })
const BEAT = item({ agentName: 'p-website:hb:nightly', kind: 'other', role: 'heartbeat', name: 'hb:nightly', handle: 'hb:nightly', address: null, paneGroupId: null })
const ENDED = item({ state: 'ended', stateText: 'Ended' })

const ids = (xs: { id: string; type?: string }[]): string[] => xs.map((x) => (x.type === 'separator' ? '—' : x.id))

function deps(over: Partial<SessionMenuDeps> = {}): SessionMenuDeps & { calls: string[] } {
  const calls: string[] = []
  return {
    calls,
    confirm: vi.fn(async () => true),
    stopSidecar: vi.fn(async (name: string) => void calls.push(`stop:${name}`)),
    closeTab: vi.fn((agentName: string) => {
      calls.push(`close:${agentName}`)
      return true
    }),
    copy: vi.fn(async (text: string) => void calls.push(`copy:${text}`)),
    refresh: vi.fn((agentName: string) => {
      calls.push(`refresh:${agentName}`)
      return true
    }),
    setAsTab: vi.fn((agentName: string, on: boolean) => void calls.push(`asTab:${agentName}:${on}`)),
    openHeartbeats: vi.fn(() => void calls.push('heartbeats')),
    removeEnded: vi.fn((agentName: string) => void calls.push(`remove:${agentName}`)),
    error: vi.fn((m: string) => void calls.push(`error:${m}`)),
    ...over,
  }
}

describe('the row menu', () => {
  it('guard: row menu items per kind (Primary: Copy address only)', () => {
    expect(ids(sessionRowMenuItems(PRIMARY, { poppedOut: false }))).toEqual(['copy'])
    expect(ids(sessionRowMenuItems(SIDECAR, { poppedOut: false }))).toEqual(['as-tab', 'refresh', 'copy', '—', 'stop'])
    expect(ids(sessionRowMenuItems(SIDECAR, { poppedOut: true }))).toEqual(['in-sessions', 'refresh', 'copy', '—', 'stop'])
    // No address: no Copy address.
    expect(ids(sessionRowMenuItems(CHAT, { poppedOut: false }))).toEqual(['as-tab', 'refresh', '—', 'stop'])
    expect(ids(sessionRowMenuItems(BEAT, { poppedOut: false }))).toEqual(['heartbeats'])
    expect(ids(sessionRowMenuItems(ENDED, { poppedOut: false }))).toEqual(['copy', '—', 'remove'])
    const labels = sessionRowMenuItems(SIDECAR, { poppedOut: false }).map((x) => x.label)
    expect(labels).toEqual(['Open as a tab', 'Refresh', 'Copy address', '', 'Stop session…'])
    expect(sessionRowMenuItems(SIDECAR, { poppedOut: false }).find((x) => x.id === 'stop')?.danger).toBe(true)
  })

  it('guard: Stop asks first and posts sidecar/stop with the handle', async () => {
    const d = deps()
    await stopSession(SIDECAR, d)
    expect(d.confirm).toHaveBeenCalledTimes(1)
    const opts = (d.confirm as ReturnType<typeof vi.fn>).mock.calls[0][0]
    expect(opts).toMatchObject({ destructive: true, confirmLabel: 'Stop session' })
    expect(String(opts.title)).toContain('reviewer')
    expect(d.calls).toEqual(['stop:reviewer'])

    // Cancelled: nothing stops.
    const no = deps({ confirm: vi.fn(async () => false) })
    await stopSession(SIDECAR, no)
    expect(no.calls).toEqual([])
  })

  it('guard: a chat row with no handle stops through its tab', async () => {
    const d = deps()
    await stopSession(CHAT, d)
    expect(d.calls).toEqual(['close:tab-pg2'])
  })

  it('guard: a failed stop says why', async () => {
    const d = deps({ stopSidecar: vi.fn(async () => { throw new Error('no such sidecar') }) })
    await stopSession(SIDECAR, d)
    expect(d.calls).toEqual(['error:no such sidecar'])
  })

  it('the other choices go where they say', async () => {
    const d = deps()
    await runSessionMenuChoice('copy', SIDECAR, d)
    await runSessionMenuChoice('as-tab', SIDECAR, d)
    await runSessionMenuChoice('in-sessions', SIDECAR, d)
    await runSessionMenuChoice('refresh', SIDECAR, d)
    await runSessionMenuChoice('heartbeats', BEAT, d)
    await runSessionMenuChoice('remove', ENDED, d)
    await runSessionMenuChoice(null, SIDECAR, d)
    expect(d.calls).toEqual([
      'copy:website/reviewer',
      'asTab:tab-pg1:true',
      'asTab:tab-pg1:false',
      'refresh:tab-pg1',
      'heartbeats',
      'remove:tab-pg1',
    ])
  })
})

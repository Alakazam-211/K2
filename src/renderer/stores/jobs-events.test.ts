// Jobs (prd-heartbeat-when-v1 §4.5) — APP-LEVEL `jobs_changed` dispatch
// through the REAL session-events module, against a fake WebSocket at the
// transport boundary (the publish_services_changed test's harness):
//   - onJobsChanged fires with the workspace it is about
//   - an empty path and id (pause or resume all) come through as empty
//   - unsubscribe deregisters; another kind does not leak in

import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'

vi.mock('@/kessel/daemon-ws', () => ({
  getDaemonWs: vi.fn(async () => ({ port: 9999, token: 'tok', host: '127.0.0.1' })),
  daemonHttpBase: vi.fn(() => 'http://127.0.0.1:9999'),
  daemonWsBase: vi.fn(() => 'ws://127.0.0.1:9999'),
  invalidateDaemonWs: vi.fn(),
  prewarmDaemonWs: vi.fn(),
}))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async () => []),
  daemonCliPost: vi.fn(async () => ({})),
}))
vi.mock('@/lib/server-capabilities', () => ({
  serverSupports: vi.fn(() => false),
  FEATURES: {},
}))

class FakeWebSocket {
  static instances: FakeWebSocket[] = []
  url: string
  onopen: (() => void) | null = null
  onmessage: ((ev: { data: unknown }) => void) | null = null
  onerror: (() => void) | null = null
  onclose: ((ev: { code: number; reason?: string }) => void) | null = null
  constructor(url: string) {
    this.url = url
    FakeWebSocket.instances.push(this)
  }
  close(): void {
    // No onclose echo — the unsubscribe path must not depend on it.
  }
}
vi.stubGlobal('WebSocket', FakeWebSocket)

import {
  subscribeToActiveState,
  onJobsChanged,
  type JobsChangedEvent,
  type UnsubscribeFn,
} from './session-events'

import { primaryScope } from '@/kessel/server-scope'
async function openAppSocket(): Promise<{ ws: FakeWebSocket; unsub: UnsubscribeFn }> {
  const unsub = subscribeToActiveState(primaryScope())
  await vi.waitFor(() => {
    expect(FakeWebSocket.instances.length).toBeGreaterThan(0)
  })
  const ws = FakeWebSocket.instances[FakeWebSocket.instances.length - 1]
  ws.onopen?.()
  return { ws, unsub }
}

function pushFrame(ws: FakeWebSocket, frame: unknown): void {
  ws.onmessage?.({ data: JSON.stringify(frame) })
}

const cleanups: UnsubscribeFn[] = []

beforeEach(() => {
  FakeWebSocket.instances = []
})

afterEach(() => {
  while (cleanups.length > 0) cleanups.pop()!()
})

describe('onJobsChanged (app-level jobs_changed dispatch)', () => {
  it('fires with the workspace, empty for every workspace, and stops after unsubscribe', async () => {
    const { ws, unsub } = await openAppSocket()
    cleanups.push(unsub)
    const seen: JobsChangedEvent[] = []
    const off = onJobsChanged(primaryScope(), (e) => seen.push(e))

    pushFrame(ws, { kind: 'jobs_changed', workspacePath: '/work/web-app', projectId: 'p-web' })
    pushFrame(ws, { kind: 'jobs_changed', workspacePath: '', projectId: '' })
    pushFrame(ws, { kind: 'publish_services_changed', projectId: 'p-web' })
    expect(seen).toEqual([
      { kind: 'jobs_changed', workspacePath: '/work/web-app', projectId: 'p-web' },
      { kind: 'jobs_changed', workspacePath: '', projectId: '' },
    ])

    off()
    pushFrame(ws, { kind: 'jobs_changed', workspacePath: '/work/web-app', projectId: 'p-web' })
    expect(seen.length).toBe(2)
  })
})

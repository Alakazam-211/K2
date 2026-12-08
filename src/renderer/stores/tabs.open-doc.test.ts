// 0.47.2 `k5 doc open --for` in the tabs store, fail loud: the daemon's
// person-scoped `open_doc` opens `${workspace}/${rel}` as a file tab in the
// background (the active tab never changes, nothing is focused), with the
// short toast `openFileInBackground` shows; an event missing its workspace
// or path opens nothing.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))

type DocEvt = { kind: 'open_doc'; projectId: string; workspace: string; rel: string; by: string; byName?: string; focus: false }
const bus = vi.hoisted(() => ({ handlers: new Map<string, Set<(e: DocEvt) => void>>() }))
vi.mock('@/stores/session-events', async () => {
  const actual = await vi.importActual<typeof import('@/stores/session-events')>('@/stores/session-events')
  return {
    ...actual,
    onOpenDoc: (scope: { id: string }, fn: (e: DocEvt) => void) => {
      const set = bus.handlers.get(scope.id) ?? new Set()
      set.add(fn)
      bus.handlers.set(scope.id, set)
      return () => set.delete(fn)
    },
  }
})

import { __resetServerScopesForTests, primaryScope } from '@/kessel/server-scope'
import { useToastStore } from '@/stores/toast'
import { initOpenDocTabs, registerActiveProjectIdGetter, registerProjectsPathIndex, useTabsStore, type Tab } from './tabs'

function fire(e: Partial<DocEvt>): void {
  const full = { kind: 'open_doc', projectId: 'p1', workspace: '/srv/alpha', rel: 'plans/house.dxf', by: 'agent:p1', byName: 'alpha', focus: false, ...e } as DocEvt
  for (const fn of bus.handlers.get(primaryScope().id) ?? []) fn(full)
}

function filePaths(tabs: Tab[] = useTabsStore.getState().tabs): string[] {
  return tabs.flatMap((t) =>
    Array.from(t.paneGroups.values()).flatMap((pg) =>
      pg.items.filter((i) => i.type === 'file-viewer').map((i) => (i.data as { filePath: string }).filePath),
    ),
  )
}

async function settle(): Promise<void> {
  // The handler loads `openFileInBackground` lazily, then opens.
  await vi.waitFor(() => {
    if (useToastStore.getState().toasts.length === 0) throw new Error('no toast yet')
  })
}

beforeEach(() => {
  bus.handlers.clear()
  __resetServerScopesForTests()
  useToastStore.setState({ toasts: [] })
  useTabsStore.setState({ tabs: [], activeTabId: null, splitCount: 1, extraGroups: [], activeGroupIndex: 0, activeWorkspaceKey: null })
  registerProjectsPathIndex(() => [{ id: 'p1', path: '/srv/alpha', primaryWorkspaceId: 'w1' }])
  registerActiveProjectIdGetter(() => 'p1')
})

afterEach(() => {
  registerProjectsPathIndex(() => [])
  registerActiveProjectIdGetter(() => null)
  __resetServerScopesForTests()
})

describe('open_doc (k5 doc open --for)', () => {
  it('opens the doc as a background tab: the active tab stays, a toast says so', async () => {
    useTabsStore.getState().addTab('/srv/alpha')
    const shown = useTabsStore.getState().activeTabId
    expect(shown).toBeTruthy()
    const off = initOpenDocTabs()
    fire({})
    await settle()
    expect(filePaths()).toEqual(['/srv/alpha/plans/house.dxf'])
    expect(useTabsStore.getState().activeTabId).toBe(shown)
    const toasts = useToastStore.getState().toasts
    expect(toasts).toHaveLength(1)
    expect(toasts[0].message).toContain('house.dxf')
    off()
  })

  it('takes a trailing slash on the root and a leading one on the path', async () => {
    useTabsStore.getState().addTab('/srv/alpha')
    const shown = useTabsStore.getState().activeTabId
    const off = initOpenDocTabs()
    fire({ workspace: '/srv/alpha/', rel: '/notes/a.md' })
    await settle()
    expect(filePaths()).toEqual(['/srv/alpha/notes/a.md'])
    expect(useTabsStore.getState().activeTabId).toBe(shown)
    off()
  })

  it('opens nothing for an event without a workspace or a path', async () => {
    const off = initOpenDocTabs()
    fire({ workspace: '' })
    fire({ rel: '' })
    await new Promise((r) => setTimeout(r, 20))
    expect(filePaths()).toEqual([])
    expect(useToastStore.getState().toasts).toHaveLength(0)
    off()
  })
})

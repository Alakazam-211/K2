// @vitest-environment jsdom
// The Chats drawer's right-click menu is the app's shared menu (as in the
// Files drawer), with the same items in the same order as the hand-built
// one it replaced, and each item runs the same route on the clicked chat
// only. Nothing on it asked for a confirm before, and nothing does now.
import { renderInPrimaryRoom } from '@/test-utils/primary-room'
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { screen, fireEvent, waitFor, cleanup, act } from '@testing-library/react'

const PROJECT = '/work/chat-menu'

const h = vi.hoisted(() => ({
  posts: [] as Array<{ route: string; body: Record<string, unknown> }>,
  gets: [] as Array<{ route: string; body: Record<string, unknown> }>,
  sessions: [] as Array<Record<string, unknown>>,
  pinned: [] as string[],
  copied: [] as string[],
}))

vi.mock('@/lib/daemon-cli', async () => {
  const { primaryOnly } = await import('@/test-utils/scope')
  return {
    daemonCliGet: primaryOnly(vi.fn(async (route: string, body: Record<string, unknown> = {}) => {
      h.gets.push({ route, body })
      if (route === 'chat/list') return h.sessions
      if (route === 'chat/custom-names') return {}
      if (route === 'chat/pinned') return h.pinned
      if (route === 'chat/session-path') return { path: '/home/alice/.claude/projects/x/sess-live.jsonl', project: PROJECT }
      return []
    })),
    daemonCliPost: primaryOnly(vi.fn(async (route: string, body: Record<string, unknown> = {}) => {
      h.posts.push({ route, body })
      if (route === 'chat/release-names') return { released: [] }
      return {}
    })),
    RecoveringError: class RecoveringError extends Error {},
    isHostSwitchedError: () => false,
  }
})

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn(async () => () => {}),
  emit: vi.fn(async () => {}),
}))

import ChatHistory from './ChatHistory'
import { useTabsStore } from '@/stores/tabs'
import { useHeartbeatSessionsStore } from '@/stores/heartbeat-sessions'
import { useContextMenuStore } from '@/stores/context-menu'
import { useConfirmDialogStore } from '@/stores/confirm-dialog'

function session(over: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    sessionId: 'sess-live',
    project: PROJECT,
    title: 'Tidy the parser',
    timestamp: Date.now(),
    provider: 'claude',
    messageCount: 3,
    originBranch: null,
    archived: false,
    customName: null,
    ...over,
  }
}

function row(title: string): HTMLElement {
  const el = screen.getByText(title).closest('button')
  if (!el) throw new Error(`no row button for ${title}`)
  return el
}

function labels(): string[] {
  const m = useContextMenuStore.getState()
  return m.isOpen ? m.items.map((i) => i.label) : []
}

async function openMenu(title: string): Promise<void> {
  fireEvent.contextMenu(row(title))
  await waitFor(() => expect(useContextMenuStore.getState().isOpen).toBe(true))
}

async function pick(label: string): Promise<void> {
  const item = useContextMenuStore.getState().items.find((i) => i.label === label)
  if (!item) throw new Error(`no item ${label}: ${JSON.stringify(labels())}`)
  await act(async () => {
    useContextMenuStore.getState().selectItem(item.id)
  })
}

beforeEach(() => {
  h.posts.length = 0
  h.gets.length = 0
  h.sessions.length = 0
  h.pinned.length = 0
  h.copied.length = 0
  Object.defineProperty(navigator, 'clipboard', {
    configurable: true,
    value: { writeText: vi.fn(async (t: string) => { h.copied.push(t) }) },
  })
  useTabsStore.setState({ tabs: [], activeTabId: null, extraGroups: [], splitCount: 1, activeGroupIndex: 0 })
  useHeartbeatSessionsStore.setState({ loadedFor: PROJECT, active: [], archived: [], loading: false, lastError: null })
})

afterEach(() => {
  act(() => useContextMenuStore.getState().close())
  cleanup()
})

describe('Chats row menu: the shared menu, the same items', () => {
  it('a live Claude chat offers the old items in the old order', async () => {
    h.sessions.push(session())
    renderInPrimaryRoom(<ChatHistory projectPath={PROJECT} />)
    await screen.findByText('Tidy the parser')
    await openMenu('Tidy the parser')
    expect(labels()).toEqual([
      'Pin', 'Rename', 'Copy Path', 'Copy resume command', 'Continue in a new chat…', 'Archive', 'Release old names',
    ])
    // Not a hand-built layer on the page: the old one was a z-index 9999 div.
    expect(document.querySelector('body > div[style*="z-index: 9999"]')).toBeNull()
  })

  it('a pinned chat says Unpin; a chat from another tool has no Archive', async () => {
    h.sessions.push(session(), session({ sessionId: 'sess-codex', title: 'Codex chat', provider: 'codex' }))
    h.pinned.push('claude:sess-live')
    renderInPrimaryRoom(<ChatHistory projectPath={PROJECT} />)
    await screen.findByText('Codex chat')
    await waitFor(() => expect(h.gets.map((g) => g.route)).toContain('chat/pinned'))
    await openMenu('Tidy the parser')
    await waitFor(() => expect(labels()[0]).toBe('Unpin'))
    act(() => useContextMenuStore.getState().close())
    await openMenu('Codex chat')
    expect(labels()).toEqual(['Pin', 'Rename', 'Copy Path', 'Copy resume command', 'Continue in a new chat…', 'Release old names'])
  })

  it('an archived chat offers Copy Path, Copy resume command and Restore', async () => {
    h.sessions.push(session({ sessionId: 'sess-old', title: 'Old chat', archived: true }))
    renderInPrimaryRoom(<ChatHistory projectPath={PROJECT} />)
    await screen.findByText('Old chat')
    await openMenu('Old chat')
    expect(labels()).toEqual(['Copy Path', 'Copy resume command', 'Restore'])
  })
})

describe('Chats row menu: each item runs its old action', () => {
  it('guard: Archive posts chat/archive for the clicked chat only, with no confirm (it never had one)', async () => {
    h.sessions.push(session(), session({ sessionId: 'sess-other', title: 'Other chat' }))
    renderInPrimaryRoom(<ChatHistory projectPath={PROJECT} />)
    await screen.findByText('Other chat')
    await openMenu('Tidy the parser')
    await pick('Archive')
    await waitFor(() => expect(h.posts.map((p) => p.route)).toContain('chat/archive'))
    expect(useConfirmDialogStore.getState().isOpen).toBe(false)
    const archive = h.posts.filter((p) => p.route === 'chat/archive')
    expect(archive).toEqual([{ route: 'chat/archive', body: { project_path: PROJECT, provider: 'claude', session_id: 'sess-live' } }])
  })

  it('guard: dismissing the menu runs nothing', async () => {
    h.sessions.push(session())
    renderInPrimaryRoom(<ChatHistory projectPath={PROJECT} />)
    await screen.findByText('Tidy the parser')
    await openMenu('Tidy the parser')
    await act(async () => useContextMenuStore.getState().close())
    expect(h.posts).toEqual([])
    expect(h.copied).toEqual([])
  })

  it('Pin, Release old names and Restore post their routes', async () => {
    h.sessions.push(session(), session({ sessionId: 'sess-old', title: 'Old chat', archived: true }))
    renderInPrimaryRoom(<ChatHistory projectPath={PROJECT} />)
    await screen.findByText('Old chat')

    await openMenu('Tidy the parser')
    await pick('Pin')
    await waitFor(() => expect(h.posts.at(-1)).toEqual({
      route: 'chat/toggle-pin', body: { provider: 'claude', session_id: 'sess-live', pinned: true },
    }))

    await openMenu('Tidy the parser')
    await pick('Release old names')
    await waitFor(() => expect(h.posts.at(-1)).toEqual({
      route: 'chat/release-names', body: { provider: 'claude', session_id: 'sess-live', project_path: PROJECT },
    }))

    await openMenu('Old chat')
    await pick('Restore')
    await waitFor(() => expect(h.posts.at(-1)).toEqual({
      route: 'chat/restore', body: { project_path: PROJECT, provider: 'claude', session_id: 'sess-old' },
    }))
  })

  it('Copy resume command and Copy Path copy what they did before', async () => {
    h.sessions.push(session())
    renderInPrimaryRoom(<ChatHistory projectPath={PROJECT} />)
    await screen.findByText('Tidy the parser')

    await openMenu('Tidy the parser')
    await pick('Copy resume command')
    await waitFor(() => expect(h.copied).toEqual(['claude --resume sess-live']))

    await openMenu('Tidy the parser')
    await pick('Copy Path')
    await waitFor(() => expect(h.copied.at(-1)).toBe('/home/alice/.claude/projects/x/sess-live.jsonl'))
    expect(h.gets.find((g) => g.route === 'chat/session-path')?.body).toEqual({
      provider: 'claude', session_id: 'sess-live', project_path: PROJECT,
    })
  })

  it('Rename opens the name field on that row', async () => {
    h.sessions.push(session())
    renderInPrimaryRoom(<ChatHistory projectPath={PROJECT} />)
    await screen.findByText('Tidy the parser')
    await openMenu('Tidy the parser')
    await pick('Rename')
    const field = await waitFor(() => {
      const el = document.querySelector('input[maxlength="100"]') as HTMLInputElement | null
      if (!el) throw new Error('no rename field')
      return el
    })
    expect(field.value).toBe('Tidy the parser')
  })
})

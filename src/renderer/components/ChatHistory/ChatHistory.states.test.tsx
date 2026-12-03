// @vitest-environment jsdom
// The Chats drawer's states, focus and words: the app's loading line, a
// Retry that runs the same load, a visible keyboard focus ring on every
// control (the shared ring in both themes), Up / Down through the rows at
// any time, the palette's wash and warn tokens (no raw white or orange), the
// plain words, and the shared toasts.
import { renderInPrimaryRoom } from '@/test-utils/primary-room'
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { screen, fireEvent, waitFor, cleanup, act, within } from '@testing-library/react'

const PROJECT = '/work/chat-states'

const h = vi.hoisted(() => ({
  listCalls: [] as Array<Record<string, unknown>>,
  failList: 0,
  holdList: null as Promise<void> | null,
  sessions: [] as Array<Record<string, unknown>>,
  api: [] as Array<Record<string, unknown>>,
  sandbox: [] as Array<Record<string, unknown>>,
  imports: [] as Array<Record<string, unknown>>,
  restoreNote: '',
}))

vi.mock('@/lib/daemon-cli', async () => {
  const { primaryOnly } = await import('@/test-utils/scope')
  return {
    daemonCliGet: primaryOnly(vi.fn(async (route: string, body: Record<string, unknown> = {}) => {
      if (route === 'chat/list') {
        h.listCalls.push(body)
        if (h.holdList) await h.holdList
        if (h.failList > 0) {
          h.failList -= 1
          throw new Error('daemon unreachable')
        }
        return h.sessions
      }
      if (route === 'host-sessions/list') return h.api
      if (route === 'sandbox/list') return h.sandbox
      if (route === 'thread/imports') return { imports: h.imports }
      if (route === 'chat/custom-names') return {}
      if (route === 'chat/pinned') return []
      return []
    })),
    daemonCliPost: primaryOnly(vi.fn(async (route: string) => {
      if (route === 'chat/restore') return { note: h.restoreNote }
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
import { useToastStore } from '@/stores/toast'

function session(over: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    sessionId: 'sess-a',
    project: PROJECT,
    title: 'Alpha chat',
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
  if (!el) throw new Error(`no row for ${title}`)
  return el
}

/** Everything in the drawer a keyboard can land on. */
function controls(root: HTMLElement): HTMLElement[] {
  return Array.from(root.querySelectorAll<HTMLElement>('button, input'))
}

beforeEach(() => {
  h.listCalls.length = 0
  h.failList = 0
  h.holdList = null
  h.sessions.length = 0
  h.api.length = 0
  h.sandbox.length = 0
  h.imports.length = 0
  h.restoreNote = ''
  useToastStore.setState({ toasts: [] })
  useTabsStore.setState({ tabs: [], activeTabId: null, extraGroups: [], splitCount: 1, activeGroupIndex: 0 })
  useHeartbeatSessionsStore.setState({ loadedFor: PROJECT, active: [], archived: [], loading: false, lastError: null })
})

afterEach(() => {
  act(() => useContextMenuStore.getState().close())
  cleanup()
})

describe('Chats drawer: loading and Retry', () => {
  it("shows the app's loading line while the list loads", async () => {
    let release = (): void => {}
    h.holdList = new Promise<void>((r) => { release = r })
    h.sessions.push(session())
    renderInPrimaryRoom(<ChatHistory projectPath={PROJECT} />)
    const status = await screen.findByRole('status')
    expect(status.textContent).toContain('Loading chats…')
    expect(status.querySelector('[data-k2-spinner]')).toBeTruthy()
    await act(async () => release())
    await screen.findByText('Alpha chat')
  })

  it('guard: Retry runs the same load for this workspace, and the list comes back', async () => {
    h.failList = 1
    h.sessions.push(session())
    renderInPrimaryRoom(<ChatHistory projectPath={PROJECT} />)
    const alert = await screen.findByRole('alert')
    expect(alert.textContent).toContain('Failed to load history')
    expect(h.listCalls).toEqual([{ project_path: PROJECT }])

    fireEvent.click(screen.getByRole('button', { name: 'Retry' }))
    await screen.findByText('Alpha chat')
    expect(h.listCalls).toEqual([{ project_path: PROJECT }, { project_path: PROJECT }])
    expect(screen.queryByRole('alert')).toBeNull()
  })
})

describe('Chats drawer: focus and keys', () => {
  it('every control shows the shared keyboard focus ring and is reachable', async () => {
    h.sessions.push(session(), session({ sessionId: 'sess-b', title: 'Beta chat' }))
    h.api.push({ sessionId: 'api-1', agentName: 'Report bot', live: true, lastSeenAt: Date.now() })
    h.sandbox.push({ sessionId: 'sb-1', title: 'Sandbox chat', timestamp: Date.now(), messageCount: 1, sandboxed: true, reopenable: true })
    h.imports.push({ id: 'imp-1', localConversationId: 'conv-1', role: 'sidecar', name: 'Imported chat', docCount: 2, importedAt: 1, addr: 'chat-states/1', readOnly: true })
    const { container } = renderInPrimaryRoom(<ChatHistory projectPath={PROJECT} />)
    await screen.findByText('Alpha chat')
    await screen.findByText('Imported chat')
    await screen.findByText('Sandbox chat')
    fireEvent.click(screen.getByRole('button', { name: /Started by other apps/ }))
    await screen.findByText('Report bot')
    fireEvent.change(screen.getByRole('textbox', { name: 'Search chats' }), { target: { value: 'a' } })
    await screen.findByRole('button', { name: /Search with an agent/ })

    const all = controls(container)
    expect(all.length).toBeGreaterThan(10)
    for (const el of all) {
      const ringed = el.hasAttribute('data-k2-focus') || el.classList.contains('k2-focus')
      expect([el.textContent || el.getAttribute('aria-label'), ringed]).toEqual([el.textContent || el.getAttribute('aria-label'), true])
      expect(el.tabIndex).toBe(0)
    }
    // Terminal's ring on the field follows its cut.
    expect(screen.getByRole('textbox', { name: 'Search chats' }).getAttribute('data-k2-chamfer')).toBe('control')
    // Search and Refresh have real names, not only a tooltip.
    expect(screen.getByRole('button', { name: 'Refresh chats' })).toBeTruthy()
    expect(screen.getByRole('button', { name: 'Clear search' })).toBeTruthy()
  })

  it('Up and Down move through the rows and headers without searching', async () => {
    h.sessions.push(session(), session({ sessionId: 'sess-b', title: 'Beta chat', timestamp: Date.now() - 1000 }))
    renderInPrimaryRoom(<ChatHistory projectPath={PROJECT} />)
    await screen.findByText('Beta chat')
    const alpha = row('Alpha chat')
    alpha.focus()
    fireEvent.keyDown(alpha, { key: 'ArrowDown' })
    expect(document.activeElement).toBe(row('Beta chat'))
    fireEvent.keyDown(row('Beta chat'), { key: 'ArrowUp' })
    expect(document.activeElement).toBe(alpha)
    fireEvent.keyDown(alpha, { key: 'ArrowUp' })
    const general = screen.getByRole('button', { name: /General/ })
    expect(document.activeElement).toBe(general)
    expect(general.getAttribute('aria-expanded')).toBe('true')
    fireEvent.keyDown(general, { key: 'Home' })
    expect(document.activeElement).toBe(screen.getByRole('button', { name: /Pinned/ }))
    fireEvent.keyDown(document.activeElement as HTMLElement, { key: 'End' })
    expect(document.activeElement).toBe(screen.getByRole('button', { name: /Archived/ }))
  })
})

describe('Chats drawer: tokens and words', () => {
  it('uses the wash and warn tokens, never raw white or orange', async () => {
    h.sessions.push(session())
    h.sandbox.push({ sessionId: 'sb-1', title: 'Sandbox chat', timestamp: Date.now(), messageCount: 1, sandboxed: true, reopenable: true })
    h.imports.push({ id: 'imp-1', localConversationId: 'conv-1', role: 'sidecar', name: 'Imported chat', docCount: 2, importedAt: 1, addr: 'chat-states/1', readOnly: true })
    const { container } = renderInPrimaryRoom(<ChatHistory projectPath={PROJECT} />)
    await screen.findByText('Sandbox chat')
    await screen.findByText('Imported chat')
    const classes = Array.from(container.querySelectorAll('*'), (el) => el.getAttribute('class') ?? '').join(' ')
    expect(classes).not.toMatch(/white\//)
    expect(classes).not.toContain('#e8843c')
    expect(classes).toContain('hover:bg-[var(--color-wash-1)]')
    expect(screen.getByText('Sandboxed').className).toContain('text-[var(--color-status-warn-text)]')
    expect(row('Sandbox chat').querySelector('.bg-\\[var\\(--color-status-warn-soft\\)\\]')).toBeTruthy()
  })

  it('says messages, Live and Idle, and names the API section plainly', async () => {
    h.sessions.push(session(), session({ sessionId: 'sess-one', title: 'One message chat', messageCount: 1 }))
    h.api.push(
      { sessionId: 'api-1', agentName: 'Live bot', live: true, lastSeenAt: Date.now() },
      { sessionId: 'api-2', agentName: 'Idle bot', live: false, lastSeenAt: Date.now() },
    )
    renderInPrimaryRoom(<ChatHistory projectPath={PROJECT} />)
    await screen.findByText('Alpha chat')
    expect(screen.getByText('3 messages')).toBeTruthy()
    expect(screen.getByText('1 message')).toBeTruthy()
    expect(screen.queryByText(/msgs?\b/)).toBeNull()
    expect(screen.queryByText('Chat History')).toBeNull()
    fireEvent.click(screen.getByRole('button', { name: /Started by other apps/ }))
    expect(within(row('Live bot')).getByText('Live')).toBeTruthy()
    expect(within(row('Idle bot')).getByText('Idle')).toBeTruthy()
    expect(screen.queryByText(/click to/)).toBeNull()
    expect(screen.queryByText(/^API$/)).toBeNull()
  })

  it("Restore's note goes to the app's shared toasts", async () => {
    h.restoreNote = 'Its name was taken; it answers at its number.'
    h.sessions.push(session({ sessionId: 'sess-old', title: 'Old chat', archived: true }))
    renderInPrimaryRoom(<ChatHistory projectPath={PROJECT} />)
    await screen.findByText('Old chat')
    fireEvent.contextMenu(row('Old chat'))
    await waitFor(() => expect(useContextMenuStore.getState().isOpen).toBe(true))
    await act(async () => useContextMenuStore.getState().selectItem('restore'))
    await waitFor(() => expect(useToastStore.getState().toasts.map((t) => t.message)).toEqual([h.restoreNote]))
    expect(screen.queryByText(h.restoreNote)).toBeNull()
  })
})

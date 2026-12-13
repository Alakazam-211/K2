// @vitest-environment jsdom
// People and channels on Home carry a ⌘ number like agent rows, from the
// same order the ⌘N keys open (`shortcutIndexFor` / `shortcutRows`), and
// their key opens the chat, the same thing a click does.
//
// Before 0.47.5 a person row drew no number, and ⌘N on it did nothing: the
// key's "can this open" check read the row as a workspace, which a person
// isn't, so it was "not found" on the connected server.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
const h = vi.hoisted(() => ({
  get: vi.fn(async (_s: unknown, _r: string): Promise<unknown> => ({})),
  status: { ok: true, on: true, reason: null as string | null, flags: {} },
}))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: (s: unknown, r: string) => h.get(s, r),
  daemonCliPost: vi.fn(async () => ({ ok: true })),
  withHostCliSlot: async <T,>(_s: unknown, fn: () => Promise<T>): Promise<T> => fn(),
}))
vi.mock('@/lib/home-chat/events-socket', async (orig) => ({
  ...(await orig<typeof import('@/lib/home-chat/events-socket')>()),
  subscribeHomeChatEvents: () => () => undefined,
}))
vi.mock('@/lib/zen/zen-view', async (orig) => ({
  ...(await orig<typeof import('@/lib/zen/zen-view')>()),
  zenShownNow: () => false,
  zenOnNow: () => false,
}))

import { act, cleanup, render, renderHook, waitFor } from '@testing-library/react'
import { HomeChatHomeRow } from './HomeChatRow'
import { resetHomeChatForTests, useHomeChatStore } from '@/stores/home-chat'
import { selectedHome, useHomesStore, type HomeRow } from '@/stores/homes'
import { usePageViewStore } from '@/stores/page-view'
import { useConnectHostStore } from '@/stores/connect-host'
import { useWorkspaceIndexShortcuts } from '@/hooks/useWorkspaceIndexShortcuts'
import { displayRows, shortcutIndexFor } from '@/lib/home-row-order'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const AGENTS = ['a1::local', 'a2::local', 'a3::local', 'a4::local', 'a5::local', 'a6::local']
const PERSON: HomeRow = { kind: 'person', address: 'k2:connect:a::local', workspaceId: null, label: 'alice' }

function chord(digit: number): void {
  act(() => {
    window.dispatchEvent(new KeyboardEvent('keydown', { key: String(digit), code: `Digit${digit}`, metaKey: true }))
  })
}

/** One group: six agents, then the person (7th as shown). */
function setGroup(): string {
  const st = useHomesStore.getState()
  const before = st.homes.map((x) => x.id)
  const id = st.createHome('Work')
  if (!id) throw new Error('createHome refused')
  for (const a of AGENTS) if (!useHomesStore.getState().addRow(id, { address: a, workspaceId: null, label: a })) throw new Error(`addRow ${a}`)
  if (!useHomesStore.getState().addRow(id, PERSON)) throw new Error('addRow person')
  for (const x of before) if (!useHomesStore.getState().deleteHome(x)) throw new Error('deleteHome refused')
  act(() => useHomesStore.getState().selectHome(id))
  return id
}

/** The person row as HomeSidebar draws it: its index from the shown order. */
function renderPersonRow(): void {
  const home = selectedHome(useHomesStore.getState())
  const rows = displayRows(home)
  const shown = rows.findIndex((r) => r.address === PERSON.address)
  render(<HomeChatHomeRow home={home} row={rows[shown]} index={shortcutIndexFor(home, shown)} />)
}

function badge(): string | null {
  return document.querySelector('[data-home-chat-row="person"] [data-slot="number"]')?.textContent ?? null
}

let id = ''
beforeEach(() => {
  localStorage.clear()
  sessionStorage.clear()
  resetHomeChatForTests()
  h.status = { ok: true, on: true, reason: null, flags: {} }
  h.get.mockImplementation(async (_s, route) => {
    if (route === 'home-chat/status') return h.status
    if (route === 'home-chat/summary') return { chat: 'live', convs: [] }
    if (route === 'home-chat/people') return { me: { ext: 'k2:owner', memberId: '1' }, people: [] }
    throw new Error(`unexpected GET ${route}`)
  })
  usePageViewStore.setState({ page: 'home' })
  // The rows are on the window's own, connected server (as in the app):
  // there the old check read a person as a workspace and found none.
  useConnectHostStore.setState({ activeHost: 'local', connectionStatus: 'connected' })
  id = setGroup()
  renderHook(() => useWorkspaceIndexShortcuts())
})
afterEach(() => {
  cleanup()
  resetHomeChatForTests()
})

describe('a person in the first ten rows', () => {
  it('at position 7 shows 7, and ⌘7 opens their chat', async () => {
    renderPersonRow()
    await waitFor(() => expect(useHomeChatStore.getState().byHost.local?.status?.on).toBe(true))
    expect(badge()).toBe('7')
    chord(7)
    expect(useHomeChatStore.getState().open).toEqual({ kind: 'person', hostKey: 'local', ext: 'k2:connect:a', address: PERSON.address })
  })

  it('a server without chat: the number stays, ⌘7 does nothing, as a click does nothing', async () => {
    h.status = { ok: true, on: false, reason: 'mac', flags: {} }
    renderPersonRow()
    await waitFor(() => expect(useHomeChatStore.getState().byHost.local?.status?.on).toBe(false))
    expect(badge()).toBe('7')
    chord(7)
    expect(useHomeChatStore.getState().open).toBeNull()
  })

  it('with pins, an unpinned person has no number and no key, like an unpinned agent', async () => {
    expect(useHomesStore.getState().pinRow(id, 'a1::local')).toBe('pinned')
    renderPersonRow()
    expect(badge()).toBe('-')
    chord(7)
    expect(useHomeChatStore.getState().open).toBeNull()
    // Pinned, it takes the next number and its key.
    cleanup()
    renderHook(() => useWorkspaceIndexShortcuts())
    expect(useHomesStore.getState().pinRow(id, PERSON.address)).toBe('pinned')
    renderPersonRow()
    expect(badge()).toBe('2')
    chord(2)
    expect(useHomeChatStore.getState().open?.address).toBe(PERSON.address)
  })

  it('past the tenth row it shows "-" like an agent row, and no key reaches it', async () => {
    useHomesStore.getState().removeRow(id, PERSON.address)
    for (const a of ['a7::local', 'a8::local', 'a9::local', 'a10::local', 'a11::local']) {
      if (!useHomesStore.getState().addRow(id, { address: a, workspaceId: null, label: a })) throw new Error(`addRow ${a}`)
    }
    if (!useHomesStore.getState().addRow(id, PERSON)) throw new Error('addRow person')
    renderPersonRow()
    expect(badge()).toBe('-')
    chord(0)
    expect(useHomeChatStore.getState().open).toBeNull()
  })

  it('with no index given it still draws the number column, as "-"', () => {
    const home = selectedHome(useHomesStore.getState())
    render(<HomeChatHomeRow home={home} row={PERSON} />)
    expect(badge()).toBe('-')
  })
})

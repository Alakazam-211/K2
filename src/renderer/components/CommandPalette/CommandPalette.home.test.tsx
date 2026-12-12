// @vitest-environment jsdom
// Cmd+K on Home: picking an agent shows that agent. Home shows only its own
// rows, so an agent that is not a Home row opens on the Agents page (it used
// to be selected under Home, where nothing showed it). A Home row opens on
// Home, as clicking the row does, and a remote room on screen gives way.
//
// Real stores (projects, homes, connect host, Grok Bots, page view, focus
// groups); the projects store's select actions only set the selection.

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'

const h = vi.hoisted(() => ({
  open: vi.fn(),
  showPrimary: vi.fn(),
}))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@/lib/daemon-settings', () => ({
  settingsGet: vi.fn(async () => ({})),
  settingsUpdate: vi.fn(async () => undefined),
}))
vi.mock('@/stores/home-rooms', async () => {
  const { create } = await import('zustand')
  const useHomeRoomsStore = create<{ shown: string | null }>(() => ({ shown: null }))
  h.open.mockImplementation(async (row: { address: string }) => {
    useHomeRoomsStore.setState({ shown: row.address })
    return {}
  })
  h.showPrimary.mockImplementation(() => useHomeRoomsStore.setState({ shown: null }))
  return {
    homeRooms: { open: h.open, showPrimary: h.showPrimary, store: useHomeRoomsStore },
    useHomeRoomsStore,
  }
})

import CommandPalette from './CommandPalette'
import { __resetPageSelectionForTests, installPageSelectionMemory } from '@/lib/page-selection'
import { openHomeRow } from '@/lib/home-open'
import { useRemoteRoomsPreviewStore } from '@/lib/remote-rooms-preview'
import { useCommandPaletteStore } from '@/stores/command-palette'
import { usePageViewStore } from '@/stores/page-view'
import { useHomesStore, type HomeRow } from '@/stores/homes'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { useProjectsStore } from '@/stores/projects'
import { useGrokBotsStore } from '@/stores/grokbots'
import { useHomeRoomsStore } from '@/stores/home-rooms'
import { useFocusGroupsStore } from '@/stores/focus-groups'
import { useSettingsStore } from '@/stores/settings'
import { isNoBlur, scrimBlurIn } from '@/test-utils/scrim-blur'

const remoteHost: ConnectHost = { id: 'b', label: 'B box', hostname: 'b.k2.dev', port: 443, secure: true, token: 'tok' } as ConnectHost

const rowA: HomeRow = { address: 'alpha::local', workspaceId: 'pa', label: 'Alpha' }
const rowB: HomeRow = { address: 'bee::local', workspaceId: 'pb', label: 'Bee' }
const rowRemote: HomeRow = { address: 'zed::b.k2.dev', workspaceId: null, label: 'Zed' }

const project = (id: string, handle: string) => ({
  id,
  name: handle,
  path: `/ws/${handle}`,
  handle,
  color: '#888888',
  focusGroupId: null,
  iconUrl: null,
  workspaces: [{ id: `${id}-main`, name: 'main', type: 'main', navVisible: 0, worktreePath: null }],
})

let uninstall: (() => void) | null = null

function active(): { projectId: string | null; workspaceId: string | null } {
  const s = useProjectsStore.getState()
  return { projectId: s.activeProjectId, workspaceId: s.activeWorkspaceId }
}

function page(): string {
  return usePageViewStore.getState().page
}

/** Open the palette, type `query`, press Enter on the first result. */
function pick(query: string): void {
  act(() => useCommandPaletteStore.getState().open())
  const input = screen.getByPlaceholderText(/Search workspaces/)
  fireEvent.change(input, { target: { value: query } })
  fireEvent.keyDown(input, { key: 'Enter' })
}

beforeEach(() => {
  __resetPageSelectionForTests()
  h.open.mockClear()
  h.showPrimary.mockClear()
  useHomeRoomsStore.setState({ shown: null })
  useRemoteRoomsPreviewStore.setState({ enabled: true })
  useSettingsStore.setState({ workspaceSwitchFocus: 'composer', settingsOpen: false })
  useGrokBotsStore.setState({ open: null } as never)
  useFocusGroupsStore.setState({ focusGroups: [], focusGroupsEnabled: false } as never)
  useCommandPaletteStore.setState({ isOpen: false })
  useConnectHostStore.setState({ hosts: [remoteHost], activeHost: 'local', connectionStatus: 'connected' } as never)
  useProjectsStore.setState({
    projects: [project('pa', 'alpha'), project('pb', 'bee'), project('pc', 'cee')],
    activeProjectId: null,
    activeWorkspaceId: null,
    setActiveProject: (id: string | null) =>
      useProjectsStore.setState({ activeProjectId: id, activeWorkspaceId: id ? `${id}-main` : null }),
    setActiveWorkspace: (projectId: string, workspaceId: string) =>
      useProjectsStore.setState({ activeProjectId: projectId, activeWorkspaceId: workspaceId }),
  } as never)
  // Home holds A and B (both on this computer) and a remote agent; C is
  // only on Agents.
  useHomesStore.setState({ homes: [{ id: 'h1', name: 'Home', rows: [rowA, rowB, rowRemote] }], selectedId: 'h1' } as never)
  usePageViewStore.getState().setPage('agents')
  uninstall = installPageSelectionMemory()
  render(<CommandPalette />)
})

afterEach(() => {
  cleanup()
  uninstall?.()
  uninstall = null
})

describe('Cmd+K on Home', () => {
  it('an agent that is not on Home opens on the Agents page, selected', () => {
    usePageViewStore.getState().setPage('home')
    openHomeRow(rowB)
    expect(active().projectId).toBe('pb')

    pick('cee')

    expect(page()).toBe('agents')
    expect(active()).toEqual({ projectId: 'pc', workspaceId: 'pc-main' })
    expect(useCommandPaletteStore.getState().isOpen).toBe(false)
    // Home keeps its own selection for when the person goes back.
    usePageViewStore.getState().setPage('home')
    expect(active().projectId).toBe('pb')
  })

  it('an agent that is not on Home, picked while a remote Home room is shown, still opens on Agents', () => {
    usePageViewStore.getState().setPage('home')
    openHomeRow(rowRemote)
    expect(useHomeRoomsStore.getState().shown).toBe(rowRemote.address)

    pick('cee')

    expect(page()).toBe('agents')
    expect(active().projectId).toBe('pc')
    // Agents never closes Home's remote room.
    expect(useHomeRoomsStore.getState().shown).toBe(rowRemote.address)
  })

  it('a Home agent opens on Home, as clicking its row does', () => {
    usePageViewStore.getState().setPage('home')
    openHomeRow(rowA)

    pick('bee')

    expect(page()).toBe('home')
    expect(active()).toEqual({ projectId: 'pb', workspaceId: 'pb-main' })
  })

  it('a Home agent picked while a remote room or a Grok Bot chat covers Home gives the room back', () => {
    usePageViewStore.getState().setPage('home')
    openHomeRow(rowRemote)
    pick('alpha')
    expect(page()).toBe('home')
    expect(active().projectId).toBe('pa')
    expect(useHomeRoomsStore.getState().shown).toBe(null)

    useGrokBotsStore.getState().openChat({ hostKey: 'local', agentId: 'g1' })
    pick('bee')
    expect(page()).toBe('home')
    expect(active().projectId).toBe('pb')
    expect(useGrokBotsStore.getState().open).toBe(null)
  })
})

describe('Cmd+K elsewhere', () => {
  it('on Agents it selects the agent there', () => {
    useProjectsStore.getState().setActiveProject('pa')
    pick('cee')
    expect(page()).toBe('agents')
    expect(active().projectId).toBe('pc')
  })

  it('on a page without a room (Tickets) it goes to Agents with the agent', () => {
    useProjectsStore.getState().setActiveProject('pa')
    usePageViewStore.getState().setPage('feedback')
    pick('cee')
    expect(page()).toBe('agents')
    expect(active().projectId).toBe('pc')
  })
})

describe('the palette from the Home nav (K2 Design: the ⌘K field)', () => {
  const sections = (): string[] => Array.from(document.querySelectorAll('[data-palette-section]')).map((el) => el.textContent ?? '')
  const projectsShown = (): string[] =>
    Array.from(document.querySelectorAll('[data-palette-project]')).map((el) => el.getAttribute('data-palette-project') ?? '')

  it('on Home, the current group’s agents rank first, under “In <group>”, then the rest', () => {
    useProjectsStore.setState({ projects: [project('pc', 'cee'), project('pa', 'alpha'), project('pb', 'bee')] } as never)
    usePageViewStore.getState().setPage('home')
    act(() => useCommandPaletteStore.getState().open())
    expect(sections()).toEqual(['In Home', 'Workspaces'])
    expect(projectsShown()).toEqual(['pa', 'pb', 'pc'])
    // Enter picks the first: an agent of this group.
    fireEvent.keyDown(screen.getByPlaceholderText(/Search workspaces/), { key: 'Enter' })
    expect(active().projectId).toBe('pa')
  })

  it('off Home nothing ranks: one Workspaces list in its own order', () => {
    useProjectsStore.setState({ projects: [project('pc', 'cee'), project('pa', 'alpha'), project('pb', 'bee')] } as never)
    act(() => useCommandPaletteStore.getState().open())
    expect(sections()).toEqual(['Workspaces'])
    expect(projectsShown()).toEqual(['pc', 'pa', 'pb'])
  })

  it('opens with the text the field carried over, the caret after it', async () => {
    usePageViewStore.getState().setPage('home')
    act(() => useCommandPaletteStore.getState().open('be'))
    const input = screen.getByPlaceholderText(/Search workspaces/) as HTMLInputElement
    expect(input.value).toBe('be')
    expect(projectsShown()).toEqual(['pb'])
    await act(async () => {
      await new Promise((r) => requestAnimationFrame(() => r(null)))
    })
    expect(document.activeElement).toBe(input)
    expect([input.selectionStart, input.selectionEnd]).toEqual([2, 2])
    // Closing drops the text: the next open (⌘K) starts empty.
    act(() => useCommandPaletteStore.getState().close())
    act(() => useCommandPaletteStore.getState().toggle())
    expect((screen.getByPlaceholderText(/Search workspaces/) as HTMLInputElement).value).toBe('')
  })
})

// ⌘K over a live terminal or a streaming chat: the scrim dims and never
// blurs, or the whole window re-blurs every frame. Glass already drew none.
describe('Cmd+K scrim', () => {
  it('dims without a blur in Terminal and in Glass', () => {
    act(() => useCommandPaletteStore.getState().open())
    const scrim = screen.getByPlaceholderText(/Search workspaces/).closest('[data-scrim]') as HTMLElement
    expect(scrim).not.toBeNull()
    for (const style of ['terminal', 'glass'] as const) {
      const { inline, drawn } = scrimBlurIn(style, scrim)
      expect(inline, style).toBe('')
      expect(isNoBlur(drawn), `${style}: ${drawn}`).toBe(true)
    }
  })
})

describe('the picked row', () => {
  const SWAP = '[--color-text-muted:var(--color-on-accent)]'
  const FILL = 'bg-[var(--color-accent-fill)]'

  // jsdom can't scroll; the palette scrolls the picked row into view.
  const scroll = Element.prototype.scrollIntoView
  beforeEach(() => { Element.prototype.scrollIntoView = () => {} })
  afterEach(() => { Element.prototype.scrollIntoView = scroll })

  it('guard: every word on it is the ink made for its fill, and the other rows keep the page’s quiet text', () => {
    act(() => useCommandPaletteStore.getState().open())
    const paths = screen.getAllByText(/^\/ws\//)
    expect(paths).toHaveLength(3)
    const rows = paths.map((p) => p.closest<HTMLElement>('[data-palette-project]')!)
    fireEvent.mouseEnter(rows[1])
    for (const [i, p] of paths.entries()) {
      expect(p.className).toContain('text-[var(--color-text-muted)]')
      expect(p.getAttribute('style')).toBeNull()
      expect(p.parentElement!.classList.contains(SWAP)).toBe(i === 1)
      expect(rows[i].classList.contains(FILL)).toBe(i === 1)
    }
  })

  it('guard: the icon beside an address keeps the page’s ink on the page’s ground', () => {
    act(() => useCommandPaletteStore.getState().open())
    fireEvent.change(screen.getByPlaceholderText(/Search workspaces/), { target: { value: 'https://example.com' } })
    const words = screen.getByText('Open in browser tab').parentElement!
    const tile = words.previousElementSibling as HTMLElement
    expect(words.classList.contains(SWAP)).toBe(true)
    expect(words.parentElement!.classList.contains(FILL)).toBe(true)
    expect(tile.style.background).toBe('var(--color-bg)')
    expect(tile.className).toContain('text-[var(--color-text-primary)]')
    expect(tile.classList.contains(SWAP)).toBe(false)
  })
})

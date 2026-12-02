// @vitest-environment jsdom
//
// The Wiki page is kept: after its first visit it stays mounted, hidden,
// so leaving it (another page, or Settings over it) and coming back finds
// the same graph (not laid out again), the search and the open note. While
// hidden the 3 s poll stops. An open onto another workspace starts fresh.
// A page never visited isn't mounted.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import React, { useEffect } from 'react'

const h = vi.hoisted(() => ({
  graphMounts: 0,
  indexCalls: [] as { project: string; scope: string | undefined }[],
  noteCalls: [] as string[],
}))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_s: unknown, route: string) => {
    throw new Error(`unexpected GET ${route}`)
  }),
  daemonCliPost: vi.fn(async (_s: unknown, route: string) => {
    throw new Error(`unexpected POST ${route}`)
  }),
}))

const BODIES: Record<string, string> = {
  'Home.md': '# Home\n\nStart at [[Feature - Alpha]].',
  'Feature - Alpha.md': 'Alpha body text.',
}

vi.mock('./wiki-api', async (importOriginal) => {
  const real = await importOriginal<typeof import('./wiki-api')>()
  return {
    ...real,
    fetchWikiIndex: vi.fn(async (project: string, opts?: { scope?: 'workspace' | 'k2' }) => {
      h.indexCalls.push({ project, scope: opts?.scope })
      const n = (id: string, title: string) => ({ id, title, aliases: [], tags: [], path: id, exists: true })
      return {
        workspacePath: project,
        generatedAt: '2026-10-16T00:00:00Z',
        nodes: [n('Home.md', 'Home'), n('Feature - Alpha.md', 'Feature - Alpha')],
        links: [{ source: 'Home.md', target: 'Feature - Alpha.md' }],
        noteCount: 2,
        scope: 'workspace',
      }
    }),
    fetchWikiServeStatus: vi.fn(async () => ({ enabled: false })),
    fetchWikiNote: vi.fn(async (_project: string | null, id: string) => {
      h.noteCalls.push(id)
      const body = BODIES[id]
      if (body === undefined) throw new Error(`no note ${id}`)
      return { id, title: id.replace(/\.md$/, ''), aliases: [], tags: [], body, path: id, workspacePath: '/w/alpha' }
    }),
  }
})
// The 2D graph, counting its mounts: a remount is a fresh force layout.
vi.mock('./WikiGraph', () => ({
  default: function GraphStub(p: { selectedId: string | null; onSelect: (id: string | null) => void }) {
    useEffect(() => {
      h.graphMounts++
    }, [])
    return (
      <button type="button" data-stub="graph2d" data-selected={p.selectedId ?? ''} onClick={() => p.onSelect('Feature - Alpha.md')}>
        graph
      </button>
    )
  },
}))
vi.mock('@/components/TopBar/ServerSwitcher', () => ({ default: () => <span data-stub="server" /> }))
vi.mock('@/components/TopBar/PageTabs', () => ({ default: () => <span data-stub="tabs" /> }))
vi.mock('@/components/TopBar/DesktopChromeLeft', () => ({ default: () => null }))
vi.mock('@/components/TopBar/DesktopChromeRight', () => ({
  default: ({ children }: { children?: React.ReactNode }) => <div data-stub="chrome-right">{children}</div>,
}))
vi.mock('@/components/TopBar/K2MarkButton', () => ({ default: () => null }))
vi.mock('@/components/TopBar/TopBarUtilities', () => ({
  default: ({ children }: { children?: React.ReactNode }) => <div data-stub="utilities">{children}</div>,
}))
vi.mock('@/components/Sidebar/ProjectAvatar', () => ({
  default: ({ projectName }: { projectName: string }) => <span data-avatar={projectName} />,
}))

import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import WikiPage from './WikiPage'
import { usePageViewStore } from '@/stores/page-view'
import { useProjectsStore } from '@/stores/projects'
import { useSettingsStore } from '@/stores/settings'

beforeEach(() => {
  h.graphMounts = 0
  h.indexCalls = []
  h.noteCalls = []
  localStorage.clear()
  useProjectsStore.setState({
    projects: [
      { id: 'alpha', name: 'alpha', path: '/w/alpha', color: '#888', iconUrl: null, focusGroupId: null, pinned: 0, workspaces: [] },
      { id: 'bravo', name: 'bravo', path: '/w/bravo', color: '#888', iconUrl: null, focusGroupId: null, pinned: 0, workspaces: [] },
    ] as never,
    activeProjectId: 'alpha',
  })
  usePageViewStore.setState({ wikiView: '2d' })
  usePageViewStore.getState().setPage('agents')
  useSettingsStore.setState({ settingsOpen: false })
})

afterEach(() => {
  cleanup()
  vi.useRealTimers()
  usePageViewStore.getState().setPage('agents')
  useSettingsStore.setState({ settingsOpen: false })
})

const searchBox = (): HTMLInputElement => screen.getByPlaceholderText('Search notes, tags, aliases…') as HTMLInputElement
const page = (): HTMLElement => searchBox().closest('.fixed') as HTMLElement
const graph = (): HTMLElement => document.querySelector('[data-stub="graph2d"]') as HTMLElement
const leave = (): void => act(() => usePageViewStore.getState().setPage('agents'))
const openAlpha = (): void => act(() => usePageViewStore.getState().openWiki('/w/alpha'))
const setSettings = (settingsOpen: boolean): void => act(() => useSettingsStore.setState({ settingsOpen }))

/** Open alpha's wiki, pick Feature - Alpha on the graph, and search. */
async function openAndPick(): Promise<void> {
  openAlpha()
  await waitFor(() => expect(graph()).toBeTruthy())
  await waitFor(() => expect(graph().getAttribute('data-selected')).toBe('Home.md'))
  fireEvent.click(graph())
  await waitFor(() => expect(screen.getByText('Alpha body text.')).toBeTruthy())
  fireEvent.change(searchBox(), { target: { value: 'alpha' } })
}

function expectSameView(): void {
  expect(h.graphMounts).toBe(1)
  expect(searchBox().value).toBe('alpha')
  expect(graph().getAttribute('data-selected')).toBe('Feature - Alpha.md')
  expect(screen.getByText('Alpha body text.')).toBeTruthy()
  // No "Loading" flash for the note: it's still the same body.
  expect(screen.queryByText(/Loading note/i)).toBeNull()
}

describe('the kept Wiki page', () => {
  it('is not mounted before its first visit', () => {
    const { container } = render(<WikiPage />)
    expect(container.innerHTML).toBe('')
    expect(h.indexCalls).toEqual([])
  })

  it('leaving and coming back keeps the graph, the search and the open note', async () => {
    render(<WikiPage />)
    await openAndPick()
    leave()
    expect(page().style.display).toBe('none')
    expect(page().getAttribute('aria-hidden')).toBe('true')
    openAlpha()
    expect(page().style.display).toBe('')
    expectSameView()
  })

  it('Settings over the page hides it without unmounting; closing Settings finds it as it was', async () => {
    render(<WikiPage />)
    await openAndPick()
    setSettings(true)
    expect(page().style.display).toBe('none')
    // Esc in Settings doesn't close the wiki under it.
    fireEvent.keyDown(window, { key: 'Escape' })
    expect(usePageViewStore.getState().page).toBe('wiki')
    setSettings(false)
    expect(page().style.display).toBe('')
    expectSameView()
  })

  it('the 3 s poll stops while hidden or under Settings, and runs again on return', async () => {
    render(<WikiPage />)
    await openAndPick()
    vi.useFakeTimers()
    // Leave and come back so the poll starts under the fake clock.
    leave()
    openAlpha()
    const polls = (): number => h.indexCalls.length
    let n = polls()
    act(() => vi.advanceTimersByTime(3_000))
    expect(polls()).toBe(n + 1)
    leave()
    n = polls()
    act(() => vi.advanceTimersByTime(30_000))
    expect(polls()).toBe(n)
    openAlpha()
    setSettings(true)
    n = polls()
    act(() => vi.advanceTimersByTime(30_000))
    expect(polls()).toBe(n)
    setSettings(false)
    // One quiet read on return, then the poll again.
    expect(polls()).toBe(n + 1)
    act(() => vi.advanceTimersByTime(3_000))
    expect(polls()).toBe(n + 2)
    vi.useRealTimers()
    expectSameView()
  })

  it('an open onto another workspace starts fresh (no stale note or search)', async () => {
    render(<WikiPage />)
    await openAndPick()
    leave()
    act(() => usePageViewStore.getState().openWiki('/w/bravo'))
    expect(searchBox().value).toBe('')
    await waitFor(() => expect(h.indexCalls).toContainEqual({ project: '/w/bravo', scope: undefined }))
    await waitFor(() => expect(graph().getAttribute('data-selected')).toBe('Home.md'))
  })
})

// @vitest-environment jsdom
//
// A tab whose name is cut off shows the full name on hover, in the room tab
// strip and in a Split view's pane tab strip, with "Show hover tips" on or
// off (lib/cut-off-title.ts). A name that fits gets no title. jsdom has no
// layout, so each test sets the label's scrollWidth and clientWidth by hand.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => {}),
  listen: vi.fn(async () => () => {}),
}))

import { PaneTabBar } from '@/components/PaneLayout/PaneTabBar'
import { TabBar } from '@/components/TabBar/TabBar'
import { useTabsStore, type Item, type PaneGroup, type Tab } from '@/stores/tabs'
import { useProjectsStore } from '@/stores/projects'
import { useHoverTipsStore } from '@/stores/hover-tips'
import { renderInPrimaryRoom } from '@/test-utils/primary-room'
import { __resetActivityForTests } from '@/stores/activity'

if (typeof Element !== 'undefined' && typeof Element.prototype.scrollIntoView !== 'function') {
  Element.prototype.scrollIntoView = () => {}
}

const LONG = 'Refactor the settings loader and its migration tests'

function widths(el: HTMLElement, scroll: number, client: number): void {
  Object.defineProperty(el, 'scrollWidth', { configurable: true, value: scroll })
  Object.defineProperty(el, 'clientWidth', { configurable: true, value: client })
}

function fileItem(id: string, path: string): Item {
  return { id, type: 'file-viewer', data: { filePath: path } } as unknown as Item
}

function renderRoomTabs(titles: Record<string, string>): void {
  const tabs: Tab[] = Object.entries(titles).map(([id, title]) => {
    const pg: PaneGroup = { id: `${id}-pg`, items: [fileItem(`${id}-i`, `/ws/${id}.md`)], activeItemIndex: 0 }
    return { id, title, mosaicTree: pg.id, paneGroups: new Map([[pg.id, pg]]) }
  })
  useTabsStore.setState({ tabs, activeTabId: tabs[0].id, splitCount: 1, extraGroups: [], activeGroupIndex: 0 })
  renderInPrimaryRoom(<TabBar cwd="/ws" />)
}

function roomLabel(id: string): HTMLElement {
  const el = document.querySelector(`[data-tab-id="${id}"] [data-tab-title]`)
  if (!(el instanceof HTMLElement)) throw new Error(`room tab ${id} has no title label`)
  return el
}

function paneLabel(id: string): HTMLElement {
  const tab = document.querySelector(`[data-pane-tab-id="${id}"]`)
  const el = tab?.querySelector('span.truncate')
  if (!(el instanceof HTMLElement)) throw new Error(`pane tab ${id} has no label`)
  return el
}

beforeEach(() => {
  localStorage.clear()
  __resetActivityForTests()
  useProjectsStore.setState({ projects: [{ id: 'p1', path: '/ws', name: 'ws' }] as never })
})

afterEach(() => {
  cleanup()
  __resetActivityForTests()
  useHoverTipsStore.setState({ shown: true })
  useTabsStore.setState({ tabs: [], activeTabId: null, splitCount: 1, extraGroups: [], activeGroupIndex: 0 })
})

describe('room tab strip: a cut-off name shows in full on hover', () => {
  it('cut off: the full name; fits: no title', () => {
    renderRoomTabs({ a: LONG, b: 'Notes' })
    const long = roomLabel('a')
    widths(long, 420, 180)
    fireEvent.mouseEnter(long)
    expect(long.getAttribute('title')).toBe(LONG)
    const short = roomLabel('b')
    widths(short, 40, 40)
    fireEvent.mouseEnter(short)
    expect(short.hasAttribute('title')).toBe(false)
  })

  it('with "Show hover tips" off the cut-off name still shows', () => {
    useHoverTipsStore.setState({ shown: false })
    renderRoomTabs({ a: LONG })
    const long = roomLabel('a')
    widths(long, 420, 180)
    fireEvent.mouseEnter(long)
    expect(long.getAttribute('title')).toBe(LONG)
  })

  it('renaming in place still swaps the label for the input', () => {
    renderRoomTabs({ a: LONG })
    fireEvent.doubleClick(roomLabel('a'))
    const input = document.querySelector('[data-tab-id="a"] input[type="text"]')
    if (!(input instanceof HTMLInputElement)) throw new Error('rename input did not open')
    expect(input.value).toBe(LONG)
    expect(input.hasAttribute('title')).toBe(false)
    expect(document.querySelector('[data-tab-id="a"] [data-tab-title]')).toBeNull()
  })
})

describe('the compact system-agent tab: its name is its title', () => {
  it('shows with "Show hover tips" off: the tab is icon-only', () => {
    useHoverTipsStore.setState({ shown: false })
    const item = { id: 'chat-item', type: 'agent', data: { agentName: 'manager', projectPath: '/ws', section: 'chat' } } as unknown as Item
    const pg: PaneGroup = { id: 'chat-pg', items: [item], activeItemIndex: 0 }
    const tab: Tab = { id: 'chat', title: 'Chat', mosaicTree: pg.id, paneGroups: new Map([[pg.id, pg]]), isSystemAgent: true }
    useTabsStore.setState({ tabs: [tab], activeTabId: 'chat', splitCount: 1, extraGroups: [], activeGroupIndex: 0 })
    renderInPrimaryRoom(<TabBar cwd="/ws" />)
    const el = document.querySelector('[data-tab-id="chat"][data-tab-rail]')
    if (!(el instanceof HTMLElement)) throw new Error('the system-agent tab did not render')
    expect(el.getAttribute('title')).toBe('Chat')
  })
})

describe('Split view pane tab strip: a cut-off name shows in full on hover', () => {
  it('cut off: the full name; fits: no title; tips off: still shown', () => {
    useHoverTipsStore.setState({ shown: false })
    renderInPrimaryRoom(
      <PaneTabBar
        items={[fileItem('f', `/ws/${LONG}.md`), fileItem('g', '/ws/a.md')] as never}
        activeItemIndex={0}
        onActivate={() => {}}
        onClose={() => {}}
      />,
    )
    const long = paneLabel('f')
    expect(long.textContent).toBe(`${LONG}.md`)
    widths(long, 300, 130)
    fireEvent.mouseEnter(long)
    expect(long.getAttribute('title')).toBe(`${LONG}.md`)
    const short = paneLabel('g')
    widths(short, 30, 30)
    fireEvent.mouseEnter(short)
    expect(short.hasAttribute('title')).toBe(false)
  })
})

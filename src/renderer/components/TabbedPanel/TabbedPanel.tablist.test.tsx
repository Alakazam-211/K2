// @vitest-environment jsdom
//
// The drawer's tab strip is a real tab list: a screen reader hears "tab, 1
// of 3, selected", the panel is named by its tab, and Left / Right (Home /
// End) move between the tabs while Alt+Left / Alt+Right still reorder them.
// The » / « toggle sits beside the list, not inside it.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { useState } from 'react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@tauri-apps/api/window', () => ({
  getCurrentWindow: () => ({ label: 'main' }),
}))
vi.mock('@/lib/daemon-settings', () => ({
  settingsGet: vi.fn(async () => ({})),
  settingsUpdate: vi.fn(async () => undefined),
}))
vi.mock('@/lib/context-menu', () => ({ showContextMenu: vi.fn(async () => null) }))

import TabbedPanel from './TabbedPanel'
import { usePanelsStore, type PanelTab } from '@/stores/panels'

const BASE: PanelTab[] = ['files', 'workspace', 'agent']
let selected: PanelTab[] = []

function Drawer(): React.JSX.Element {
  const [active, setActive] = useState<PanelTab>('files')
  return (
    <TabbedPanel
      tabs={BASE}
      activeTab={active}
      onTabChange={(t) => {
        selected.push(t)
        setActive(t)
      }}
      width={300}
      onWidthChange={() => {}}
      resizeSide="right"
    >
      <div data-testid="body">{active}</div>
    </TabbedPanel>
  )
}

const tab = (name: string): HTMLElement => screen.getByRole('tab', { name })

beforeEach(() => {
  selected = []
  localStorage.clear()
  usePanelsStore.setState({
    leftPanelOpen: true,
    rightPanelOpen: true,
    leftPanelTabs: ['files', 'workspace'],
    rightPanelTabs: ['history', 'agent'],
    leftPanelTabOrder: null,
    rightPanelTabOrder: null,
  })
})

afterEach(() => cleanup())

describe('drawer tab list roles', () => {
  it('the strip holds one tablist of tabs, and the toggle stays outside it', () => {
    render(<Drawer />)
    const list = screen.getByRole('tablist', { name: 'Left drawer' })
    const tabs = screen.getAllByRole('tab')
    expect(tabs.map((t) => t.textContent)).toEqual(['Files', 'Workspace', 'Agent'])
    for (const t of tabs) expect(t.parentElement).toBe(list)
    // Only tabs inside the list (the » / « toggle is the strip's, not the list's).
    expect(Array.from(list.children).every((c) => c.getAttribute('role') === 'tab')).toBe(true)
    const toggle = document.querySelector('[data-drawer-tab-strip] [data-drawer-tabbar-toggle]')
    expect(toggle).toBeTruthy()
    expect(toggle!.closest('[role="tablist"]')).toBeNull()
  })

  it('the open tab is selected and names the panel; every tab controls it', () => {
    render(<Drawer />)
    const panel = screen.getByRole('tabpanel')
    expect(panel.contains(screen.getByTestId('body'))).toBe(true)
    expect(tab('Files').getAttribute('aria-selected')).toBe('true')
    expect(tab('Workspace').getAttribute('aria-selected')).toBe('false')
    expect(panel.getAttribute('aria-labelledby')).toBe(tab('Files').id)
    for (const t of screen.getAllByRole('tab')) expect(t.getAttribute('aria-controls')).toBe(panel.id)

    fireEvent.click(tab('Agent'))
    expect(tab('Agent').getAttribute('aria-selected')).toBe('true')
    expect(tab('Files').getAttribute('aria-selected')).toBe('false')
    expect(screen.getByRole('tabpanel').getAttribute('aria-labelledby')).toBe(tab('Agent').id)
  })

  it('only the open tab is in the Tab order', () => {
    render(<Drawer />)
    expect(screen.getAllByRole('tab').map((t) => t.tabIndex)).toEqual([0, -1, -1])
    fireEvent.click(tab('Workspace'))
    expect(screen.getAllByRole('tab').map((t) => t.tabIndex)).toEqual([-1, 0, -1])
  })
})

describe('drawer tab list keys', () => {
  it('Right and Left move focus between tabs, round the ends, without opening them', () => {
    render(<Drawer />)
    tab('Files').focus()
    fireEvent.keyDown(tab('Files'), { key: 'ArrowRight' })
    expect(document.activeElement).toBe(tab('Workspace'))
    fireEvent.keyDown(tab('Workspace'), { key: 'ArrowRight' })
    expect(document.activeElement).toBe(tab('Agent'))
    fireEvent.keyDown(tab('Agent'), { key: 'ArrowRight' })
    expect(document.activeElement).toBe(tab('Files'))
    fireEvent.keyDown(tab('Files'), { key: 'ArrowLeft' })
    expect(document.activeElement).toBe(tab('Agent'))
    expect(selected).toEqual([])
    expect(tab('Files').getAttribute('aria-selected')).toBe('true')
  })

  it('Home and End go to the first and last tab', () => {
    render(<Drawer />)
    tab('Workspace').focus()
    fireEvent.keyDown(tab('Workspace'), { key: 'End' })
    expect(document.activeElement).toBe(tab('Agent'))
    fireEvent.keyDown(tab('Agent'), { key: 'Home' })
    expect(document.activeElement).toBe(tab('Files'))
  })

  it('Alt+Right still reorders instead of moving focus, and the order is saved', () => {
    render(<Drawer />)
    tab('Files').focus()
    fireEvent.keyDown(tab('Files'), { key: 'ArrowRight', altKey: true })
    expect(document.activeElement).toBe(tab('Files'))
    expect(screen.getAllByRole('tab').map((t) => t.textContent)).toEqual(['Workspace', 'Files', 'Agent'])
    expect(usePanelsStore.getState().leftPanelTabOrder).toEqual(['workspace', 'files', 'agent'])
  })

  it('a click still opens a tab', () => {
    render(<Drawer />)
    fireEvent.click(tab('Workspace'))
    expect(selected).toEqual(['workspace'])
    expect(screen.getByTestId('body').textContent).toBe('workspace')
  })
})

// @vitest-environment jsdom
//
// The project settings sheet's own Esc leaves the press to an anchored menu
// that is open, even with focus elsewhere in the sheet (not in the menu or
// on its trigger): one Esc closes only the menu, the next the sheet.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async () => ({})),
  daemonCliPost: vi.fn(async () => ({})),
  withHostCliSlot: async <T,>(_s: unknown, fn: () => Promise<T>): Promise<T> => fn(),
}))
vi.mock('@/components/Presence/PresenceKickButton', () => ({ fetchViewerRole: vi.fn(async () => 'owner') }))
const api = vi.hoisted(() => ({ showError: null as Error | null }))
vi.mock('./projects-api', async () => {
  const actual = await vi.importActual<typeof import('./projects-api')>('./projects-api')
  return {
    ...actual,
    fetchProjectGroupShow: vi.fn(async (_s: unknown, id: string) => {
      if (api.showError) throw api.showError
      return { ...SHOWS[id] }
    }),
    fetchProjectGroupResources: vi.fn(async () => []),
    fetchProjectGroupIcon: vi.fn(async () => ({ found: false, dataUrl: null })),
    deleteProjectGroup: vi.fn(async () => undefined),
  }
})

import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { useState } from 'react'
import ProjectSettingsSheet, { openProjectSettings } from './ProjectSettingsSheet'
import * as projectsApi from './projects-api'
import { useAnchoredMenu } from '@/hooks/useAnchoredMenu'
import { usePageViewStore } from '@/stores/page-view'
import { useProjectGroupsStore } from '@/stores/project-groups'
import { useSettingsStore } from '@/stores/settings'
import { useToastStore } from '@/stores/toast'
import type { ProjectGroup, ProjectGroupShow } from './projects-api'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true
if (typeof Element !== 'undefined' && typeof Element.prototype.scrollIntoView !== 'function') {
  Element.prototype.scrollIntoView = () => {}
}
// jsdom lays nothing out: count every element as on screen for the Tab trap.
Element.prototype.getClientRects = function (): DOMRectList {
  return [{}] as unknown as DOMRectList
}

const group = (id: string, name: string, pinned = false, sortOrder = 0): ProjectGroup => ({
  id,
  name,
  pocWorkspaceId: null,
  pinned,
  color: null,
  sortOrder,
  createdAt: 1,
  updatedAt: 1,
  memberCount: 0,
  memberWorkspaceIds: [],
})
const GROUPS = [group('g1', 'Spring launch', true), group('g2', 'Docs refresh', false, 1), group('g3', 'Research', false, 2)]
const SHOWS: Record<string, ProjectGroupShow> = Object.fromEntries(
  GROUPS.map((g) => [
    g.id,
    {
      ...g,
      members: [],
      dashboards: [
        { id: `${g.id}-d1`, groupId: g.id, name: 'Main', layoutJson: '{"version":1,"panes":[]}', revision: 1, position: 0, createdAt: 1, updatedAt: 1 },
      ],
    },
  ]),
)

const openSettings = vi.fn()
const fetchGroups = vi.fn(async () => {})

beforeEach(() => {
  api.showError = null
  openSettings.mockClear()
  fetchGroups.mockClear()
  vi.mocked(projectsApi.deleteProjectGroup).mockClear()
  usePageViewStore.setState({ page: 'projects' })
  useSettingsStore.setState({ openSettings, settingsOpen: false })
  useToastStore.setState({ toasts: [] })
  useProjectGroupsStore.setState({
    groups: GROUPS,
    groupsError: null,
    selectedGroupId: 'g1',
    settingsSheet: null,
    fetchGroups,
  })
})

afterEach(() => {
  cleanup()
  document.body.innerHTML = ''
})

/** A button on the page that opens the sheet (the opener). */
function renderWithOpener(): HTMLButtonElement {
  render(
    <>
      <button type="button" data-testid="opener">
        Project settings
      </button>
      <ProjectSettingsSheet />
    </>,
  )
  return screen.getByTestId('opener') as HTMLButtonElement
}

async function openSheet(id = 'g1', opener?: HTMLElement): Promise<HTMLElement> {
  act(() => {
    openProjectSettings(id, opener)
  })
  const sheet = await screen.findByTestId('project-settings-sheet')
  await waitFor(() => expect(within(sheet).getByTestId('project-settings-detail')).toBeTruthy())
  return sheet
}

/** A menu on the popover layer (useAnchoredMenu), open from the start. */
function OpenMenu(): React.JSX.Element {
  const [open, setOpen] = useState(true)
  const menu = useAnchoredMenu<HTMLSpanElement>({ open, onClose: () => setOpen(false) })
  return <span ref={menu.anchorRef}>{open && menu.portal(<div ref={menu.menuRef} style={menu.style} data-testid="test-menu" />)}</span>
}

describe('the sheet and an open anchored menu', () => {
  it('guard: with a menu open and focus elsewhere in the sheet, Esc closes only the menu; a second Esc closes the sheet', async () => {
    const opener = renderWithOpener()
    const sheet = await openSheet('g1', opener)
    render(<OpenMenu />)
    await screen.findByTestId('test-menu')
    const close = within(sheet).getByTestId('project-settings-sheet-close')
    close.focus()
    expect(document.activeElement).toBe(close)

    act(() => {
      fireEvent.keyDown(close, { key: 'Escape' })
    })
    expect(screen.queryByTestId('test-menu')).toBeNull()
    expect(screen.queryByTestId('project-settings-sheet')).not.toBeNull()

    act(() => {
      fireEvent.keyDown(close, { key: 'Escape' })
    })
    await waitFor(() => expect(screen.queryByTestId('project-settings-sheet')).toBeNull())
  })
})

// @vitest-environment jsdom
//
// One Esc closes only the top-most thing. With the top bar's Usage menu open
// over Library, Esc closes the menu and Library stays; the next Esc closes
// Library. An Esc something else already claimed never closes Library.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_s: unknown, route: string) => {
    if (route.startsWith('usage/')) return { harnesses: [] }
    throw new Error(`unexpected GET ${route}`)
  }),
  daemonCliPost: vi.fn(async (_s: unknown, route: string) => {
    if (route.startsWith('usage/')) return { harnesses: [] }
    throw new Error(`unexpected POST ${route}`)
  }),
}))
vi.mock('./wiki-api', async (importOriginal) => {
  const real = await importOriginal<typeof import('./wiki-api')>()
  return {
    ...real,
    fetchWikiIndex: vi.fn(async (project: string) => ({
      workspacePath: project,
      generatedAt: '2026-10-16T00:00:00Z',
      nodes: [],
      links: [],
      noteCount: 0,
      scope: 'workspace',
    })),
    fetchWikiServeStatus: vi.fn(async () => ({ enabled: false })),
    fetchWikiNote: vi.fn(async () => {
      throw new Error('no note expected')
    }),
  }
})
vi.mock('./WikiGraph', () => ({ default: () => <div data-stub="graph" /> }))
vi.mock('@/components/Markdown/Markdown', () => ({
  default: ({ children }: { children?: React.ReactNode }) => <div data-stub="markdown">{children}</div>,
}))
vi.mock('@/components/TopBar/ServerSwitcher', () => ({ default: () => <span data-stub="server" /> }))
vi.mock('@/components/TopBar/PageTabs', () => ({ default: () => <span data-stub="tabs" /> }))
vi.mock('@/components/TopBar/DesktopChromeLeft', () => ({ default: () => null }))
vi.mock('@/components/TopBar/DesktopChromeRight', () => ({
  default: ({ children }: { children?: React.ReactNode }) => <div data-stub="chrome-right">{children}</div>,
}))
vi.mock('@/components/TopBar/K2MarkButton', () => ({ default: () => null }))
// Library's top bar with only the real Usage chip in it.
vi.mock('@/components/TopBar/TopBarUtilities', async () => {
  const { default: UsageButton } = await import('@/components/Timer/UsageButton')
  return {
    default: ({ children }: { children?: React.ReactNode }) => (
      <div data-stub="utilities">
        <UsageButton />
        {children}
      </div>
    ),
  }
})
vi.mock('@/components/Sidebar/ProjectAvatar', () => ({
  default: ({ projectName }: { projectName: string }) => <span data-avatar={projectName} />,
}))

import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import WikiPage from './WikiPage'
import { usePageViewStore } from '@/stores/page-view'
import { useProjectsStore } from '@/stores/projects'
import { resetSubscriptionUsageForTests } from '@/stores/subscription-usage'

beforeEach(() => {
  resetSubscriptionUsageForTests()
  useProjectsStore.setState({
    projects: [
      { id: 'alpha', name: 'alpha', path: '/w/alpha', color: '#888888', iconUrl: null, focusGroupId: null, pinned: 0, workspaces: [] },
    ] as never,
    activeProjectId: 'alpha',
  })
  usePageViewStore.getState().setPage('home')
  act(() => usePageViewStore.getState().openWiki('/w/alpha'))
})

afterEach(() => {
  cleanup()
  usePageViewStore.getState().setPage('agents')
})

/** Esc pressed where the focus is after a click on the chip: the chip. */
function esc(target: Element): void {
  act(() => {
    fireEvent.keyDown(target, { key: 'Escape' })
  })
}

describe('Library and an open menu', () => {
  it('guard: with the Usage menu open, Esc closes the menu and Library stays open; a second Esc closes Library', async () => {
    render(<WikiPage />)
    const chip = screen.getByTestId('subscription-usage')
    fireEvent.click(chip)
    await screen.findByTestId('subscription-usage-menu')

    esc(chip)
    expect(screen.queryByTestId('subscription-usage-menu')).toBeNull()
    expect(usePageViewStore.getState().page).toBe('wiki')

    esc(chip)
    expect(usePageViewStore.getState().page).toBe('home')
  })

  it('guard: an Esc already claimed does not close Library; a plain Esc does', () => {
    const claim = (e: KeyboardEvent): void => {
      if (e.key === 'Escape') e.preventDefault()
    }
    render(<WikiPage />)
    window.addEventListener('keydown', claim, true)
    try {
      esc(document.body)
    } finally {
      window.removeEventListener('keydown', claim, true)
    }
    expect(usePageViewStore.getState().page).toBe('wiki')

    esc(document.body)
    expect(usePageViewStore.getState().page).toBe('home')
  })
})

// @vitest-environment jsdom
// The column's retained tab bodies: one body per tab, mounted once and kept;
// the shown one (the active tab, or the session the Chat tab shows) is
// visible, every other body is hidden and told so. Swapping the Chat tab's
// body never remounts anything (no second terminal attach).

import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render } from '@testing-library/react'
import { useContext, useEffect } from 'react'
import { TabVisibilityContext } from '@/contexts/TabVisibilityContext'
import { SessionsSwapContext } from '@/components/SessionsPane/sessionsSwap'

const mounts: Record<string, number> = {}
const visible: Record<string, boolean> = {}
const swapped: Record<string, boolean> = {}

vi.mock('@/components/PaneLayout/PaneLayout', () => ({
  PaneLayout: ({ tabId }: { tabId: string }) => {
    const v = useContext(TabVisibilityContext)
    const swap = useContext(SessionsSwapContext)
    visible[tabId] = v
    swapped[tabId] = swap !== null
    useEffect(() => {
      mounts[tabId] = (mounts[tabId] ?? 0) + 1
    }, [tabId])
    return <div data-testid={`body-${tabId}`} />
  },
}))

import { TabBodies } from './TabBodies'
import type { Tab } from '@/stores/tabs-types'

afterEach(() => {
  cleanup()
  for (const o of [mounts, visible, swapped]) for (const k of Object.keys(o)) delete o[k]
})

const t = (id: string): Tab => ({ id, title: id, mosaicTree: null, paneGroups: new Map() })
const TABS = [t('chat'), t('adopted-pg1'), t('shell')]
const all = (): boolean => true

describe('TabBodies', () => {
  it('guard: viewing a sidecar shows its retained body, Chat stays lit, no remount', () => {
    const back = vi.fn()
    const { rerender, getByTestId } = render(
      <TabBodies tabs={TABS} bodyTabId="chat" swappedTabId={null} isLoaded={all} swap={{ back, name: 'reviewer' }} />,
    )
    expect(visible).toEqual({ chat: true, 'adopted-pg1': false, shell: false })
    expect(swapped).toEqual({ chat: false, 'adopted-pg1': false, shell: false })

    // The Chat tab now shows the sidecar's own retained body.
    rerender(<TabBodies tabs={TABS} bodyTabId="adopted-pg1" swappedTabId="adopted-pg1" isLoaded={all} swap={{ back, name: 'reviewer' }} />)
    expect(visible).toEqual({ chat: false, 'adopted-pg1': true, shell: false })
    expect(swapped['adopted-pg1']).toBe(true)
    expect(swapped.chat).toBe(false)
    expect((getByTestId('body-adopted-pg1').parentElement as HTMLElement).style.display).toBe('block')
    expect((getByTestId('body-chat').parentElement as HTMLElement).style.display).toBe('none')
    // Back again.
    rerender(<TabBodies tabs={TABS} bodyTabId="chat" swappedTabId={null} isLoaded={all} swap={{ back, name: 'reviewer' }} />)
    expect(visible.chat).toBe(true)
    // Every body mounted exactly once through all of it.
    expect(mounts).toEqual({ chat: 1, 'adopted-pg1': 1, shell: 1 })
  })

  it("guard: Primary's hidden Chat body is told it is not visible (so it never marks its Thread read)", () => {
    render(<TabBodies tabs={TABS} bodyTabId="adopted-pg1" swappedTabId="adopted-pg1" isLoaded={all} swap={null} />)
    expect(visible.chat).toBe(false)
    expect(visible['adopted-pg1']).toBe(true)
  })

  it('bodies not loaded yet render nothing', () => {
    render(<TabBodies tabs={TABS} bodyTabId="chat" swappedTabId={null} isLoaded={(id) => id === 'chat'} swap={null} />)
    expect(Object.keys(mounts)).toEqual(['chat'])
  })
})

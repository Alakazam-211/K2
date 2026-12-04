// @vitest-environment jsdom
//
// Names in the nav that truncate with an ellipsis show in full on hover
// when they are cut off, with "Show hover tips" on or off
// (lib/cut-off-title.ts): the Active bar's agent, a workspace row's branch,
// an agent row's name and the two pickers' names. A name that fits gets no
// title. jsdom has no layout, so each test sets the label's widths by hand.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
// The rows' status cluster reads the activity store through this hook.
vi.mock('@/components/AgentStatus/useAgentStatus', () => ({
  useAgentStatus: () => ({ heartbeat: false, live: null, working: false, status: 'idle', title: '', workingTitle: '' }),
}))
vi.mock('./ProjectAvatar', () => ({ default: () => <span /> }))

import { ActiveBarItem } from './ActiveBar'
import { AgentRowButton, NavWorktreeRow } from './Sidebar'
import { PickerOptionLabel, PickerTriggerLabel } from './picker-label'
import { useHoverTipsStore } from '@/stores/hover-tips'

const LONG = 'Quarterly planning for the Acme and Globex accounts'

function widths(el: HTMLElement, scroll: number, client: number): void {
  Object.defineProperty(el, 'scrollWidth', { configurable: true, value: scroll })
  Object.defineProperty(el, 'clientWidth', { configurable: true, value: client })
}

/** Hover `el` as if its text were cut off (or not), and give back its title. */
function hover(el: HTMLElement, cutOff: boolean): string | null {
  widths(el, cutOff ? 400 : 60, cutOff ? 120 : 60)
  fireEvent.mouseEnter(el)
  return el.getAttribute('title')
}

function byText(text: string): HTMLElement {
  return screen.getByText(text, { selector: 'span' })
}

beforeEach(() => {
  useHoverTipsStore.setState({ shown: false })
})

afterEach(() => {
  cleanup()
  useHoverTipsStore.setState({ shown: true })
})

describe('a cut-off name in the nav shows in full on hover, tips off', () => {
  it('Active bar: the agent name', () => {
    const project = { id: 'p1', path: '/ws', name: LONG, color: '#888', heartbeatEnabled: 0, workspaces: [] }
    render(<ActiveBarItem project={project as never} index={0} isCurrentProject={false} onClick={() => {}} onContextMenu={() => {}} />)
    expect(hover(byText(LONG), true)).toBe(LONG)
    expect(hover(byText(LONG), false)).toBeNull()
  })

  it('a workspace row: the branch name', () => {
    render(<NavWorktreeRow worktreeId="w1" projectId="p1" branchName={LONG} isSelected={false} color="#888" onClose={() => {}} />)
    expect(hover(byText(LONG), true)).toBe(LONG)
    expect(hover(byText(LONG), false)).toBeNull()
  })

  it('an agent row: the name; with the row tip showing, the row tip stays', () => {
    const row = (title?: string): React.JSX.Element => (
      <AgentRowButton isActive={false} color="#888" avatar={null} name={LONG} onClick={() => {}} onContextMenu={() => {}} title={title} />
    )
    const { rerender } = render(row())
    expect(hover(byText(LONG), true)).toBe(LONG)
    expect(hover(byText(LONG), false)).toBeNull()
    // A row tip, tips off: it doesn't show, so the name does.
    rerender(row('Sign in to Acme to open it'))
    expect(hover(byText(LONG), true)).toBe(LONG)
    // Tips on: the row says what a click does; the name steps aside.
    useHoverTipsStore.setState({ shown: true })
    rerender(row('Sign in to Acme to open it'))
    expect(hover(byText(LONG), true)).toBeNull()
    expect(screen.getByRole('button').getAttribute('title')).toBe('Sign in to Acme to open it')
  })

  it('the pickers: the trigger and a menu row', () => {
    render(
      <>
        <PickerTriggerLabel name={LONG} count={3} />
        <PickerOptionLabel name="Globex" count={2} />
      </>,
    )
    expect(hover(byText(LONG), true)).toBe(LONG)
    expect(hover(byText(LONG), false)).toBeNull()
    expect(hover(byText('Globex'), true)).toBe('Globex')
    expect(hover(byText('Globex'), false)).toBeNull()
  })
})

// @vitest-environment jsdom
// A page over the workspace takes the cursor out of what it covers and gives it
// back, caret and all (lib/covered-room-focus.ts).

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, render, screen } from '@testing-library/react'
import { isRoomPage, usePageViewStore } from '@/stores/page-view'
import { useSettingsStore } from '@/stores/settings'
import { DialogFrame } from '@/components/ui'
import { useCoveredRoomFocus } from './covered-room-focus'
import { installRoomPageSwitchFocus, roomIsCovered } from './workspace-switch-focus'

function App(): React.JSX.Element {
  const page = usePageViewStore((s) => s.page)
  const settings = useSettingsStore((s) => s.settingsOpen)
  const pageOver = !isRoomPage(page)
  useCoveredRoomFocus(settings || pageOver)
  return (
    <>
      <div inert={pageOver} style={settings ? { display: 'none' } : undefined}><textarea aria-label="Message" /></div>
      {pageOver && <input aria-label="On the page" />}
    </>
  )
}
const message = (): HTMLTextAreaElement => screen.getByLabelText('Message')
const go = (page: 'agents' | 'home' | 'projects' | 'feedback' | 'wiki'): void => act(() => usePageViewStore.getState().setPage(page))

beforeEach(() => {
  usePageViewStore.setState({ page: 'agents' })
  useSettingsStore.setState({ settingsOpen: false })
})
afterEach(cleanup)

function half(): void {
  render(<App />)
  message().value = 'half a thought'
  act(() => message().focus())
  message().setSelectionRange(6, 6)
}

describe('guard: a page over the workspace', () => {
  it.each(['projects', 'feedback', 'wiki'] as const)('guard: %s takes the cursor out, and going back returns it to its spot', (page) => {
    half()
    go(page)
    expect(document.activeElement).not.toBe(message())
    expect(roomIsCovered()).toBe(true)
    go('agents')
    expect(document.activeElement).toBe(message())
    expect(message().selectionStart).toBe(6)
    expect(message().value).toBe('half a thought')
    expect(roomIsCovered()).toBe(false)
  })

  it('guard: through Settings and another page and back, the same spot', () => {
    half()
    act(() => useSettingsStore.setState({ settingsOpen: true }))
    act(() => { usePageViewStore.getState().setPage('projects'); useSettingsStore.setState({ settingsOpen: false }) })
    expect(document.activeElement).not.toBe(message())
    go('agents')
    expect(document.activeElement).toBe(message())
    expect(message().selectionStart).toBe(6)
  })

  it('guard: the page’s own field takes the cursor, and Home leaves it where it is', () => {
    half()
    go('home')
    expect(document.activeElement).toBe(message())
    go('projects')
    const field = screen.getByLabelText('On the page')
    act(() => field.focus())
    expect(document.activeElement).toBe(field)
  })

  it('guard: the agent chosen on the page gets the cursor, not the one left behind off the window', () => {
    half()
    go('feedback')
    const parked = document.createElement('div')
    parked.setAttribute('data-pinned-chat-hidden-host', '')
    document.body.append(parked)
    parked.append(message())
    go('agents')
    expect(document.activeElement).toBe(document.body)
    parked.remove()
  })
})

describe('guard: the auto-select setting (a switch of agent, not a page closed)', () => {
  const frames: FrameRequestCallback[] = []
  let off = (): void => {}
  beforeEach(() => {
    frames.length = 0
    vi.stubGlobal('requestAnimationFrame', (f: FrameRequestCallback) => frames.push(f))
    useSettingsStore.setState({ workspaceSwitchFocus: 'composer' })
    off = installRoomPageSwitchFocus()
  })
  afterEach(() => {
    off()
    vi.unstubAllGlobals()
  })
  const two = (): void => {
    render(<><div data-compose-bar=""><textarea aria-label="Other" /></div><App /></>)
  }
  const later = (): void => act(() => { for (const f of frames.splice(0)) f(0) })

  it('guard: leaves the cursor where it was given back', () => {
    two()
    act(() => message().focus())
    go('projects')
    go('agents')
    later()
    expect(document.activeElement).toBe(message())
  })

  it('guard: still picks the message box when there is nothing to give back, though a terminal has taken the cursor', () => {
    two()
    go('projects')
    go('agents')
    const shell = document.body.appendChild(document.createElement('div'))
    shell.setAttribute('data-terminal-container', '')
    shell.tabIndex = 0
    shell.focus()
    later()
    shell.remove()
    expect(document.activeElement).toBe(screen.getByLabelText('Other'))
  })
})

describe('guard: a dialog that a page opens under keeps its cursor', () => {
  const where = { app: false, room: true }
  it.each(Object.entries(where))('guard: one the %s draws (in what the page covers: %s)', (_by, inRoom) => {
    const dialog = <DialogFrame onCancel={() => {}} style={{ position: 'fixed' }}><input aria-label="Name" /></DialogFrame>
    function Window(): React.JSX.Element {
      const page = usePageViewStore((s) => s.page)
      const over = !isRoomPage(page)
      useCoveredRoomFocus(over)
      return <><div inert={over}>{inRoom && dialog}</div>{!inRoom && dialog}</>
    }
    render(<Window />)
    const name = screen.getByLabelText<HTMLInputElement>('Name')
    act(() => name.focus())
    go('projects')
    expect(document.activeElement === name).toBe(!inRoom)
    go('agents')
    expect(document.activeElement).toBe(name)
  })
})

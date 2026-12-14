// @vitest-environment jsdom
// Whose keys are they while a dialog is open (lib/dialog-keys.ts): a dialog the
// person asked for takes the cursor and gives it back; one that opened by itself
// leaves a cursor that is typing where it is, or takes it and holds Enter.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'

vi.mock('@/lib/browser-overlay', () => ({ useBrowserOverlay: () => {} }))

import ConfirmDialog from '@/components/ConfirmDialog/ConfirmDialog'
import { DialogFrame, DialogScrim, useDialogCancel } from '@/components/ui'
import { commandHeld, dialogOpened, markHolders, noteAsked, notePageOver } from '@/lib/dialog-keys'
import { roomIsCovered } from '@/lib/workspace-switch-focus'
import { useConfirmDialogStore } from '@/stores/confirm-dialog'

let clock = 100_000
beforeEach(() => {
  clock += 60_000
  vi.spyOn(performance, 'now').mockImplementation(() => clock)
  vi.stubGlobal('requestAnimationFrame', (f: FrameRequestCallback) => { f(0); return 0 })
})
afterEach(() => {
  act(() => useConfirmDialogStore.getState().close())
  cleanup()
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

const ask = (more: object = {}): Promise<boolean> => {
  let answer!: Promise<boolean>
  act(() => { answer = useConfirmDialogStore.getState().confirm({ title: 'Remove it?', message: '', confirmLabel: 'Remove', destructive: true, ...more }) })
  return answer
}
const isOpen = (): boolean => useConfirmDialogStore.getState().isOpen
const enter = (el: Element = document.activeElement ?? document.body, more: object = {}): boolean => fireEvent.keyDown(el, { key: 'Enter', ...more })
const settled = (): Promise<void> => new Promise((r) => setTimeout(r, 0))
const box = (): Element => document.querySelector('[data-dialog-box]')!

function Page(): React.JSX.Element {
  return (
    <>
      <div data-compose-bar=""><textarea aria-label="Message" /></div>
      <input aria-label="Name" type="text" />
      <button type="button">Remove…</button>
      <ConfirmDialog />
    </>
  )
}
const message = (): HTMLTextAreaElement => screen.getByLabelText('Message')

describe('guard: a dialog the person asked for', () => {
  it('guard: takes the cursor; Enter answers it; the cursor goes back to the message box, its text as it was', async () => {
    render(<Page />)
    act(() => message().focus())
    fireEvent.change(message(), { target: { value: 'half a thought' } })
    fireEvent.pointerDown(screen.getByText('Remove…'))
    const answer = ask()
    expect(document.activeElement).toBe(box())
    act(() => void enter())
    await expect(answer).resolves.toBe(true)
    await settled()
    expect(document.activeElement).toBe(message())
    expect(message().value).toBe('half a thought')
  })

  it.each([
    ['a click alone, as a screen reader presses', () => fireEvent.click(screen.getByText('Remove…'))],
    ['a shortcut', () => fireEvent.keyDown(document.body, { key: 'k', metaKey: true })],
    ['Enter in a one-line field', () => { act(() => screen.getByLabelText('Name').focus()); enter(screen.getByLabelText('Name')) }],
  ])('guard: %s counts as asking', (_what, how) => {
    render(<Page />)
    how()
    void ask()
    act(() => void enter())
    expect(isOpen()).toBe(false)
  })

  it('guard: one that waits for the server counts as asked however long it takes, unless they have typed since', () => {
    render(<Page />)
    for (const typed of [false, true]) {
      fireEvent.pointerDown(screen.getByText('Remove…'))
      if (typed) { act(() => message().focus()); fireEvent.keyDown(message(), { key: 'h' }) }
      clock += 9000
      void ask({ asked: 'slow' })
      expect(document.activeElement).toBe(typed ? message() : box())
      act(() => void enter())
      expect(isOpen()).toBe(typed)
      act(() => useConfirmDialogStore.getState().close())
    }
  })

  it('guard: a slow one opens on its own, unless the caller says it was asked for', () => {
    render(<Page />)
    fireEvent.pointerDown(screen.getByText('Remove…'))
    clock += 3000
    void ask()
    act(() => void enter())
    expect(isOpen()).toBe(true)
    act(() => useConfirmDialogStore.getState().close())
    void ask({ asked: true })
    act(() => void enter())
    expect(isOpen()).toBe(false)
  })
})

describe('guard: a dialog that opened by itself', () => {
  it('guard: the cursor stays in the message box, whose Enter and Esc are its own; Tab goes in, and then Enter answers', () => {
    render(<Page />)
    act(() => message().focus())
    fireEvent.keyDown(message(), { key: 'h' })
    void ask()
    expect(document.activeElement).toBe(message())
    expect(enter(message())).toBe(true)
    expect(fireEvent.keyDown(message(), { key: 'Escape' })).toBe(true)
    expect(isOpen()).toBe(true)
    fireEvent.keyDown(message(), { key: 'Tab' })
    expect(document.activeElement).toBe(box())
    act(() => void enter())
    expect(isOpen()).toBe(false)
  })

  it('guard: Enter in the message box just before it opened is not asking', () => {
    render(<Page />)
    act(() => message().focus())
    enter(message())
    void ask()
    expect(enter(message())).toBe(true)
    expect(isOpen()).toBe(true)
  })

  it('guard: with the cursor nowhere it takes it, and Enter waits until something is done in it', () => {
    render(<Page />)
    void ask()
    expect(document.activeElement).toBe(box())
    act(() => void enter())
    expect(isOpen()).toBe(true)
    fireEvent.pointerDown(box())
    act(() => void enter())
    expect(isOpen()).toBe(false)
  })

  it('guard: one that asks for a password takes the cursor, and holds Enter through the typing that was going on', () => {
    const done = vi.fn()
    const sheet = (on: boolean): React.JSX.Element => (
      <>
        <textarea aria-label="Editor" />
        {on && <><DialogScrim /><DialogFrame onCancel={() => {}}><input type="password" autoFocus aria-label="Password" onKeyDown={(e) => { if (e.key === 'Enter') done() }} /></DialogFrame></>}
      </>
    )
    const { rerender } = render(sheet(false))
    act(() => screen.getByLabelText('Editor').focus())
    fireEvent.keyDown(screen.getByLabelText('Editor'), { key: 'a' })
    rerender(sheet(true))
    const password = screen.getByLabelText('Password')
    expect(document.activeElement).toBe(password)
    clock += 100
    fireEvent.keyDown(password, { key: 'b' })
    enter(password)
    expect(done).not.toHaveBeenCalled()
    clock += 1500
    fireEvent.keyDown(password, { key: 's' })
    enter(password)
    expect(done).toHaveBeenCalledTimes(1)
  })
})

describe('guard: what counts as asking, and which dialog is on top', () => {
  it('guard: a press into a terminal or on plain words is not asking; a press on a control is', () => {
    render(<><div data-terminal-container=""><span>shell</span><textarea aria-label="Terminal input" data-k2-shadow-input="" /></div><p>words</p><Page /></>)
    for (const what of ['shell', 'words']) {
      fireEvent.pointerDown(screen.getByText(what))
      void ask()
      act(() => void enter(box()))
      expect(isOpen()).toBe(true)
      act(() => useConfirmDialogStore.getState().close())
    }
    fireEvent.pointerDown(screen.getByText('Remove…'))
    void ask()
    act(() => void enter())
    expect(isOpen()).toBe(false)
  })

  it('guard: one that opened by itself and is out of sight now takes no keys from what is in sight', () => {
    const page = (hidden: boolean): React.JSX.Element => (
      <>
        <input type="checkbox" aria-label="In sight" />
        <div style={{ display: hidden ? 'none' : undefined }}><DialogScrim /><DialogFrame onCancel={() => {}}>Later</DialogFrame></div>
      </>
    )
    const { rerender } = render(page(false))
    expect(enter()).toBe(false)
    rerender(page(true))
    const other = screen.getByLabelText('In sight')
    act(() => other.focus())
    expect(enter(other)).toBe(true)
    expect(fireEvent.keyDown(other, { key: 'Tab' })).toBe(true)
  })
})

describe('guard: the person’s own way in, and what is typing', () => {
  it('guard: a waiting dialog sends back its own first focus, but not a screen reader that comes later', () => {
    render(<Page />)
    act(() => message().focus())
    fireEvent.keyDown(message(), { key: 'h' })
    void ask()
    clock += 300
    act(() => screen.getByRole('button', { name: 'Remove' }).focus())
    expect(document.activeElement).toBe(message())
    clock += 300
    act(() => screen.getByRole('button', { name: 'Remove' }).focus())
    expect(document.activeElement).toBe(screen.getByRole('button', { name: 'Remove' }))
    act(() => void enter())
    expect(isOpen()).toBe(false)
  })

  it.each([['Command', { metaKey: true }], ['Control', { ctrlKey: true }], ['Shift', { shiftKey: true }]])('guard: %s and Enter in a message box is typing', (_what, mod) => {
    render(<Page />)
    act(() => message().focus())
    enter(message(), mod)
    void ask()
    expect(document.activeElement).toBe(message())
    enter(message())
    expect(isOpen()).toBe(true)
  })

  it('guard: Enter in the message box’s own menu is typing; in a right-click menu over it, it is asking', () => {
    for (const [menu, asked] of [[<div key="s" role="menu" />, false], [<div key="r" data-context-menu="" role="menu" />, true]] as const) {
      const { unmount } = render(<>{menu}<Page /></>)
      act(() => message().focus())
      enter(message())
      void ask()
      act(() => void enter())
      expect(isOpen()).toBe(!asked)
      act(() => useConfirmDialogStore.getState().close())
      unmount()
    }
  })
})

describe('guard: one without a dim, which leaves the window behind it in use', () => {
  const offer = <><button type="button">Next</button><DialogFrame dim={false} onCancel={() => {}}>An offer</DialogFrame></>
  it('guard: a button outside keeps its Enter and Space; Enter on the page itself does nothing', () => {
    render(offer)
    expect(enter(document.body)).toBe(false)
    const next = screen.getByText('Next')
    act(() => next.focus())
    expect(enter(next)).toBe(true)
    expect(fireEvent.keyDown(next, { key: ' ' })).toBe(true)
  })
  it('guard: it is not on top of the room', () => {
    render(offer)
    expect(roomIsCovered()).toBe(false)
  })
})

it('guard: a dialog in a chat kept alive off the window isn’t on top, and its close signs out only itself', () => {
  const { rerender } = render(<div data-pinned-chat-hidden-host=""><DialogScrim /><DialogFrame onCancel={() => {}}>Continue</DialogFrame></div>)
  expect(roomIsCovered()).toBe(false)
  rerender(<div><DialogScrim /><DialogFrame onCancel={() => {}}>Continue</DialogFrame></div>)
  expect(roomIsCovered()).toBe(true)
  const el = document.createElement('div')
  document.body.appendChild(el)
  const close = dialogOpened(-1, () => el, { dim: true })
  close()
  close()
  expect(roomIsCovered()).toBe(true)
  el.remove()
})

describe('guard: which Enter answers', () => {
  it.each([['one that ends a composition', { isComposing: true }], ['one still held down', { repeat: true }]])('guard: not %s', (_what, more) => {
    render(<Page />)
    fireEvent.pointerDown(screen.getByText('Remove…'))
    void ask()
    act(() => void enter(undefined, more))
    expect(isOpen()).toBe(true)
  })

  it('guard: not one in a field outside the dialog', () => {
    render(<Page />)
    fireEvent.pointerDown(screen.getByText('Remove…'))
    void ask()
    act(() => message().focus())
    expect(enter(message())).toBe(true)
    expect(isOpen()).toBe(true)
  })
})

describe('guard: is a dialog on top (the terminal asks before it takes the cursor)', () => {
  const tab = (hidden: boolean, shown = true): React.JSX.Element => (
    <div style={{ display: hidden ? 'none' : undefined }}>{shown && <><DialogScrim /><DialogFrame onCancel={() => {}}>Pin</DialogFrame></>}</div>
  )
  it('guard: yes while it is in sight; no while its tab or page is hidden; no at once when it closes', () => {
    expect(roomIsCovered()).toBe(false)
    const { rerender } = render(tab(false))
    expect(roomIsCovered()).toBe(true)
    rerender(tab(true))
    expect(roomIsCovered()).toBe(false)
    rerender(tab(false))
    expect(roomIsCovered()).toBe(true)
    rerender(tab(false, false))
    expect(roomIsCovered()).toBe(false)
  })
  it('guard: no for what a widget or a panel marks as a dialog itself', () => {
    render(<div role="dialog" aria-modal="true" data-scrim="">Not the app’s</div>)
    expect(roomIsCovered()).toBe(false)
  })
})

describe('guard: where the cursor goes back to', () => {
  it('guard: after a press on a control, the field the person was in, not the control; after a key on it, the control', async () => {
    render(<Page />)
    const button = screen.getByText('Remove…')
    act(() => message().focus())
    fireEvent.pointerDown(button)
    act(() => button.focus())
    void ask()
    act(() => void fireEvent.keyDown(box(), { key: 'Escape' }))
    await settled()
    expect(document.activeElement).toBe(message())
    act(() => button.focus())
    fireEvent.keyDown(button, { key: 'Enter' })
    void ask()
    act(() => void fireEvent.keyDown(box(), { key: 'Escape' }))
    await settled()
    expect(document.activeElement).toBe(button)
  })

  it('guard: one that steps aside for a dialog over it, then comes back, moves no cursor', async () => {
    const panel = (over: boolean): React.JSX.Element => (
      <>
        <textarea aria-label="Before" />
        <DialogScrim />
        <DialogFrame onCancel={over ? undefined : () => {}}><button type="button">In the panel</button></DialogFrame>
      </>
    )
    const { rerender } = render(<textarea aria-label="Before" />)
    act(() => screen.getByLabelText('Before').focus())
    noteAsked()
    rerender(panel(false))
    const inside = screen.getByText('In the panel')
    act(() => inside.focus())
    for (const over of [true, false]) {
      rerender(panel(over))
      await settled()
      expect(document.activeElement).toBe(inside)
    }
  })
})

describe('guard: the app’s own shortcuts while a dialog is up', () => {
  const key = (): KeyboardEvent => new KeyboardEvent('keydown', { key: 'p', metaKey: true, cancelable: true })
  const up = (onCancel: () => void, more: object = {}): void => void render(<><DialogScrim /><Aside onCancel={onCancel} {...more} /></>)
  function Aside({ onCancel, stepsAside, dim }: { onCancel: () => void; stepsAside?: true; dim?: false }): React.JSX.Element {
    return <div {...useDialogCancel(onCancel, false, { stepsAside, dim })}>On top</div>
  }

  it('guard: nothing is held with no dialog up, or one without a dim', () => {
    expect(commandHeld(key())).toBe(false)
    render(<Aside onCancel={() => {}} dim={false} />)
    expect(commandHeld(key())).toBe(false)
  })

  it('guard: a question holds every one, and the key types nothing', () => {
    const cancel = vi.fn()
    up(cancel)
    for (const what of ['open', 'close', 'toggle'] as const) {
      const e = key()
      expect(commandHeld(e, what)).toBe(true)
      expect(e.defaultPrevented).toBe(true)
    }
    expect(cancel).not.toHaveBeenCalled()
  })

  it('guard: a surface that steps aside closes for a page, is all Command-W closes, and keeps its own shortcut', () => {
    const cancel = vi.fn()
    up(cancel, { stepsAside: true })
    expect(commandHeld(key(), 'toggle')).toBe(false)
    expect(cancel).not.toHaveBeenCalled()
    expect(commandHeld(key(), 'open')).toBe(false)
    expect(cancel).toHaveBeenCalledTimes(1)
    expect(commandHeld(key(), 'close')).toBe(true)
    expect(cancel).toHaveBeenCalledTimes(2)
  })

  it('guard: one that steps aside over a question leaves everything held, and stays', () => {
    const [question, news] = [vi.fn(), vi.fn()]
    render(<><DialogScrim /><Aside onCancel={question} /><DialogScrim /><Aside onCancel={news} stepsAside /></>)
    for (const what of ['open', 'close', 'toggle'] as const) expect(commandHeld(key(), what)).toBe(true)
    expect(question).not.toHaveBeenCalled()
    expect(news).not.toHaveBeenCalled()
  })

  it('guard: one that can’t be closed now lets a page open, and still holds Command-W', () => {
    function Busy({ busy }: { busy: boolean }): React.JSX.Element {
      return <><DialogScrim /><div {...useDialogCancel(() => {}, busy)}>At work</div></>
    }
    const { rerender } = render(<Busy busy />)
    const e = key()
    expect(commandHeld(e)).toBe(false)
    expect(commandHeld(e, 'toggle')).toBe(false)
    expect(e.defaultPrevented).toBe(false)
    expect(commandHeld(e, 'close')).toBe(true)
    // Done: now it has something to say.
    rerender(<Busy busy={false} />)
    expect(commandHeld(key())).toBe(true)
    // Over a question, whether or not that one signs in here, the question holds.
    rerender(<><Busy busy /><DialogScrim /><Aside onCancel={() => {}} /></>)
    expect(commandHeld(key())).toBe(true)
    rerender(<><DialogScrim /><Busy busy /></>)
    expect(commandHeld(key())).toBe(true)
  })

  it.each([['50', true], ['99999', false]])('guard: at layer %s, a page that opens over it later leaves it alone (%s) until it is back', (zIndex, left) => {
    const cancel = vi.fn()
    function Low(): React.JSX.Element {
      return <div {...useDialogCancel(cancel)} style={{ position: 'fixed', zIndex }}>Low</div>
    }
    notePageOver('projects')
    render(<Low />)
    expect(commandHeld(key())).toBe(true)
    for (const [page, under] of [['settings', true], ['projects', false], ['wiki', true], [null, false]] as const) {
      cancel.mockClear()
      notePageOver(page)
      const away = left && under
      expect(commandHeld(key()), String(page)).toBe(!away)
      fireEvent.keyDown(document.body, { key: 'Escape' })
      fireEvent.pointerDown(document.body)
      expect(cancel, String(page)).toHaveBeenCalledTimes(away ? 0 : 2)
    }
  })
})

describe('guard: a dim marks what it is drawn in, while it is on screen there', () => {
  const marks = (): string[] => [...document.querySelectorAll('[data-dim-in]')].map((e) => e.id)
  function Room({ left = false, right = false, tab = true }: { left?: boolean; right?: boolean; tab?: boolean }): React.JSX.Element {
    return (
      <div id="column" data-tab-group-index="0"><div id="body" data-toast-host="workspace"><div style={tab ? undefined : { display: 'none' }}>
        <div id="a" className="mosaic-tile"><div id="a-body" data-toast-host="pane">{left && <DialogScrim />}</div></div>
        <div id="b" className="mosaic-tile"><div id="b-body" data-toast-host="pane">{right && <DialogScrim />}</div></div>
      </div></div></div>
    )
  }

  it('guard: two dims in two panes: each mark goes with its own, the shared ones with the last', () => {
    const { rerender, unmount } = render(<Room left right />)
    expect(marks()).toEqual(['column', 'body', 'a', 'a-body', 'b', 'b-body'])
    rerender(<Room right />)
    expect(marks()).toEqual(['column', 'body', 'b', 'b-body'])
    rerender(<Room />)
    expect(marks()).toEqual([])
    rerender(<Room left />)
    unmount()
    expect(marks()).toEqual([])
  })

  it('guard: hidden with its tab, or closed with its pane, it leaves no mark', () => {
    const { rerender } = render(<Room left />)
    rerender(<Room left tab={false} />)
    markHolders()
    expect(marks()).toEqual([])
    rerender(<Room left />)
    markHolders()
    expect(marks()).toEqual(['column', 'body', 'a', 'a-body'])
    document.getElementById('a')!.setAttribute('inert', '')
    markHolders()
    expect(marks()).toHaveLength(4)
  })

  it('guard: a chat parked off the window takes its dim along, and marks its place again when it is back', () => {
    render(<><Room left /><div data-pinned-chat-hidden-host="" id="parked" /></>)
    const dim = document.querySelector('[data-scrim]')!
    const home = dim.parentElement!
    document.getElementById('parked')!.append(dim)
    markHolders()
    expect(marks()).toEqual([])
    home.append(dim)
    markHolders()
    expect(marks()).toEqual(['column', 'body', 'a', 'a-body'])
  })
})

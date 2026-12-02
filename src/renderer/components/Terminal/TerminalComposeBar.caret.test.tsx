// @vitest-environment jsdom
// The Thread's message box: the caret never jumps to the start of the text
// (Rosson 2026-12-02: "there is a little bit of lag, I'll start typing and
// then my cursor will jump to the beginning"). Study:
// .k2/prds/research-thread-compose-cursor-jump-v1.md.
//
// Cause 1: every focus put back a caret saved under a key the agent's
// terminal box shared, with no tie to the text it was saved for, so the
// empty terminal box's caret 0 landed at the start of the Thread's words.
// Cause 2: a box rebuilt a render or two later (not in the same commit)
// lost the focus, text and caret the old box had. Fail loud.
import { renderInPrimaryRoom } from '@/test-utils/primary-room'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, screen } from '@testing-library/react'
import type { ReactNode } from 'react'

const h = vi.hoisted(() => {
  const daemonCliGet = vi.fn(async (route: string) => {
    if (route === 'terminal/compose-history') return { items: [] }
    return []
  })
  const daemonCliPost = vi.fn(async (_route: string, _body?: unknown): Promise<unknown> => ({ ok: true }))
  return { daemonCliGet, daemonCliPost }
})

vi.mock('@/lib/daemon-cli', async () => {
  const { primaryOnly } = await import('@/test-utils/scope')
  return {
    daemonCliGet: primaryOnly(h.daemonCliGet),
    daemonCliPost: primaryOnly(h.daemonCliPost),
  }
})

vi.mock('@/kessel/daemon-ws', () => ({
  getDaemonWs: vi.fn(async () => {
    throw new Error('no daemon in test')
  }),
  getLocalDaemonWs: vi.fn(async () => {
    throw new Error('no daemon in test')
  }),
  invalidateDaemonWs: () => {},
  daemonWsBase: () => 'ws://127.0.0.1:1',
  daemonHttpBase: () => 'http://127.0.0.1:1',
}))

import { TerminalComposeBar } from './TerminalComposeBar'
import { SessionViewChromeContext, type SessionViewChromeValue } from '@/components/SessionView/sessionViewChrome'
import { primaryRoom } from '@/stores/room'
import { scopedKey } from '@/kessel/server-scope'

const CHROME: SessionViewChromeValue = {
  viewTab: 'split',
  splitLeft: 'terminal',
  splitRight: 'thread',
  overlayAddr: 'sales',
  conversationId: null,
  agentName: 'proj-1',
  displayName: 'sales',
  projectPath: '/ws/sales',
}

function Chrome({ children }: { children: ReactNode }) {
  return <SessionViewChromeContext.Provider value={CHROME}>{children}</SessionViewChromeContext.Provider>
}

/** Split view: the agent's terminal box and its Thread box, one draft id. */
function split() {
  return (
    <Chrome>
      <div data-testid="pty">
        <TerminalComposeBar sessionId="sess-1" draftId="proj-1" workspacePath="/ws/sales" sendDestination="pty" />
      </div>
      <div data-testid="thread">
        <TerminalComposeBar sessionId="sess-1" draftId="proj-1" workspacePath="/ws/sales" sendDestination="thread" />
      </div>
    </Chrome>
  )
}

function threadBar() {
  return <TerminalComposeBar sessionId="sess-1" draftId="proj-1" workspacePath="/ws/sales" sendDestination="thread" />
}

function boxIn(testId: string): HTMLTextAreaElement {
  const ta = screen.getByTestId(testId).querySelector('[data-compose-bar] textarea')
  if (!ta) throw new Error(`no message box in ${testId}`)
  return ta as HTMLTextAreaElement
}

function onlyBox(): HTMLTextAreaElement {
  const ta = document.querySelector('[data-compose-bar] textarea')
  if (!ta) throw new Error('no message box')
  return ta as HTMLTextAreaElement
}

function threadDraftKey(): string {
  return scopedKey(primaryRoom().scope, 'k2:composer:draft:agent:proj-1:thread')
}

function caretKeys(): string[] {
  const keys: string[] = []
  for (let i = 0; i < localStorage.length; i++) {
    const k = localStorage.key(i)
    if (k && k.includes('caret')) keys.push(k)
  }
  return keys
}

/** What a person's typing does: the words, then the caret where it lands. */
function type(ta: HTMLTextAreaElement, text: string, caret = text.length): void {
  fireEvent.change(ta, { target: { value: text } })
  ta.setSelectionRange(caret, caret)
  fireEvent.select(ta)
  fireEvent.keyUp(ta, { key: text.slice(-1) || 'a' })
}

describe('the Thread box caret', () => {
  beforeEach(() => {
    cleanup()
    localStorage.clear()
    h.daemonCliPost.mockReset()
    h.daemonCliPost.mockImplementation(async () => ({ ok: true }))
  })
  afterEach(() => cleanup())

  it('the empty terminal box beside it never moves the Thread box caret to the start', () => {
    renderInPrimaryRoom(split())
    const thread = boxIn('thread')
    thread.focus()
    type(thread, 'half a thought about the release')
    // Split view: a click on the agent's empty terminal box…
    const pty = boxIn('pty')
    pty.focus()
    fireEvent.click(pty)
    fireEvent.keyUp(pty, { key: 'Shift' })
    fireEvent.blur(pty)
    // …then a click on a Thread message: K2 gives the Thread box the focus.
    thread.focus()
    expect(document.activeElement).toBe(thread)
    expect(thread.value).toBe('half a thought about the release')
    expect([thread.selectionStart, thread.selectionEnd]).toEqual([32, 32])
  })

  it('its own caret comes back on refocus while the words are the same', () => {
    renderInPrimaryRoom(<Chrome><div data-testid="thread">{threadBar()}</div></Chrome>)
    const ta = boxIn('thread')
    ta.focus()
    type(ta, 'fix the build first', 4)
    ta.blur()
    ta.setSelectionRange(0, 0)
    ta.focus()
    expect([ta.selectionStart, ta.selectionEnd]).toEqual([4, 4])
  })

  it('a caret saved for other words is never put back: the caret goes to the end', () => {
    const first = renderInPrimaryRoom(<Chrome><div data-testid="thread">{threadBar()}</div></Chrome>)
    const ta = boxIn('thread')
    ta.focus()
    type(ta, 'abcdefgh', 0)
    ta.blur()
    first.unmount()
    // The saved words change under it (same length, other text).
    localStorage.setItem(threadDraftKey(), 'zyxwvuts')
    renderInPrimaryRoom(<Chrome><div data-testid="thread">{threadBar()}</div></Chrome>)
    const next = boxIn('thread')
    next.setSelectionRange(0, 0)
    next.focus()
    expect(next.value).toBe('zyxwvuts')
    expect([next.selectionStart, next.selectionEnd]).toEqual([8, 8])
  })

  it('a click into the words places the caret itself (no saved caret put back)', () => {
    renderInPrimaryRoom(<Chrome><div data-testid="thread">{threadBar()}</div></Chrome>)
    const ta = boxIn('thread')
    ta.focus()
    type(ta, 'one two three', 3)
    ta.blur()
    // The press: the browser focuses the box and puts the caret under the
    // pointer (here: after "two").
    fireEvent.mouseDown(ta)
    ta.setSelectionRange(7, 7)
    ta.focus()
    fireEvent.mouseUp(ta)
    expect([ta.selectionStart, ta.selectionEnd]).toEqual([7, 7])
  })

  it('an empty box saves no caret, and the old shared key is cleaned up', () => {
    localStorage.setItem('k2:composer:caret:agent:proj-1', JSON.stringify({ start: 0, end: 0 }))
    renderInPrimaryRoom(split())
    const pty = boxIn('pty')
    pty.focus()
    fireEvent.click(pty)
    fireEvent.keyUp(pty, { key: 'Shift' })
    fireEvent.blur(pty)
    expect(caretKeys()).toEqual([])
  })

  it('an old saved caret of 0 is ignored', () => {
    localStorage.setItem(threadDraftKey(), 'words from yesterday')
    localStorage.setItem('k2:composer:caret:agent:proj-1', JSON.stringify({ start: 0, end: 0 }))
    localStorage.setItem(scopedKey(primaryRoom().scope, 'k2:composer:caret:agent:proj-1'), JSON.stringify({ start: 0, end: 0 }))
    renderInPrimaryRoom(<Chrome><div data-testid="thread">{threadBar()}</div></Chrome>)
    const ta = boxIn('thread')
    ta.setSelectionRange(0, 0)
    ta.focus()
    expect([ta.selectionStart, ta.selectionEnd]).toEqual([20, 20])
  })

  it('the words of a send still on the way come back with the caret at the end, not the start', async () => {
    // The post never answers (lag): the saved words stay until it is safe.
    h.daemonCliPost.mockImplementation(() => new Promise(() => {}))
    const first = renderInPrimaryRoom(<Chrome><div data-testid="thread">{threadBar()}</div></Chrome>)
    const ta = boxIn('thread')
    ta.focus()
    type(ta, 'ship the fix')
    fireEvent.keyDown(ta, { key: 'Enter' })
    // The box empties at once; the Enter key comes up on the empty box.
    await act(async () => {})
    expect(ta.value).toBe('')
    fireEvent.select(ta)
    fireEvent.keyUp(ta, { key: 'Enter' })
    ta.blur()
    expect(localStorage.getItem(threadDraftKey())).toBe('ship the fix')
    // A remount meanwhile builds the box from the saved words.
    first.unmount()
    renderInPrimaryRoom(<Chrome><div data-testid="thread">{threadBar()}</div></Chrome>)
    const next = boxIn('thread')
    expect(next.value).toBe('ship the fix')
    next.setSelectionRange(0, 0)
    next.focus()
    expect([next.selectionStart, next.selectionEnd]).toEqual([12, 12])
  })
})

describe('the Thread box rebuilt a render or two later (lag)', () => {
  beforeEach(() => {
    cleanup()
    localStorage.clear()
  })
  afterEach(() => {
    vi.restoreAllMocks()
    cleanup()
  })

  function starting(): React.JSX.Element {
    return (
      <Chrome>
        <div data-testid="starting">{threadBar()}</div>
      </Chrome>
    )
  }
  function between(): React.JSX.Element {
    return (
      <Chrome>
        <div>Loading session…</div>
      </Chrome>
    )
  }
  function ready(): React.JSX.Element {
    return (
      <Chrome>
        <section data-testid="ready">{threadBar()}</section>
      </Chrome>
    )
  }

  it('the new box gets the focus, words and caret the old one had', async () => {
    const r = renderInPrimaryRoom(starting())
    const first = boxIn('starting')
    first.focus()
    type(first, 'typed while it started', 9)
    first.setSelectionRange(5, 9)
    r.rerender(between())
    // A render or two later, not the same commit.
    await act(async () => {
      await new Promise((res) => setTimeout(res, 30))
    })
    expect(document.activeElement).toBe(document.body)
    r.rerender(ready())
    const next = boxIn('ready')
    expect(next).not.toBe(first)
    expect(next.value).toBe('typed while it started')
    expect(document.activeElement).toBe(next)
    expect([next.selectionStart, next.selectionEnd]).toEqual([5, 9])
  })

  it('not after 2 s', async () => {
    const r = renderInPrimaryRoom(starting())
    const first = boxIn('starting')
    first.focus()
    type(first, 'typed while it started', 3)
    r.rerender(between())
    await act(async () => {})
    const now = Date.now()
    vi.spyOn(Date, 'now').mockReturnValue(now + 2_500)
    r.rerender(ready())
    expect(onlyBox().value).toBe('typed while it started')
    expect(document.activeElement).not.toBe(onlyBox())
  })

  it('not when the person has put the focus somewhere else meanwhile', async () => {
    const r = renderInPrimaryRoom(
      <Chrome>
        <button type="button" data-testid="elsewhere">elsewhere</button>
        <div data-testid="starting">{threadBar()}</div>
      </Chrome>,
    )
    const first = boxIn('starting')
    first.focus()
    type(first, 'typed while it started')
    r.rerender(
      <Chrome>
        <button type="button" data-testid="elsewhere">elsewhere</button>
      </Chrome>,
    )
    await act(async () => {})
    const other = screen.getByTestId('elsewhere')
    other.focus()
    r.rerender(
      <Chrome>
        <button type="button" data-testid="elsewhere">elsewhere</button>
        <section data-testid="ready">{threadBar()}</section>
      </Chrome>,
    )
    expect(boxIn('ready').value).toBe('typed while it started')
    expect(document.activeElement).toBe(other)
  })
})

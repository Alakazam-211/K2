// @vitest-environment jsdom
// Rosson 2026-12-02, the exact timing of the caret jump: the Thread loads
// first and he starts typing in its message box while the agent's terminal
// is still loading; when the terminal finishes loading, the Thread box is
// "reselected" and the caret jumps to the very front.
//
// The path (split view, the pinned Chat): the terminal finishing loading
// gives the pane its PTY session id. The terminal's own message box
// (TerminalPane `composePty`, inside `[data-terminal-pane-wrapper]`) re-runs
// its "take the caret" effect on the new session id; the Thread's box sits
// outside that wrapper (SessionColumns, in PinnedSessionBody), so the
// terminal's empty box took the focus from the Thread box, saved caret 0
// under the key both boxes shared, and K2's refocus (the 200 ms poll, the
// switch-focus retries) put the Thread box's caret at 0. The terminal
// finishing loading must never move the focus away from the box the person
// is typing in. Fail loud.
import { renderInPrimaryRoom } from '@/test-utils/primary-room'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent } from '@testing-library/react'
import { useMemo } from 'react'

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
import { PinnedSessionBody } from '@/components/SessionView/AgentSessionChrome'
import { useReportTerminalThreadHandle, useSessionColumnsHost, type TerminalThreadHandle } from '@/components/SessionView/SessionColumns'
import type { SessionViewTab } from '@/components/SessionView/sessionViewTab'
import { useSettingsStore } from '@/stores/settings'
import { usePageViewStore } from '@/stores/page-view'
import { tryFocusPreferredWorkspaceInput, __resetWorkspaceSwitchFocusForTests } from '@/lib/workspace-switch-focus'

const noop = (): void => {}

/** The terminal pane as TerminalPane draws it inside a session body: it
 *  reports its handle to the body (the Thread box takes `sessionId` from
 *  it) and, in split view, draws its own message box under the grid,
 *  inside `[data-terminal-pane-wrapper]` (TerminalPane.tsx `composePty`). */
function FakeTerminalPane({ sessionId, split }: { sessionId: string; split: boolean }) {
  const host = useSessionColumnsHost()
  const handle = useMemo<TerminalThreadHandle>(
    () => ({ sessionId, phaseKind: sessionId ? 'ready' : 'connecting', sendInput: noop, readOnly: false, showComposeBar: true }),
    [sessionId],
  )
  useReportTerminalThreadHandle(host, handle)
  return (
    <div data-terminal-pane-wrapper="">
      <div data-terminal-container="" tabIndex={0} />
      {split ? (
        <TerminalComposeBar sessionId={sessionId} workspacePath="/ws/sales" draftId="proj-1" sendDestination="pty" />
      ) : null}
    </div>
  )
}

function Body({ sessionId, viewTab }: { sessionId: string; viewTab: SessionViewTab }) {
  return (
    <PinnedSessionBody
      viewTab={viewTab}
      splitLeft="terminal"
      splitRight="thread"
      addr="sales"
      conversationId={null}
      agentName="proj-1"
      displayName="sales"
      terminalRevealed={false}
      terminalRevealKey={null}
      projectPath="/ws/sales"
    >
      <FakeTerminalPane sessionId={sessionId} split={viewTab === 'split'} />
    </PinnedSessionBody>
  )
}

function threadBox(): HTMLTextAreaElement {
  const ta = document.querySelector('[data-testid="agent-session-thread-compose-slot"] [data-compose-bar] textarea')
  if (!ta) throw new Error('no Thread message box')
  return ta as HTMLTextAreaElement
}

/** A few frames: the boxes' "take the caret" effects run in a frame. */
async function frames(): Promise<void> {
  await act(async () => {
    await new Promise((res) => setTimeout(res, 60))
  })
}

describe('the terminal finishes loading while the person types in the Thread box', () => {
  beforeEach(() => {
    cleanup()
    localStorage.clear()
    __resetWorkspaceSwitchFocusForTests()
    useSettingsStore.setState({ workspaceSwitchFocus: 'composer', settingsOpen: false })
    usePageViewStore.setState({ page: 'agents' })
  })
  afterEach(() => {
    __resetWorkspaceSwitchFocusForTests()
    cleanup()
  })

  it.each([['split' as const], ['thread' as const]])(
    '%s view: focus, words and caret stay in the Thread box (never 0)',
    async (viewTab) => {
      // The Thread is up; the terminal is still loading (no PTY session).
      const r = renderInPrimaryRoom(<Body sessionId="" viewTab={viewTab} />)
      await frames()
      const ta = threadBox()
      ta.focus()
      fireEvent.change(ta, { target: { value: 'hello' } })
      ta.setSelectionRange(5, 5)
      fireEvent.select(ta)
      fireEvent.keyUp(ta, { key: 'o' })
      expect([ta.selectionStart, ta.selectionEnd]).toEqual([5, 5])

      // The terminal finishes loading: the pane has its session.
      const focusMoves: string[] = []
      const onFocusIn = (e: FocusEvent): void => {
        focusMoves.push(e.target === ta ? 'thread' : 'elsewhere')
      }
      document.addEventListener('focusin', onFocusIn, true)
      r.rerender(<Body sessionId="pty-1" viewTab={viewTab} />)
      await frames()
      document.removeEventListener('focusin', onFocusIn, true)

      expect(threadBox()).toBe(ta)
      // The focus never left the Thread box, not even for a moment.
      expect(focusMoves).toEqual([])
      expect(document.activeElement).toBe(ta)
      expect(ta.value).toBe('hello')
      expect([ta.selectionStart, ta.selectionEnd]).toEqual([5, 5])

      // …and K2's refocus (the 200 ms poll, the switch-focus retries)
      // reselecting the Thread box keeps the caret at the end.
      ta.blur()
      expect(tryFocusPreferredWorkspaceInput()).toBe(true)
      expect(document.activeElement).toBe(ta)
      expect([ta.selectionStart, ta.selectionEnd]).toEqual([5, 5])
    },
  )
})
